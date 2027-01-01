// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The seat's keyboard and pointer as the session sends them to Live
//! (desk spec slice T2): what libinput reads, turned into
//! [`FromSession::Key`](super::FromSession::Key) and
//! [`FromSession::Pointer`](super::FromSession::Pointer). Pure: the
//! backend (feature `session`) feeds it libinput's events.
//!
//! The keyboard's keymap is xkb's, from the names in `XKB_DEFAULT_RULES`,
//! `_MODEL`, `_LAYOUT`, `_VARIANT` and `_OPTIONS` ([`KeymapNames`]), so a
//! layout switch set up with xkb options (`grp:alt_shift_toggle`) works.
//! Each key goes to Live with its evdev code, the modifiers held after
//! it, its keysym and the text it makes; Live repeats held keys itself.
//! Ctrl+Alt+F1 to F12 switch consoles here and never reach Live
//! ([`vt_key`]); their releases are kept back too.

use std::time::Duration;

use smithay::input::keyboard::{Keysym, xkb};

use crate::server::Mods;

/// The names xkb builds a keymap from (rules, model, layout, variant and
/// options); empty ones are xkb's defaults (`evdev`, `pc105`, `us`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeymapNames {
    /// `XKB_DEFAULT_RULES`.
    pub rules: String,
    /// `XKB_DEFAULT_MODEL`.
    pub model: String,
    /// `XKB_DEFAULT_LAYOUT`, such as `us,de`.
    pub layout: String,
    /// `XKB_DEFAULT_VARIANT`.
    pub variant: String,
    /// `XKB_DEFAULT_OPTIONS`, such as `grp:alt_shift_toggle`.
    pub options: Option<String>,
}

impl KeymapNames {
    /// The names in the environment `env` gives (`XKB_DEFAULT_*`).
    #[must_use]
    pub fn from_env(env: impl Fn(&str) -> Option<String>) -> KeymapNames {
        let get = |name: &str| env(name).unwrap_or_default();
        KeymapNames {
            rules: get("XKB_DEFAULT_RULES"),
            model: get("XKB_DEFAULT_MODEL"),
            layout: get("XKB_DEFAULT_LAYOUT"),
            variant: get("XKB_DEFAULT_VARIANT"),
            options: env("XKB_DEFAULT_OPTIONS").filter(|o| !o.is_empty()),
        }
    }
}

/// Why a keymap could not be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeymapError(pub String);

impl std::fmt::Display for KeymapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for KeymapError {}

/// A key of the seat's keyboard, as Live gets it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyInput {
    /// Its evdev code (`KEY_A` is 30).
    pub code: u32,
    /// Pressed or released.
    pub pressed: bool,
    /// The modifiers held once this key is taken into account (pressing
    /// Shift gives Shift; releasing it, none).
    pub mods: Mods,
    /// Its keysym's name (`a`, `A`, `Return`, `ISO_Left_Tab`, `Shift_L`),
    /// with the modifiers held before it.
    pub keysym: String,
    /// The character of that keysym, whatever Ctrl does to the text
    /// (`a` for Ctrl+A), when it has a printable one.
    pub character: Option<char>,
    /// The character printed on the key in the layout in use: its first
    /// level, with no modifier (`2` for the key that types `@` with
    /// Shift on a US layout, `y` for the key at a US layout's `z` on a
    /// German one). What a shortcut names.
    pub plain: Option<char>,
    /// The text a press types (empty for a release, and for keys that
    /// type nothing); control characters included, as xkb makes them.
    pub text: String,
    /// The keymap says the key repeats while held (letters do,
    /// modifiers do not).
    pub repeats: bool,
    /// libinput's time of the event (monotonic).
    pub time: Duration,
}

/// What the Floor does with a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyOutcome {
    /// Send it to Live.
    Key(KeyInput),
    /// Switch to console `n` (Ctrl+Alt+Fn): Live never hears of it.
    SwitchVt(i32),
    /// Keep it: the release of a key whose press switched consoles.
    Kept,
}

