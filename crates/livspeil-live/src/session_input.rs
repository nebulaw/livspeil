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
//!
//! While the app holds the pointer ([`SessionInput::set_grab`]: a game's
//! mouse look) the device's motion before acceleration goes as
//! [`GrabEvent::Motion`], as the winit host sends it; a locked pointer
//! stays where it is. Every motion that moves the pointer, free or
//! confined, is also relative motion for the app under it
//! ([`SessionInput::relative`]): Wayland apps get it with every move, held
//! or not, and XWayland makes X11 games' raw mouse input of it.
//!
//! Scrolling goes the host's way (winit's): positive is up and left, a
//! wheel step is a line; libinput's is down and right, in 120ths of a
//! step.

use std::time::Duration;

use livspeil_floor::server::RelativeMove;
use livspeil_floor::session::{Fingers, FromSession, KeyInput, Mods, PointerInput};
use livspeil_ui_core::{
    GrabEvent, InputEvent, Key, KeyEvent, Modifiers, MouseButton, PointerEvent, PointerGrab,
    PointerKind, RawMotion, ScrollDelta, ScrollGesture,
};
use livspeil_ui_layout::{Point, Size, Vec2};

/// How long a key is held before it repeats.
pub const REPEAT_DELAY: Duration = Duration::from_millis(600);
/// The time between repeats (25 a second).
pub const REPEAT_INTERVAL: Duration = Duration::from_millis(40);

/// Physical keyboards expose far fewer keys than this. The bound keeps a
/// malformed or synthetic input source from turning focus-loss cleanup into
/// an unbounded allocation.
const MAX_PRESSED_KEYS: usize = 512;

/// The session input adapter: the pointer's position, the modifiers held
/// and the key repeating.
#[derive(Clone, Debug)]
pub struct SessionInput {
    viewport: Size,
    pointer: Point,
    /// Whether the UI has received a pointer event in the current focus
    /// epoch. The position is initialized for cursor placement, but that
    /// must not make a pre-focus `PointerLeft` observable.
    pointer_active: bool,
    modifiers: Modifiers,
    /// Keys whose press has reached the UI and may need a synthetic release
    /// when the physical seat disappears.
    pressed: Vec<KeyInput>,
    /// The key held that repeats, and when it repeats next (host time).
    held: Option<(KeyInput, Duration)>,
    /// How the app holds the pointer.
    grab: PointerGrab,
}

impl SessionInput {
    /// Create an adapter for a physical screen size in logical pixels.
    #[must_use]
    pub fn new(viewport: Size) -> Self {
        Self {
            viewport,
            pointer: Point::new(viewport.width / 2.0, viewport.height / 2.0),
            pointer_active: false,
            modifiers: Modifiers::NONE,
            pressed: Vec::new(),
            held: None,
            grab: PointerGrab::Free,
        }
    }

    /// How the app holds the pointer now ([`App::pointer_grab`](livspeil_ui_core::App::pointer_grab)):
    /// held, motion goes raw too; locked, the pointer does not move.
    pub fn set_grab(&mut self, grab: PointerGrab) {
        self.grab = grab;
    }

