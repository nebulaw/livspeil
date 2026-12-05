// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Translate the Floor's normalized session input into UI-core events.
//!
//! The Floor owns libinput and xkb state. This module owns only the desktop
//! coordinate system and UI event vocabulary, making the session host's
//! event loop independent of libinput and straightforward to test.
//!
//! It also does what a window system does for a window: the text a press
//! types goes with it ([`InputEvent::Text`], printable and without Ctrl or
//! Super, as the winit host sends it), and a held key that repeats
//! repeats, after [`REPEAT_DELAY`] every [`REPEAT_INTERVAL`] (what the
//! Floor tells Wayland apps). Repeats are marked so: Live acts on them
//! and does not pass them to apps, which repeat on their own.

use std::time::Duration;

use livspeil_floor::session::{FromSession, KeyInput, Mods, PointerInput};
use livspeil_ui_core::{
    InputEvent, Key, KeyEvent, Modifiers, MouseButton, PointerEvent, PointerKind, ScrollDelta,
};
use livspeil_ui_layout::{Point, Size, Vec2};

/// How long a key is held before it repeats.
pub const REPEAT_DELAY: Duration = Duration::from_millis(600);
/// The time between repeats (25 a second).
pub const REPEAT_INTERVAL: Duration = Duration::from_millis(40);

/// The session input adapter: the pointer's position, the modifiers held
/// and the key repeating.
#[derive(Clone, Debug)]
pub struct SessionInput {
    viewport: Size,
    pointer: Point,
    modifiers: Modifiers,
    /// The key held that repeats, and when it repeats next (host time).
    held: Option<(KeyInput, Duration)>,
}

impl SessionInput {
    /// Create an adapter for a physical screen size in logical pixels.
    #[must_use]
    pub fn new(viewport: Size) -> Self {
        Self {
            viewport,
            pointer: Point::new(viewport.width / 2.0, viewport.height / 2.0),
            modifiers: Modifiers::NONE,
            held: None,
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

    /// Translate one Floor message at host time `now`: a key and the text
    /// it types, a pointer event, or nothing.
    pub fn event(&mut self, message: &FromSession, now: Duration) -> Vec<InputEvent> {
        match message {
            FromSession::Key(key) => {
                self.modifiers = modifiers(key.mods);
                if key.pressed && key.repeats {
                    self.held = Some((key.clone(), now + REPEAT_DELAY));
                } else if !key.pressed
                    && self.held.as_ref().is_some_and(|(h, _)| h.code == key.code)
                {
                    self.held = None;
                }
                key_events(key, false)
            }
            FromSession::Pointer(pointer) => self.pointer_event(pointer).into_iter().collect(),
            // The seat went to another console: nothing is held any more.
            FromSession::Paused => {
                self.held = None;
                self.modifiers = Modifiers::NONE;
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// When the held key repeats next, if one is held.
    #[must_use]
    pub fn next_repeat(&self) -> Option<Duration> {
        self.held.as_ref().map(|(_, at)| *at)
    }

    /// The repeats due at `now`. After a stall only one is sent (a late
    /// frame must not type a burst).
    pub fn repeats(&mut self, now: Duration) -> Vec<InputEvent> {
        let Some((key, at)) = &mut self.held else {
            return Vec::new();
        };
        if *at > now {
            return Vec::new();
        }
        *at = (*at + REPEAT_INTERVAL).max(now + REPEAT_INTERVAL / 2);
        key_events(key, true)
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
            modifiers: self.modifiers,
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

/// The key event of `key` (a repeat when `repeat`) and the text a press
/// types.
fn key_events(key: &KeyInput, repeat: bool) -> Vec<InputEvent> {
    let mut out = vec![InputEvent::Key(KeyEvent {
        key: parse_keysym(&key.keysym, key.character),
        modifiers: modifiers(key.mods),
        pressed: key.pressed,
        repeat,
        scancode: Some(key.code),
    })];
    if key.pressed
        && !key.mods.ctrl
        && !key.mods.logo
        && !key.text.is_empty()
        && !key.text.chars().any(char::is_control)
    {
        out.push(InputEvent::Text(key.text.clone()));
    }
    out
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
            input.event(&key("ISO_Left_Tab"), T).first().cloned(),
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
        assert_eq!(input.event(&motion, T).len(), 1);
        assert_eq!(input.pointer(), Point::new(0.0, 80.0));
        let absolute = FromSession::Pointer(PointerInput::Absolute {
            x: 0.25,
            y: 0.5,
            time: T,
        });
        assert_eq!(input.event(&absolute, T).len(), 1);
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
            input.event(&scroll, T).first(),
            Some(&InputEvent::Pointer(PointerEvent {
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
            input.event(&button, T).first(),
            Some(&InputEvent::Pointer(PointerEvent {
                kind: PointerKind::Up(MouseButton::Left),
                ..
            }))
        ));
    }

    fn letter(pressed: bool, ctrl: bool) -> FromSession {
        FromSession::Key(KeyInput {
            code: 30,
            pressed,
            mods: Mods {
                shift: false,
                ctrl,
                alt: false,
                logo: false,
            },
            keysym: "a".into(),
            character: Some('a'),
            text: if pressed && !ctrl {
                "a".into()
            } else {
                String::new()
            },
            repeats: true,
            time: T,
        })
    }

    #[test]
    fn a_press_types_its_text_unless_ctrl_is_held() {
        let mut input = SessionInput::new(Size::new(100.0, 80.0));
        let out = input.event(&letter(true, false), T);
        assert_eq!(out.len(), 2);
        assert_eq!(out[1], InputEvent::Text("a".into()));
        assert_eq!(input.event(&letter(false, false), T).len(), 1, "no text up");
        assert_eq!(
            input.event(&letter(true, true), T).len(),
            1,
            "Ctrl+A types nothing"
        );
    }

    #[test]
    fn a_held_key_repeats_after_the_delay_until_released() {
        let ms = Duration::from_millis;
        let mut input = SessionInput::new(Size::new(100.0, 80.0));
        input.event(&letter(true, false), ms(0));
        assert_eq!(input.next_repeat(), Some(REPEAT_DELAY));
        assert!(input.repeats(ms(599)).is_empty(), "not before the delay");
        let first = input.repeats(ms(600));
        assert!(matches!(&first[0], InputEvent::Key(k) if k.repeat && k.pressed));
        assert_eq!(first[1], InputEvent::Text("a".into()));
        assert!(input.repeats(ms(620)).is_empty());
        assert_eq!(input.repeats(ms(640)).len(), 2, "every 40 ms");
        // A stall sends one, not a burst.
        assert_eq!(input.repeats(ms(2000)).len(), 2);
        assert!(input.repeats(ms(2001)).is_empty());
        input.event(&letter(false, false), ms(2010));
        assert_eq!(input.next_repeat(), None, "released");
        input.event(&letter(true, false), ms(3000));
        input.event(&FromSession::Paused, ms(3001));
        assert_eq!(input.next_repeat(), None, "the seat went away");
    }
}
