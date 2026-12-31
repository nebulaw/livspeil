// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`KeyRecorder`]: a keycap that shows a shortcut and, pressed, records a
//! new one.

use livspeil_ui_core::{
    App, Element, ElementId, EventCx, Key, KeyEvent, Keystroke, Model, NamedKey, Phase, Render,
    SharedString, View, ViewContext, div, text,
};

use crate::button::press_look;
use crate::menu::format_keystroke_as;
use crate::semantics::{Role, SemanticAction, Semantics};
use crate::style::{self, metrics};

/// What the keycap says while it waits for keys.
pub const RECORDING_PROMPT: &str = "Press keys\u{2026}";
/// What it says after a key without a modifier.
pub const MODIFIER_PROMPT: &str = "Add a modifier";
/// What it says when there is no shortcut.
pub const NO_SHORTCUT: &str = "Not set";

/// Where a key recorder is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recording {
    /// It shows its shortcut.
    Idle,
    /// It waits for keys ([`RECORDING_PROMPT`]).
    Listening,
    /// The last key had no modifier ([`MODIFIER_PROMPT`]); it still waits.
    NeedsModifier,
}

/// What a key pressed while recording does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    /// A modifier alone, or a key with no name: wait for the rest.
    Wait,
    /// Escape: stop, and keep the shortcut there was.
    Cancel,
    /// Delete or Backspace: stop, with no shortcut.
    Clear,
    /// A key without a modifier: ask for one.
    NeedsModifier,
    /// The new shortcut.
    Take(Keystroke),
}

impl Heard {
    /// What `key`, pressed while recording, does.
    #[must_use]
    pub fn of(key: &KeyEvent) -> Heard {
        let m = key.modifiers;
        let modified = m.ctrl || m.alt || m.cmd || m.shift;
        match key.key {
            Key::Unnamed => Heard::Wait,
            Key::Named(NamedKey::Escape) if !modified => Heard::Cancel,
            Key::Named(NamedKey::Backspace | NamedKey::Delete) if !modified => Heard::Clear,
            _ if !modified => Heard::NeedsModifier,
            _ => Heard::Take(key.keystroke()),
        }
    }
}

/// A keycap bound to a `Model<Option<Keystroke>>`: it shows the shortcut
/// with the platform's labels ([`App::key_labels`]), or [`NO_SHORTCUT`].
/// Pressed (a click, Space or Enter), it records: it says
/// [`RECORDING_PROMPT`], the next key with at least one modifier becomes
/// the value, Escape or the focus going elsewhere stops it and keeps the
/// value, Delete or Backspace stops it with no shortcut, and another key
/// without a modifier asks for one. While it records it
/// claims every key (`Element::claims_keys`), so a desktop's own shortcuts
/// reach it too. Its sizes are `components.key_recorder`.
#[derive(Debug)]
pub struct KeyRecorder {
    /// The shortcut.
    pub value: Model<Option<Keystroke>>,
    /// Accessible name (the action the shortcut does).
    pub label: Option<SharedString>,
    /// Disabled.
    pub disabled: bool,
    /// Element name (`key-recorder` unless set).
    name: Option<SharedString>,
    recording: Recording,
    /// The keycap while it records, to stop when the focus leaves it.
    keycap: Option<ElementId>,
    /// Whether it follows the focus already.
    watching: bool,
}

impl KeyRecorder {
    /// A recorder of the shortcut in `value`.
    #[must_use]
    pub fn new(value: Model<Option<Keystroke>>) -> Self {
        KeyRecorder {
            value,
            label: None,
            disabled: false,
            name: None,
            recording: Recording::Idle,
            keycap: None,
            watching: false,
        }
    }

    /// Accessible name.
    #[must_use]
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Disable.
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Element name, unique in the window (default `key-recorder`).
    #[must_use]
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Where it is.
    #[must_use]
    pub fn recording(&self) -> Recording {
        self.recording
    }

    /// Whether it records.
    #[must_use]
    pub fn is_recording(&self) -> bool {
        self.recording != Recording::Idle
    }