    /// End host-owned pointer state when the physical seat is paused.
    ///
    /// A VT switch can happen without a final pointer release or motion
    /// event. The UI must still observe the same focus-loss boundary as a
    /// window host would provide: an active grab ends first, then the
    /// pointer leaves the host. Clearing the adapter's grab state makes the
    /// transition idempotent and prevents raw motion from leaking after a
    /// pause.
    pub fn focus_lost(&mut self, now: Duration) -> Vec<InputEvent> {
        let mut events = Vec::with_capacity(self.pressed.len() + 2);
        if self.grab != PointerGrab::Free {
            self.grab = PointerGrab::Free;
            events.push(InputEvent::Grab(GrabEvent::Ended));
        }
        // Release newest first, as a real focus-loss boundary does. Use no
        // modifiers on synthetic releases: every modifier is released in
        // this same batch and clients must not retain a stale modifier mask.
        for mut key in self.pressed.drain(..).rev() {
            key.pressed = false;
            key.mods = Mods::default();
            key.text.clear();
            key.time = now;
            events.extend(key_events(&key, false));
        }
        self.held = None;
        self.modifiers = Modifiers::NONE;
        if self.pointer_active {
            self.pointer_active = false;
            events.push(InputEvent::PointerLeft);
        }
        events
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
                if key.pressed {
                    self.pressed.retain(|held| held.code != key.code);
                    if self.pressed.len() < MAX_PRESSED_KEYS {
                        self.pressed.push(key.clone());
                    }
                } else {
                    self.pressed.retain(|held| held.code != key.code);
                }
                key_events(key, false)
            }
            FromSession::Pointer(pointer) => self.pointer_events(pointer),
            // The seat went to another console. Keep the pure adapter
            // behavior for callers that feed the message directly; the
            // session host additionally calls [`Self::focus_lost`] so the
            // UI receives the focus boundary too.
            FromSession::Paused => {
                self.held = None;
                self.modifiers = Modifiers::NONE;
                self.pressed.clear();
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// The relative motion `message` is for the app under the pointer
    /// (`zwp_relative_pointer_v1`). `None` while the pointer is locked (the
    /// [`GrabEvent::Motion`] the app gets then carries it) or for anything
    /// but a motion.
    #[must_use]
    pub fn relative(&self, message: &FromSession) -> Option<RelativeMove> {
        match message {
            FromSession::Pointer(PointerInput::Motion {
                dx,
                dy,
                unaccelerated,
                ..
            }) if self.grab != PointerGrab::Locked => Some(RelativeMove {
                dx: *dx,
                dy: *dy,
                unaccelerated: Some(*unaccelerated),
            }),
            _ => None,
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

    fn pointer_events(&mut self, input: &PointerInput) -> Vec<InputEvent> {
        self.pointer_active = true;
        let mut out = Vec::new();
        if let PointerInput::Motion {
            unaccelerated: (x, y),
            time,
            ..
        } = *input
            && self.grab != PointerGrab::Free
            && (x != 0.0 || y != 0.0)
        {
            out.push(InputEvent::Grab(GrabEvent::Motion(RawMotion {
                delta: Vec2::new(x as f32, y as f32),
                time,
            })));
        }
        out.extend(self.pointer_event(input));
        out
    }

    fn pointer_event(&mut self, input: &PointerInput) -> Option<InputEvent> {
        let (kind, time) = match *input {
            // Locked: the pointer stays; only raw motion goes.
            PointerInput::Motion { .. } if self.grab == PointerGrab::Locked => return None,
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
            PointerInput::Axis {
                x,
                y,
                steps,
                fingers,
                time,
            } => {
                // libinput's way round, the host's: down is negative here.
                // libinput sends no momentum after the fingers lift.
                let gesture = match fingers {
                    Fingers::Absent => ScrollGesture::Unknown,
                    Fingers::Moving => ScrollGesture::Finger,
                    Fingers::Lifted => ScrollGesture::Lifted {
                        system_momentum: false,
                    },
                };
                let delta = steps
                    .map(|(x, y)| {
                        ScrollDelta::Lines(Vec2::new(-x as f32 / 120.0, -y as f32 / 120.0))
                    })
                    .unwrap_or_else(|| {
                        ScrollDelta::Pixels(Vec2::new(-x as f32, -y as f32), gesture)
                    });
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
        // A named key (Tab, an arrow) is that wherever it is; a character
        // key in a shortcut is the key the binding names.
        key: match parse_keysym(&key.keysym, key.character) {
            named @ Key::Named(_) => named,
            other => shortcut_key(key).unwrap_or(other),
        },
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

/// For a shortcut (Ctrl, Alt or Super held), the key a binding names, as
/// the winit host has it: the Latin letter or digit printed on it in the
/// layout in use (what Shift makes of it aside: `super-shift-2` types `@`
/// on a US layout; `y` where a German layout has it), else its place on a
/// US layout (digits under `&` and `é` on a French layout, the letters of
/// a Cyrillic one, a dead key such as the French `^` at the US `[`).
/// `None` for keys with no place among a US layout's characters (arrows,
/// Enter, Space): the keysym says.
fn shortcut_key(key: &KeyInput) -> Option<Key> {
    let m = key.mods;
    if !(m.ctrl || m.alt || m.logo) {
        return None;
    }
    match key.plain {
        Some(c) if c.is_ascii_alphanumeric() => Some(Key::Char(c.to_ascii_lowercase())),
        _ => us_char(key.code).map(Key::Char),
    }
}

/// The US-layout character of the key with evdev code `code` (letters
/// lowercase), for the keys that type one.
fn us_char(code: u32) -> Option<char> {
    const ROWS: [(u32, &str); 4] = [
        (2, "1234567890-="),
        (16, "qwertyuiop[]"),
        (30, "asdfghjkl;'`"),
        (44, "zxcvbnm,./"),
    ];
    if code == 43 {
        return Some('\\');
    }
    ROWS.iter().find_map(|&(first, keys)| {
        let at = usize::try_from(code.checked_sub(first)?).ok()?;
        keys.chars().nth(at)
    })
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
            plain: None,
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
    fn focus_loss_ends_a_grab_before_leaving_the_pointer() {
        let mut input = SessionInput::new(Size::new(100.0, 80.0));
        input.set_grab(PointerGrab::Locked);
        input.event(
            &FromSession::Pointer(PointerInput::Absolute {
                x: 0.5,
                y: 0.5,
                time: T,
            }),
            T,
        );

        assert_eq!(
            input.focus_lost(T),
            vec![InputEvent::Grab(GrabEvent::Ended), InputEvent::PointerLeft,]
        );
        assert_eq!(input.grab, PointerGrab::Free);
        assert!(input.focus_lost(T).is_empty());
    }

    #[test]
    fn focus_loss_releases_pressed_keys_newest_first_without_modifiers() {
        let mut input = SessionInput::new(Size::new(100.0, 80.0));
        input.event(&letter(true, true), T);
        input.event(
            &FromSession::Key(KeyInput {
                code: 48,
                pressed: true,
                mods: Mods {
                    ctrl: true,
                    ..Mods::default()
                },
                keysym: "b".into(),
                character: Some('b'),
                plain: Some('b'),
                text: "b".into(),
                repeats: true,
                time: T,
            }),
            T,
        );

        let releases = input.focus_lost(Duration::from_millis(9));
        assert_eq!(
            releases
                .iter()
                .filter_map(|event| match event {
                    InputEvent::Key(key) if !key.pressed => Some((key.scancode, key.modifiers)),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            vec![(Some(48), Modifiers::NONE), (Some(30), Modifiers::NONE)]
        );
        assert!(input.focus_lost(T).is_empty());
    }

    #[test]
    fn wheel_steps_and_buttons_use_core_vocabulary() {
        let mut input = SessionInput::new(Size::new(100.0, 80.0));
        // One wheel step up (libinput: -120ths): one line up, positive
        // as winit has it; a touchpad's pixels the same way round.
        let scroll = FromSession::Pointer(PointerInput::Axis {
            x: 0.0,
            y: -15.0,
            steps: Some((0, -120)),
            fingers: Fingers::Absent,
            time: T,
        });
        assert!(matches!(
            input.event(&scroll, T).first(),
            Some(&InputEvent::Pointer(PointerEvent {
                kind: PointerKind::Scroll(ScrollDelta::Lines(v)),
                ..
            })) if v == Vec2::new(0.0, 1.0)
        ));
        let swipe = FromSession::Pointer(PointerInput::Axis {
            x: 4.0,
            y: 10.0,
            steps: None,
            fingers: Fingers::Moving,
            time: T,
        });
        assert!(matches!(
            input.event(&swipe, T).first(),
            Some(&InputEvent::Pointer(PointerEvent {
                kind: PointerKind::Scroll(ScrollDelta::Pixels(v, ScrollGesture::Finger)),
                ..
            })) if v == Vec2::new(-4.0, -10.0)
        ));
        // The stop when the fingers lift: their lift, with no momentum to
        // follow.
        let stop = FromSession::Pointer(PointerInput::Axis {
            x: 0.0,
            y: 0.0,
            steps: None,
            fingers: Fingers::Lifted,
            time: T,
        });
        assert!(matches!(
            input.event(&stop, T).first(),
            Some(&InputEvent::Pointer(PointerEvent {
                kind: PointerKind::Scroll(ScrollDelta::Pixels(
                    v,
                    ScrollGesture::Lifted {
                        system_momentum: false
                    }
                )),
                ..
            })) if v == Vec2::ZERO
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
            plain: Some('a'),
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

    #[test]
    fn a_held_pointer_sends_raw_motion_and_a_locked_one_stays() {
        let mut input = SessionInput::new(Size::new(100.0, 80.0));
        let motion = FromSession::Pointer(PointerInput::Motion {
            dx: 6.0,
            dy: 3.0,
            unaccelerated: (4.0, 2.0),
            time: T,
        });
        let raw = InputEvent::Grab(GrabEvent::Motion(RawMotion {
            delta: Vec2::new(4.0, 2.0),
            time: T,
        }));
        // Free: a move, no raw motion.
        let free = input.event(&motion, T);
        assert_eq!(free.len(), 1);
        assert!(!free.contains(&raw));
        assert_eq!(input.pointer(), Point::new(56.0, 43.0));
        // Locked (mouse look): raw motion only; the pointer stays.
        input.set_grab(PointerGrab::Locked);
        assert_eq!(input.event(&motion, T), vec![raw.clone()]);
        assert_eq!(input.pointer(), Point::new(56.0, 43.0));
        // Confined: raw motion and the move.
        input.set_grab(PointerGrab::Confined);
        let confined = input.event(&motion, T);
        assert_eq!(confined.first(), Some(&raw));
        assert_eq!(confined.len(), 2);
        assert_eq!(input.pointer(), Point::new(62.0, 46.0));
    }

    #[test]
    fn shortcuts_with_shift_match_the_key_not_its_shifted_character() {
        let key = |code: u32, keysym: &str, c: char, mods: Mods| KeyInput {
            code,
            pressed: true,
            mods,
            keysym: keysym.into(),
            character: Some(c),
            plain: us_char(code),
            text: c.to_string(),
            repeats: true,
            time: T,
        };
        let first_key = |k: &KeyInput| match key_events(k, false).first() {
            Some(InputEvent::Key(e)) => e.key,
            other => panic!("{other:?}"),
        };
        let super_shift = Mods {
            logo: true,
            shift: true,
            ..Mods::default()
        };
        // Super+Shift+2 types `@` on a US layout: the key is 2.
        assert_eq!(first_key(&key(3, "at", '@', super_shift)), Key::Char('2'));
        assert_eq!(
            first_key(&key(11, "parenright", ')', super_shift)),
            Key::Char('0')
        );
        assert_eq!(first_key(&key(16, "Q", 'Q', super_shift)), Key::Char('q'));
        // Shift alone types: `@` stays, with its text.
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        let typed = key_events(&key(3, "at", '@', shift), false);
        assert!(matches!(&typed[0], InputEvent::Key(e) if e.key == Key::Char('@')));
        assert_eq!(typed[1], InputEvent::Text("@".into()));
        // Ctrl on a Cyrillic layout: the key's US letter.
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        assert_eq!(
            first_key(&key(30, "Cyrillic_ef", 'ф', ctrl)),
            Key::Char('a')
        );
        assert_eq!(us_char(43), Some('\\'));
        assert_eq!(us_char(1), None, "Escape types nothing");
    }

    #[test]
    fn every_motion_of_the_pointer_is_relative_motion_too() {
        let mut input = SessionInput::new(Size::new(100.0, 80.0));
        let motion = FromSession::Pointer(PointerInput::Motion {
            dx: 6.0,
            dy: 3.0,
            unaccelerated: (4.0, 2.0),
            time: T,
        });
        assert_eq!(
            input.relative(&motion),
            Some(RelativeMove {
                dx: 6.0,
                dy: 3.0,
                unaccelerated: Some((4.0, 2.0)),
            })
        );
        // Confined, the pointer still moves: it goes with the move.
        input.set_grab(PointerGrab::Confined);
        assert!(input.relative(&motion).is_some());
        // Locked, it does not: the raw motion carries it instead.
        input.set_grab(PointerGrab::Locked);
        assert_eq!(input.relative(&motion), None);
        input.set_grab(PointerGrab::Free);
        let button = FromSession::Pointer(PointerInput::Button {
            button: 0x110,
            pressed: true,
            time: T,
        });
        assert_eq!(input.relative(&button), None);
    }

    /// Every binding of the seat, pressed as a person presses it on a US,
    /// German, French and Russian keyboard: the key with that letter or
    /// digit printed on it in the layout (its place on a US layout when
    /// the layout has none there), with its modifiers, through real xkb
    /// and this translation, reaches its action.
    #[test]
    fn every_binding_works_from_real_keys_on_real_layouts() {
        use livspeil_floor::session::{KeyOutcome, Keyboard, KeymapNames};
        use livspeil_ui_core::NamedKey as N;
        use std::collections::HashMap;
        let keymap = crate::keys::keymap("super", false, true);
        let named = |k: N| -> u32 {
            match k {
                N::Enter => 28,
                N::Tab => 15,
                N::Space => 57,
                N::Escape => 1,
                N::Backspace => 14,
                N::Delete => 111,
                N::Left => 105,
                N::Right => 106,
                N::Up => 103,
                N::Down => 108,
                N::Home => 102,
                N::End => 107,
                N::PageUp => 104,
                N::PageDown => 109,
                N::F(n @ 1..=10) => 58 + u32::from(n),
                N::F(11) => 87,
                N::F(12) => 88,
                N::F(n) => panic!("F{n}"),
            }
        };
        let mut failures = Vec::new();
        for layout in ["us", "de", "fr", "ru"] {
            let names = KeymapNames {
                rules: String::new(),
                model: String::new(),
                layout: layout.into(),
                variant: String::new(),
                options: None,
            };
            let mut kb = Keyboard::new(&names).expect("the layout");
            let press = |kb: &mut Keyboard, code: u32, down: bool| match kb.key(code, down, T) {
                KeyOutcome::Key(k) => Some(k),
                _ => None,
            };
            // Where each letter and digit is printed on this layout.
            let mut printed: HashMap<char, u32> = HashMap::new();
            for code in 1..=88 {
                if let Some(k) = press(&mut kb, code, true)
                    && let Some(c) = k.plain
                {
                    printed.entry(c.to_ascii_lowercase()).or_insert(code);
                }
                press(&mut kb, code, false);
            }
            let us_place = |c: char| (1..=88).find(|&code| us_char(code) == Some(c));
            for binding in keymap.bindings() {
                let stroke = binding.keystroke;
                let code = match stroke.key {
                    Key::Named(n) => named(n),
                    Key::Char(c) => match printed.get(&c) {
                        Some(&code) if c.is_ascii_alphanumeric() => code,
                        _ => us_place(c).expect("a US place"),
                    },
                    Key::Unnamed => continue,
                };
                let m = stroke.modifiers;
                let mods: Vec<u32> = [(m.ctrl, 29), (m.alt, 56), (m.shift, 42), (m.cmd, 125)]
                    .into_iter()
                    .filter_map(|(held, code)| held.then_some(code))
                    .collect();
                for &held in &mods {
                    press(&mut kb, held, true);
                }
                let mut input = SessionInput::new(Size::new(100.0, 80.0));
                let event = press(&mut kb, code, true)
                    .map(|k| input.event(&FromSession::Key(k), T))
                    .and_then(|events| {
                        events.into_iter().find_map(|e| match e {
                            InputEvent::Key(k) => Some(k),
                            _ => None,
                        })
                    });
                press(&mut kb, code, false);
                for &held in mods.iter().rev() {
                    press(&mut kb, held, false);
                }
                let got = event.and_then(|e| keymap.action_for(&e.keystroke(), &[]));
                if got.as_deref() != Some(&*binding.action) {
                    failures.push(format!(
                        "{layout}: {} (key {code}) gave {:?}, not {}",
                        stroke,
                        event.map(|e| e.keystroke().to_string()),
                        binding.action
                    ));
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