/// The seat's keyboard: an xkb keymap and its state.
pub struct Keyboard {
    keymap: xkb::Keymap,
    state: xkb::State,
    /// Keys whose press the Floor kept: their releases are kept too.
    kept: Vec<u32>,
}

impl std::fmt::Debug for Keyboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Keyboard")
            .field("mods", &self.mods())
            .field("kept", &self.kept)
            .finish_non_exhaustive()
    }
}

impl Keyboard {
    /// A keyboard with the keymap `names` gives (the environment is not
    /// read: see [`KeymapNames::from_env`]).
    ///
    /// # Errors
    /// When xkb cannot build the keymap (an unknown layout, or no xkb
    /// data installed).
    pub fn new(names: &KeymapNames) -> Result<Keyboard, KeymapError> {
        let context = xkb::Context::new(xkb::CONTEXT_NO_ENVIRONMENT_NAMES);
        let keymap = xkb::Keymap::new_from_names(
            &context,
            &names.rules,
            &names.model,
            &names.layout,
            &names.variant,
            names.options.clone(),
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .ok_or_else(|| KeymapError(format!("xkb cannot make the keymap {names:?}")))?;
        let state = xkb::State::new(&keymap);
        Ok(Keyboard {
            keymap,
            state,
            kept: Vec::new(),
        })
    }

    /// The modifiers held now.
    #[must_use]
    pub fn mods(&self) -> Mods {
        let on = |name: &str| {
            self.state
                .mod_name_is_active(name, xkb::STATE_MODS_EFFECTIVE)
        };
        Mods {
            shift: on(xkb::MOD_NAME_SHIFT),
            ctrl: on(xkb::MOD_NAME_CTRL),
            alt: on(xkb::MOD_NAME_ALT),
            logo: on(xkb::MOD_NAME_LOGO),
        }
    }

    /// The key with evdev code `code` was pressed or released at `time`.
    pub fn key(&mut self, code: u32, pressed: bool, time: Duration) -> KeyOutcome {
        let Some(xkb_code) = code.checked_add(8) else {
            return KeyOutcome::Kept;
        };
        let keycode = xkb::Keycode::new(xkb_code);
        let held = self.mods();
        // The keysym and text come from the state before the key, as xkb
        // asks; the modifiers sent are those after it.
        let sym = self.state.key_get_one_sym(keycode);
        let layout = self.state.key_get_layout(keycode);
        let plain = self
            .keymap
            .key_get_syms_by_level(keycode, layout, 0)
            .first()
            .and_then(|s| char::from_u32(xkb::keysym_to_utf32(*s)))
            .filter(|c| !c.is_control());
        let text = if pressed {
            self.state.key_get_utf8(keycode)
        } else {
            String::new()
        };
        self.state.update_key(
            keycode,
            if pressed {
                xkb::KeyDirection::Down
            } else {
                xkb::KeyDirection::Up
            },
        );
        if pressed {
            if let Some(vt) = vt_key(sym, held) {
                if !self.kept.contains(&code) {
                    self.kept.push(code);
                }
                return KeyOutcome::SwitchVt(vt);
            }
        } else if let Some(i) = self.kept.iter().position(|c| *c == code) {
            self.kept.swap_remove(i);
            return KeyOutcome::Kept;
        }
        let character = char::from_u32(xkb::keysym_to_utf32(sym)).filter(|c| !c.is_control());
        KeyOutcome::Key(KeyInput {
            code,
            pressed,
            mods: self.mods(),
            keysym: xkb::keysym_get_name(sym),
            character,
            plain,
            text,
            repeats: self.keymap.key_repeats(keycode),
            time,
        })
    }
}

/// The console a key switches to: `XF86Switch_VT_1` to `_12` (what
/// Ctrl+Alt+F1 to F12 give in xkb's keymaps), or F1 to F12 with Ctrl and
/// Alt held (keymaps without those keysyms).
#[must_use]
pub fn vt_key(sym: Keysym, held: Mods) -> Option<i32> {
    let raw = sym.raw();
    let vt = |first: Keysym, last: Keysym| {
        (first.raw()..=last.raw())
            .contains(&raw)
            .then(|| i32::try_from(raw - first.raw() + 1).unwrap_or(0))
    };
    vt(Keysym::XF86_Switch_VT_1, Keysym::XF86_Switch_VT_12).or_else(|| {
        (held.ctrl && held.alt)
            .then(|| vt(Keysym::F1, Keysym::F12))
            .flatten()
    })
}

/// The pointer, as Live gets it. Distances are in pixels of the screen
/// (libinput's normalised units: a mouse at 1000 dpi moves one per dot).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointerInput {
    /// A mouse or touchpad moved by (`dx`, `dy`), after pointer
    /// acceleration; `unaccelerated` is the same motion before it.
    Motion {
        /// Across.
        dx: f64,
        /// Down.
        dy: f64,
        /// Before acceleration, across and down.
        unaccelerated: (f64, f64),
        /// libinput's time.
        time: Duration,
    },
    /// A device with absolute positions (a tablet, a virtual machine's
    /// pointer) is at (`x`, `y`), each from 0 to 1 of the screen.
    Absolute {
        /// Across, 0 to 1.
        x: f64,
        /// Down, 0 to 1.
        y: f64,
        /// libinput's time.
        time: Duration,
    },
    /// A button (evdev code, `0x110` is the left one) pressed or released.
    Button {
        /// The button.
        button: u32,
        /// Pressed or released.
        pressed: bool,
        /// libinput's time.
        time: Duration,
    },
    /// Scrolling by (`x`, `y`) pixels, positive right and down (as
    /// Wayland's axes), with wheel steps in 120ths of a step when it came
    /// from a wheel. Natural scrolling is libinput's (its default).
    Axis {
        /// Across.
        x: f64,
        /// Down.
        y: f64,
        /// Wheel steps across and down, in 120ths.
        steps: Option<(i32, i32)>,
        /// Whether fingers on a touchpad made it, and whether they lifted.
        fingers: Fingers,
        /// libinput's time.
        time: Duration,
    },
}