    /// What the keycap says.
    #[must_use]
    pub fn shown(&self, app: &App) -> String {
        match self.recording {
            Recording::Listening => RECORDING_PROMPT.to_owned(),
            Recording::NeedsModifier => MODIFIER_PROMPT.to_owned(),
            Recording::Idle => match self.value.read(app) {
                Some(k) => format_keystroke_as(k, app.key_labels()),
                None => NO_SHORTCUT.to_owned(),
            },
        }
    }

    /// Semantics: a `Button` named by the label, its value what it says.
    #[must_use]
    pub fn semantics(&self, app: &App) -> Semantics {
        Semantics::new(Role::Button)
            .label_opt(self.label.as_deref())
            .value(self.shown(app))
            .interactive(
                self.disabled,
                &[SemanticAction::Click, SemanticAction::Focus],
            )
    }
}

/// Start recording on the keycap `keycap`, and stop when the focus leaves it.
fn start(recorder: &View<KeyRecorder>, keycap: ElementId, cx: &mut EventCx<'_>) {
    let watch = recorder.update(cx, |r, vcx| {
        r.recording = Recording::Listening;
        r.keycap = Some(keycap);
        vcx.notify();
        !std::mem::replace(&mut r.watching, true)
    });
    if watch {
        let recorder = *recorder;
        cx.observe_focus(recorder.id(), move |app| {
            let gone = match recorder.read(app).keycap {
                Some(keycap) => !app.keys_reach(keycap),
                None => false,
            };
            if gone {
                stop(&recorder, app);
            }
        });
    }
}

fn stop(recorder: &View<KeyRecorder>, app: &mut App) {
    recorder.update(app, |r, vcx| {
        if r.recording != Recording::Idle {
            r.recording = Recording::Idle;
            r.keycap = None;
            vcx.notify();
        }
    });
}

/// A key pressed while recording.
fn heard(recorder: &View<KeyRecorder>, key: &KeyEvent, cx: &mut EventCx<'_>) {
    match Heard::of(key) {
        Heard::Wait => {}
        Heard::Cancel => stop(recorder, cx),
        Heard::NeedsModifier => recorder.update(cx, |r, vcx| {
            r.recording = Recording::NeedsModifier;
            vcx.notify();
        }),
        Heard::Clear => {
            put(recorder, None, cx);
            stop(recorder, cx);
        }
        Heard::Take(keystroke) => {
            put(recorder, Some(keystroke), cx);
            stop(recorder, cx);
        }
    }
}

/// Set the recorder's value to `keystroke`, if it holds another.
fn put(recorder: &View<KeyRecorder>, keystroke: Option<Keystroke>, app: &mut App) {
    let value = recorder.read(app).value;
    value.update(app, |v, cx| {
        if *v != keystroke {
            *v = keystroke;
            cx.notify();
        }
    });
}

impl Render for KeyRecorder {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let look = theme.tokens.components.key_recorder;
        let c = theme.colors();
        let m = metrics(&theme);
        let view = cx.view();
        let recording = self.is_recording();
        let empty = !recording && self.value.read(cx).is_none();
        let words = text(self.shown(cx))
            .key("keys")
            .font_size(look.text_size)
            .font_weight(if recording { 400.0 } else { 500.0 })
            .text_color(if recording || empty {
                c.text_secondary
            } else {
                c.text_primary
            })
            .hit_test(false);
        let mut keycap = div()
            .name(self.name.clone().unwrap_or_else(|| "key-recorder".into()))
            .flex_row()
            .items_center()
            .h(look.height)
            .px(look.pad_x)
            .rounded(m.radius)
            .bg(c.surface[2])
            .claims_keys(recording);
        keycap = if recording {
            keycap.border(2.0, c.focus_ring)
        } else {
            keycap.border(1.0, style::hairline(&theme))
        };
        keycap = self.semantics(cx).apply(keycap);
        if self.disabled {
            return style::disabled(keycap.child(words), true);
        }
        let keycap = keycap
            .focusable()
            .focus_visual(|r| r.border_color(c.focus_ring))
            .hover(|r| r.bg(c.surface[3]))
            .on_click(move |_, cx| {
                let keycap = cx.element_id();
                start(&view, keycap, cx);
            })
            .on_key(Phase::Bubble, move |ev, cx| {
                if ev.pressed && view.read(cx).is_recording() {
                    heard(&view, ev, cx);
                    cx.stop_propagation();
                }
            });
        press_look(&theme, keycap, c.surface[3], words)
    }
}
