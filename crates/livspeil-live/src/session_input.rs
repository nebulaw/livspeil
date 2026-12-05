// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Translate the Floor's normalized session input into UI-core events.
//!
//! The Floor owns libinput and xkb state. This module owns only the desktop
//! coordinate system and UI event vocabulary, making the session host's
//! event loop independent of libinput and straightforward to test.

use livspeil_floor::session::{FromSession, KeyInput, Mods, PointerInput};
use livspeil_ui_core::{
    InputEvent, Key, KeyEvent, Modifiers, MouseButton, PointerEvent, PointerKind, ScrollDelta,
};
use livspeil_ui_layout::{Point, Size, Vec2};

/// The session input adapter and its current pointer position.
#[derive(Clone, Copy, Debug)]
pub struct SessionInput {
    viewport: Size,
    pointer: Point,
}

impl SessionInput {
    /// Create an adapter for a physical screen size in logical pixels.
    #[must_use]
    pub fn new(viewport: Size) -> Self {
        Self {
            viewport,
            pointer: Point::new(viewport.width / 2.0, viewport.height / 2.0),
        }
    }

    /// Change the desktop coordinate space, retaining the pointer in bounds.
    pub fn set_viewport(&mut self, viewport: Size) {
        self.viewport = viewport;
        self.pointer = self.clamp(self.pointer);
    }

    /// The current pointer position in logical pixels.
    #[must_use]
    pub fn pointer(&self) -> Point {
        self.pointer
    }

    /// Translate one Floor message, if it is an input message.
    pub fn event(&mut self, message: &FromSession) -> Option<InputEvent> {
        match message {
            FromSession::Key(key) => Some(InputEvent::Key(key_event(key))),
            FromSession::Pointer(pointer) => self.pointer_event(pointer),
            _ => None,
        }
    }

    fn pointer_event(&mut self, input: &PointerInput) -> Option<InputEvent> {
        let (kind, time) = match *input {
            PointerInput::Motion { dx, dy, time, .. } => {
                self.pointer = self.clamp(Point::new(
                    self.pointer.x + dx as f32,
                    self.pointer.y + dy as f32,
                ));
                (PointerKind::Move, time)
            }
            PointerInput::Absolute { x, y, time } => {
                self.pointer = Point::new(
                    self.viewport.width * x as f32,
                    self.viewport.height * y as f32,
                );
                (PointerKind::Move, time)
            }
            PointerInput::Button {
                button,
                pressed,
                time,
            } => {
                let button = mouse_button(button);
                (
                    if pressed {
                        PointerKind::Down(button)
                    } else {
                        PointerKind::Up(button)
                    },
                    time,
                )
            }
            PointerInput::Axis { x, y, steps, time } => {
                let delta = steps
                    .map(|(x, y)| ScrollDelta::Lines(Vec2::new(x as f32, y as f32)))
                    .unwrap_or_else(|| ScrollDelta::Pixels(Vec2::new(x as f32, y as f32)));
                (PointerKind::Scroll(delta), time)
            }
        };
        Some(InputEvent::Pointer(PointerEvent {
            kind,
            position: self.pointer,
            modifiers: Modifiers::NONE,
            time,
        }))
    }

    fn clamp(&self, point: Point) -> Point {
        Point::new(
            point.x.clamp(0.0, self.viewport.width),
            point.y.clamp(0.0, self.viewport.height),
        )
    }
}

fn key_event(key: &KeyInput) -> KeyEvent {
    KeyEvent {
        key: parse_keysym(&key.keysym, key.character),
        modifiers: modifiers(key.mods),
        pressed: key.pressed,
        // The Floor sends physical key transitions; repeat scheduling is a
        // host concern and is deliberately not inferred from a press.
        repeat: false,
        scancode: Some(key.code),
    }
}

fn parse_keysym(name: &str, character: Option<char>) -> Key {
    let normalized = name.to_ascii_lowercase();
    let alias = match normalized.as_str() {
        "iso_left_tab" => "tab",
        "kp_enter" => "enter",
        "kp_space" => "space",
        "prior" => "pageup",
        "next" => "pagedown",
        other => other,
    };
    Key::parse(alias)
        .or_else(|| character.map(|c| Key::Char(c.to_ascii_lowercase())))
        .unwrap_or(Key::Unnamed)
}

fn modifiers(mods: Mods) -> Modifiers {
    Modifiers {
        shift: mods.shift,
        ctrl: mods.ctrl,
        alt: mods.alt,
        cmd: mods.logo,
    }
}

fn mouse_button(button: u32) -> MouseButton {
    match button {
        0x110 => MouseButton::Left,
        0x111 => MouseButton::Right,
        0x112 => MouseButton::Middle,
        other => MouseButton::Other(u16::try_from(other).unwrap_or(u16::MAX)),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use livspeil_floor::session::{KeyInput, PointerInput};
    use livspeil_ui_core::NamedKey;

    const T: Duration = Duration::from_millis(3);

    fn key(name: &str) -> FromSession {
        FromSession::Key(KeyInput {
            code: 30,
            pressed: true,
            mods: Mods {
                shift: true,
                ctrl: false,
                alt: false,
                logo: true,
            },
            keysym: name.into(),
            character: None,
            text: String::new(),
            repeats: true,
            time: T,
        })
    }

    #[test]
    fn keysym_aliases_and_modifiers_are_preserved() {
        let FromSession::Key(_) = key("ISO_Left_Tab") else {
            unreachable!()
        };
        let mut input = SessionInput::new(Size::new(100.0, 80.0));
        assert_eq!(
            input.event(&key("ISO_Left_Tab")),
            Some(InputEvent::Key(KeyEvent {
                key: Key::Named(NamedKey::Tab),
                modifiers: Modifiers {
                    shift: true,
                    ctrl: false,
                    alt: false,
                    cmd: true,
                },
                pressed: true,
                repeat: false,
                scancode: Some(30),
            }))
        );
    }

    #[test]
    fn motion_is_clamped_and_absolute_input_sets_position() {
        let mut input = SessionInput::new(Size::new(100.0, 80.0));
        let motion = FromSession::Pointer(PointerInput::Motion {
            dx: -1000.0,
            dy: 1000.0,
            unaccelerated: (0.0, 0.0),
            time: T,
        });
        assert!(input.event(&motion).is_some());
        assert_eq!(input.pointer(), Point::new(0.0, 80.0));
        let absolute = FromSession::Pointer(PointerInput::Absolute {
            x: 0.25,
            y: 0.5,
            time: T,
        });
        assert!(input.event(&absolute).is_some());
        assert_eq!(input.pointer(), Point::new(25.0, 40.0));
    }

    #[test]
    fn wheel_steps_and_buttons_use_core_vocabulary() {
        let mut input = SessionInput::new(Size::new(100.0, 80.0));
        let scroll = FromSession::Pointer(PointerInput::Axis {
            x: 0.0,
            y: -120.0,
            steps: Some((0, -1)),
            time: T,
        });
        assert!(matches!(
            input.event(&scroll),
            Some(InputEvent::Pointer(PointerEvent {
                kind: PointerKind::Scroll(ScrollDelta::Lines(_)),
                ..
            }))
        ));
        let button = FromSession::Pointer(PointerInput::Button {
            button: 0x110,
            pressed: false,
            time: T,
        });
        assert!(matches!(
            input.event(&button),
            Some(InputEvent::Pointer(PointerEvent {
                kind: PointerKind::Up(MouseButton::Left),
                ..
            }))
        ));
    }
}
