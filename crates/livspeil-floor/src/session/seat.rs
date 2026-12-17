// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The seat's input devices through libinput (feature `session`), on
//! the session's thread: devices are opened through the same libseat
//! session as the GPU, so they follow it on a VT switch. Each event is
//! turned into a message for Live by the pure parts in `input`.
//!
//! Never run in tests: it opens the seat's devices.

use std::time::Duration;

use smithay::backend::input::{
    AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputEvent, KeyState,
    KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
};
use smithay::backend::libinput::{LibinputInputBackend, LibinputSessionInterface};
use smithay::backend::session::Session;
use smithay::backend::session::libseat::LibSeatSession;
use smithay::reexports::input::{AccelProfile, Device, DeviceCapability, Libinput};

use super::FromSession;
use super::backend::SessionError;
use super::input::{
    Acceleration, InputSettings, KeyOutcome, Keyboard, KeymapNames, ScrollSource, absolute, axis,
    motion,
};

/// What the session does with an input event.
#[derive(Debug)]
pub(super) enum Action {
    /// Send this to Live.
    Send(FromSession),
    /// Switch to this console.
    SwitchVt(i32),
}

/// libinput on the seat, and the keyboard's xkb state.
pub(super) struct SeatInput {
    libinput: Libinput,
    keyboard: Keyboard,
    /// How pointing devices behave.
    settings: InputSettings,
    /// The pointing devices plugged in, to set again when the settings
    /// change.
    pointers: Vec<Device>,
}

/// Set `device` up as `settings` say, where it can be: a touchpad (a
/// device that taps) by the touchpad's, any other pointing device by the
/// mouse's.
fn configure(device: &mut Device, settings: &InputSettings) {
    let touchpad = device.config_tap_finger_count() > 0;
    let s = if touchpad {
        settings.touchpad
    } else {
        settings.mouse
    };
    if touchpad {
        let _ = device.config_tap_set_enabled(s.tap_to_click);
    }
    if device.config_scroll_has_natural_scroll() {
        let _ = device.config_scroll_set_natural_scroll_enabled(s.natural_scroll);
    }
    if device.config_accel_is_available() {
        let _ = device.config_accel_set_profile(match s.acceleration {
            Acceleration::Adaptive => AccelProfile::Adaptive,
            Acceleration::Flat => AccelProfile::Flat,
        });
        if s.speed.is_finite() {
            let _ = device.config_accel_set_speed(s.speed.clamp(-1.0, 1.0));
        }
    }
}

impl SeatInput {
    /// Read the input devices of `session`'s seat, with the keymap of
    /// the `XKB_DEFAULT_*` environment. Returns the event source to put
    /// in the session's loop.
    pub(super) fn new(
        session: &LibSeatSession,
    ) -> Result<(SeatInput, LibinputInputBackend), SessionError> {
        let names = KeymapNames::from_env(|k| std::env::var(k).ok());
        let keyboard =
            Keyboard::new(&names).map_err(|e| SessionError::Failed(format!("keymap: {e}")))?;
        let mut libinput = Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(
            session.clone().into(),
        );
        let seat = session.seat();
        libinput
            .udev_assign_seat(&seat)
            .map_err(|()| SessionError::Failed(format!("libinput cannot read seat {seat}")))?;
        tracing::info!("input: libinput on seat {seat}, keymap {names:?}");
        let source = LibinputInputBackend::new(libinput.clone());
        Ok((
            SeatInput {
                libinput,
                keyboard,
                settings: InputSettings::default(),
                pointers: Vec::new(),
            },
            source,
        ))
    }

    /// How pointing devices behave from now on, those plugged in too.
    pub(super) fn set_settings(&mut self, settings: InputSettings) {
        self.settings = settings;
        for device in &mut self.pointers {
            configure(device, &settings);
        }
        tracing::info!("input: settings {settings:?}");
    }

    /// The session paused: stop reading (the devices are revoked).
    pub(super) fn suspend(&mut self) {
        self.libinput.suspend();
    }

    /// The session is active again: read again.
    pub(super) fn resume(&mut self) {
        if self.libinput.resume().is_err() {
            tracing::warn!("input: libinput could not resume");
        }
    }

    /// What `event` asks for, if anything.
    pub(super) fn event(&mut self, event: InputEvent<LibinputInputBackend>) -> Option<Action> {
        let time = |t: u64| Duration::from_micros(t);
        match event {
            InputEvent::DeviceAdded { mut device } => {
                if device.has_capability(DeviceCapability::Pointer) {
                    configure(&mut device, &self.settings);
                    self.pointers.push(device.clone());
                }
                tracing::info!("input: {} added", device.name());
                None
            }
            InputEvent::DeviceRemoved { device } => {
                self.pointers.retain(|d| *d != device);
                tracing::info!("input: {} removed", device.name());
                None
            }
            InputEvent::Keyboard { event } => {
                let code = u32::from(event.key_code()).checked_sub(8)?;
                let pressed = event.state() == KeyState::Pressed;
                match self.keyboard.key(code, pressed, time(event.time())) {
                    KeyOutcome::Key(key) => Some(Action::Send(FromSession::Key(key))),
                    KeyOutcome::SwitchVt(vt) => Some(Action::SwitchVt(vt)),
                    KeyOutcome::Kept => None,
                }
            }
            InputEvent::PointerMotion { event } => motion(
                (event.delta_x(), event.delta_y()),
                (event.delta_x_unaccel(), event.delta_y_unaccel()),
                time(event.time()),
            )
            .map(|p| Action::Send(FromSession::Pointer(p))),
            InputEvent::PointerMotionAbsolute { event } => absolute(
                event.x_transformed(1),
                event.y_transformed(1),
                time(event.time()),
            )
            .map(|p| Action::Send(FromSession::Pointer(p))),
            InputEvent::PointerButton { event } => Some(Action::Send(FromSession::Pointer(
                super::PointerInput::Button {
                    button: event.button_code(),
                    pressed: event.state() == ButtonState::Pressed,
                    time: time(event.time()),
                },
            ))),
            InputEvent::PointerAxis { event } => {
                let source = match event.source() {
                    AxisSource::Wheel | AxisSource::WheelTilt => ScrollSource::Wheel,
                    AxisSource::Finger => ScrollSource::Finger,
                    AxisSource::Continuous => ScrollSource::Continuous,
                };
                axis(
                    source,
                    (event.amount(Axis::Horizontal), event.amount(Axis::Vertical)),
                    (
                        event.amount_v120(Axis::Horizontal),
                        event.amount_v120(Axis::Vertical),
                    ),
                    time(event.time()),
                )
                .map(|p| self.settings.for_scroll(source).scroll(p))
                .map(|p| Action::Send(FromSession::Pointer(p)))
            }
            // Touch screens, tablets' pens and pads, gestures, switches:
            // not yet.
            _ => None,
        }
    }
}