/// Whether fingers on a touchpad made a scroll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fingers {
    /// Not a touchpad's (a wheel, a trackball).
    Absent,
    /// On the touchpad, moving.
    Moving,
    /// Lifted: libinput's axis stop, with no distance.
    Lifted,
}

/// How the pointer speeds up with the hand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Acceleration {
    /// Faster moves go further (libinput's adaptive profile).
    #[default]
    Adaptive,
    /// The pointer moves as far as the hand at any speed (flat).
    Flat,
}

/// How one kind of pointing device behaves ([`InputSettings`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerSettings {
    /// Content follows the fingers (libinput's natural scrolling):
    /// scrolling down moves the content up.
    pub natural_scroll: bool,
    /// How the pointer speeds up.
    pub acceleration: Acceleration,
    /// Pointer speed, -1 (slowest) to 1 (fastest); 0 is libinput's.
    pub speed: f64,
    /// Scrolls go this many times as far (0.1 to 10).
    pub scroll_speed: f64,
    /// A tap on the pad clicks (touchpads).
    pub tap_to_click: bool,
}

impl PointerSettings {
    /// A mouse's defaults: scrolling as libinput has it, adaptive.
    pub const MOUSE: PointerSettings = PointerSettings {
        natural_scroll: false,
        acceleration: Acceleration::Adaptive,
        speed: 0.0,
        scroll_speed: 1.0,
        tap_to_click: false,
    };

    /// A touchpad's defaults: as a mouse's, and tapping clicks.
    pub const TOUCHPAD: PointerSettings = PointerSettings {
        tap_to_click: true,
        ..PointerSettings::MOUSE
    };

    /// `input` with a scroll's distance times [`scroll_speed`]
    /// (wheel steps too); anything else as it is. A speed that is not
    /// from 0.1 to 10 is 1.
    ///
    /// [`scroll_speed`]: PointerSettings::scroll_speed
    #[must_use]
    pub fn scroll(&self, input: PointerInput) -> PointerInput {
        let k = Some(self.scroll_speed)
            .filter(|k| (0.1..=10.0).contains(k))
            .unwrap_or(1.0);
        match input {
            PointerInput::Axis {
                x,
                y,
                steps,
                fingers,
                time,
            } => PointerInput::Axis {
                x: x * k,
                y: y * k,
                steps: steps.map(|(sx, sy)| {
                    let by = |s: i32| (f64::from(s) * k).round() as i32;
                    (by(sx), by(sy))
                }),
                fingers,
                time,
            },
            other => other,
        }
    }
}

/// How the seat's pointing devices behave (`seat.toml`'s `[mouse]` and
/// `[touchpad]`): a touchpad is a device that taps; every other pointing
/// device (mice, trackballs, trackpoints) is a mouse.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputSettings {
    /// Mice and every pointing device but touchpads.
    pub mouse: PointerSettings,
    /// Touchpads.
    pub touchpad: PointerSettings,
}

impl Default for InputSettings {
    fn default() -> Self {
        InputSettings {
            mouse: PointerSettings::MOUSE,
            touchpad: PointerSettings::TOUCHPAD,
        }
    }
}

impl InputSettings {
    /// The settings a scroll from `source` goes by: fingers are a
    /// touchpad's, wheels and the rest a mouse's.
    #[must_use]
    pub fn for_scroll(&self, source: ScrollSource) -> &PointerSettings {
        match source {
            ScrollSource::Finger => &self.touchpad,
            ScrollSource::Wheel | ScrollSource::Continuous => &self.mouse,
        }
    }
}

/// Where a scroll came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollSource {
    /// A wheel, or a tilted wheel: steps.
    Wheel,
    /// Fingers on a touchpad: pixels.
    Finger,
    /// A trackball or a button held while moving: pixels.
    Continuous,
}

/// A scroll from `source`: `amount` across and down in pixels, and for a
/// wheel `v120` in 120ths of a step (each `None` when the axis did not
/// move). The stop a touchpad sends when the fingers lift (no distance on
/// an axis it reports) is [`Fingers::Lifted`]; `None` when nothing else
/// moved.
#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub fn axis(
    source: ScrollSource,
    amount: (Option<f64>, Option<f64>),
    v120: (Option<f64>, Option<f64>),
    time: Duration,
) -> Option<PointerInput> {
    let finite = |v: Option<f64>| v.filter(|v| v.is_finite()).unwrap_or(0.0);
    let (x, y) = (finite(amount.0), finite(amount.1));
    let steps = match source {
        ScrollSource::Wheel if v120.0.is_some() || v120.1.is_some() => {
            Some((finite(v120.0).round() as i32, finite(v120.1).round() as i32))
        }
        _ => None,
    };
    let still = x == 0.0 && y == 0.0 && steps.is_none_or(|s| s == (0, 0));
    let fingers = match source {
        ScrollSource::Finger if still && (amount.0.is_some() || amount.1.is_some()) => {
            Fingers::Lifted
        }
        ScrollSource::Finger => Fingers::Moving,
        ScrollSource::Wheel | ScrollSource::Continuous => Fingers::Absent,
    };
    if still && fingers != Fingers::Lifted {
        return None;
    }
    Some(PointerInput::Axis {
        x,
        y,
        steps,
        fingers,
        time,
    })
}

/// An absolute position (`x`, `y`, each a fraction of the device's
/// area), kept on the screen.
#[must_use]
pub fn absolute(x: f64, y: f64, time: Duration) -> Option<PointerInput> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    Some(PointerInput::Absolute {
        x: x.clamp(0.0, 1.0),
        y: y.clamp(0.0, 1.0),
        time,
    })
}

/// A relative motion; `None` when it is not a number.
#[must_use]
pub fn motion(
    delta: (f64, f64),
    unaccelerated: (f64, f64),
    time: Duration,
) -> Option<PointerInput> {
    let ok = |v: (f64, f64)| v.0.is_finite() && v.1.is_finite();
    if !ok(delta) || !ok(unaccelerated) {
        return None;
    }
    Some(PointerInput::Motion {
        dx: delta.0,
        dy: delta.1,
        unaccelerated,
        time,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Duration = Duration::from_millis(7);
    const KEY_A: u32 = 30;
    const KEY_LEFTSHIFT: u32 = 42;
    const KEY_LEFTCTRL: u32 = 29;
    const KEY_LEFTALT: u32 = 56;
    const KEY_ENTER: u32 = 28;
    const KEY_F3: u32 = 61;
    const KEY_Y: u32 = 21;
    const KEY_SEMICOLON: u32 = 39;

    /// A keyboard of `layout` and `options`, or `None` (said) when xkb
    /// has no data here.
    fn keyboard(layout: &str, options: Option<&str>) -> Option<Keyboard> {
        let names = KeymapNames {
            layout: layout.into(),
            options: options.map(Into::into),
            ..KeymapNames::default()
        };
        match Keyboard::new(&names) {
            Ok(k) => Some(k),
            Err(e) => {
                eprintln!("SKIPPING: {e}");
                None
            }
        }
    }

    fn sent(outcome: KeyOutcome) -> KeyInput {
        match outcome {
            KeyOutcome::Key(k) => k,
            other => panic!("expected a key for Live, got {other:?}"),
        }
    }

    #[test]
    fn t40_keymap_names_come_from_the_environment() {
        let env = |k: &str| match k {
            "XKB_DEFAULT_LAYOUT" => Some("us,de".to_owned()),
            "XKB_DEFAULT_OPTIONS" => Some("grp:alt_shift_toggle".to_owned()),
            "XKB_DEFAULT_MODEL" => Some(String::new()),
            _ => None,
        };
        assert_eq!(
            KeymapNames::from_env(env),
            KeymapNames {
                layout: "us,de".into(),
                options: Some("grp:alt_shift_toggle".into()),
                ..KeymapNames::default()
            }
        );
        // Empty options are none.
        let names = KeymapNames::from_env(|k| (k == "XKB_DEFAULT_OPTIONS").then(String::new));
        assert_eq!(names.options, None);
    }

    #[test]
    fn t41_a_key_carries_its_code_keysym_text_and_modifiers() {
        let Some(mut kb) = keyboard("us", None) else {
            return;
        };
        let a = sent(kb.key(KEY_A, true, T));
        assert_eq!(
            a,
            KeyInput {
                code: KEY_A,
                pressed: true,
                mods: Mods::default(),
                keysym: "a".into(),
                character: Some('a'),
                plain: Some('a'),
                text: "a".into(),
                repeats: true,
                time: T,
            }
        );
        let up = sent(kb.key(KEY_A, false, T));
        assert!(!up.pressed && up.text.is_empty());
        // Shift: held after its press, and it makes capitals.
        let shift = sent(kb.key(KEY_LEFTSHIFT, true, T));
        assert!(shift.mods.shift, "{shift:?}");
        assert_eq!(shift.keysym, "Shift_L");
        assert!(!shift.repeats, "modifiers do not repeat");
        let a = sent(kb.key(KEY_A, true, T));
        assert_eq!((a.keysym.as_str(), a.text.as_str()), ("A", "A"));
        assert!(a.mods.shift);
        let released = sent(kb.key(KEY_LEFTSHIFT, false, T));
        assert!(!released.mods.shift);
        kb.key(KEY_A, false, T);
        // Ctrl+A: a control character as text, the letter as character.
        kb.key(KEY_LEFTCTRL, true, T);
        let ctrl_a = sent(kb.key(KEY_A, true, T));
        assert!(ctrl_a.mods.ctrl);
        assert_eq!(ctrl_a.character, Some('a'));
        assert_eq!(ctrl_a.text, "\u{1}");
        kb.key(KEY_A, false, T);
        kb.key(KEY_LEFTCTRL, false, T);
        // Enter types a carriage return and has no printable character.
        let enter = sent(kb.key(KEY_ENTER, true, T));
        assert_eq!(enter.keysym, "Return");
        assert_eq!(enter.character, None);
        assert_eq!(enter.text, "\r");
    }

    #[test]
    fn t42_another_layout_and_a_layout_switch_by_xkb_options() {
        // German: Y and Z trade places, and ; is ö.
        let Some(mut de) = keyboard("de", None) else {
            return;
        };
        assert_eq!(sent(de.key(KEY_Y, true, T)).text, "z");
        assert_eq!(sent(de.key(KEY_SEMICOLON, true, T)).text, "ö");
        // us,de with Alt+Shift switching: Alt down, Shift down switches.
        let Some(mut kb) = keyboard("us,de", Some("grp:alt_shift_toggle")) else {
            return;
        };
        assert_eq!(sent(kb.key(KEY_Y, true, T)).text, "y");
        kb.key(KEY_Y, false, T);
        kb.key(KEY_LEFTALT, true, T);
        kb.key(KEY_LEFTSHIFT, true, T);
        kb.key(KEY_LEFTSHIFT, false, T);
        kb.key(KEY_LEFTALT, false, T);
        assert_eq!(sent(kb.key(KEY_Y, true, T)).text, "z");
    }

    #[test]
    fn t43_ctrl_alt_f1_to_f12_switch_consoles_and_never_reach_live() {
        let ctrl_alt = Mods {
            ctrl: true,
            alt: true,
            ..Mods::default()
        };
        assert_eq!(vt_key(Keysym::XF86_Switch_VT_1, Mods::default()), Some(1));
        assert_eq!(vt_key(Keysym::XF86_Switch_VT_12, Mods::default()), Some(12));
        assert_eq!(vt_key(Keysym::F3, ctrl_alt), Some(3));
        assert_eq!(vt_key(Keysym::F12, ctrl_alt), Some(12));
        // F3 alone, Ctrl+F3, F13 with Ctrl+Alt, a letter: not a switch.
        assert_eq!(vt_key(Keysym::F3, Mods::default()), None);
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        assert_eq!(vt_key(Keysym::F3, ctrl), None);
        assert_eq!(vt_key(Keysym::F13, ctrl_alt), None);
        assert_eq!(vt_key(Keysym::a, ctrl_alt), None);

        // Through the keymap: Ctrl and Alt go to Live, F3 does not, nor
        // its release; F3 alone does.
        let Some(mut kb) = keyboard("us", None) else {
            return;
        };
        assert!(sent(kb.key(KEY_LEFTCTRL, true, T)).mods.ctrl);
        assert!(sent(kb.key(KEY_LEFTALT, true, T)).mods.alt);
        assert_eq!(kb.key(KEY_F3, true, T), KeyOutcome::SwitchVt(3));
        assert_eq!(kb.key(KEY_F3, false, T), KeyOutcome::Kept);
        kb.key(KEY_LEFTALT, false, T);
        kb.key(KEY_LEFTCTRL, false, T);
        let f3 = sent(kb.key(KEY_F3, true, T));
        assert_eq!(f3.keysym, "F3");
        assert!(matches!(kb.key(KEY_F3, false, T), KeyOutcome::Key(_)));
    }

    #[test]
    fn t44_pointer_motion_and_buttons_go_as_they_came() {
        assert_eq!(
            motion((3.5, -2.0), (2.0, -1.0), T),
            Some(PointerInput::Motion {
                dx: 3.5,
                dy: -2.0,
                unaccelerated: (2.0, -1.0),
                time: T,
            })
        );
        assert_eq!(motion((f64::NAN, 0.0), (0.0, 0.0), T), None);
        assert_eq!(
            absolute(0.25, 1.5, T),
            Some(PointerInput::Absolute {
                x: 0.25,
                y: 1.0,
                time: T
            })
        );
        assert_eq!(absolute(f64::INFINITY, 0.0, T), None);
    }

    #[test]
    fn t45_wheels_scroll_in_steps_and_fingers_in_pixels() {
        // One wheel click down: 15 px and 120ths of a step.
        assert_eq!(
            axis(
                ScrollSource::Wheel,
                (None, Some(15.0)),
                (None, Some(120.0)),
                T
            ),
            Some(PointerInput::Axis {
                x: 0.0,
                y: 15.0,
                steps: Some((0, 120)),
                fingers: Fingers::Absent,
                time: T,
            })
        );
        // A high-resolution wheel's part of a step.
        assert_eq!(
            axis(
                ScrollSource::Wheel,
                (Some(-3.75), None),
                (Some(-30.0), None),
                T
            ),
            Some(PointerInput::Axis {
                x: -3.75,
                y: 0.0,
                steps: Some((-30, 0)),
                fingers: Fingers::Absent,
                time: T,
            })
        );
        // Two fingers: pixels, no steps.
        assert_eq!(
            axis(
                ScrollSource::Finger,
                (Some(1.5), Some(-4.0)),
                (None, None),
                T
            ),
            Some(PointerInput::Axis {
                x: 1.5,
                y: -4.0,
                steps: None,
                fingers: Fingers::Moving,
                time: T,
            })
        );
        // The stop when fingers lift: their lift; nothing at all: no message.
        assert_eq!(
            axis(
                ScrollSource::Finger,
                (Some(0.0), Some(0.0)),
                (None, None),
                T
            ),
            Some(PointerInput::Axis {
                x: 0.0,
                y: 0.0,
                steps: None,
                fingers: Fingers::Lifted,
                time: T,
            })
        );
        assert_eq!(
            axis(ScrollSource::Finger, (None, None), (None, None), T),
            None
        );
        assert_eq!(
            axis(ScrollSource::Continuous, (None, None), (None, None), T),
            None
        );
    }

    #[test]
    fn scrolls_go_as_far_as_the_settings_say_and_fingers_go_by_the_touchpads() {
        let settings = InputSettings {
            mouse: PointerSettings {
                scroll_speed: 0.5,
                ..PointerSettings::MOUSE
            },
            touchpad: PointerSettings {
                scroll_speed: 2.0,
                ..PointerSettings::TOUCHPAD
            },
        };
        let wheel = axis(
            ScrollSource::Wheel,
            (None, Some(15.0)),
            (None, Some(120.0)),
            T,
        )
        .expect("a scroll");
        assert_eq!(
            settings.for_scroll(ScrollSource::Wheel).scroll(wheel),
            PointerInput::Axis {
                x: 0.0,
                y: 7.5,
                steps: Some((0, 60)),
                fingers: Fingers::Absent,
                time: T,
            }
        );
        let fingers =
            axis(ScrollSource::Finger, (Some(1.5), None), (None, None), T).expect("a scroll");
        assert_eq!(
            settings.for_scroll(ScrollSource::Finger).scroll(fingers),
            PointerInput::Axis {
                x: 3.0,
                y: 0.0,
                steps: None,
                fingers: Fingers::Moving,
                time: T,
            }
        );
        // Out of range: as it is. Not a scroll: as it is.
        let wild = PointerSettings {
            scroll_speed: f64::NAN,
            ..PointerSettings::MOUSE
        };
        assert_eq!(wild.scroll(wheel), wheel);
        let click = PointerInput::Button {
            button: 0x110,
            pressed: true,
            time: T,
        };
        assert_eq!(settings.mouse.scroll(click), click);
        assert!(InputSettings::default().touchpad.tap_to_click);
        assert!(!InputSettings::default().mouse.natural_scroll);
    }
}
