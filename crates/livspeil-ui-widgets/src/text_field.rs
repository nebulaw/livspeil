// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`TextField`]: single-line text input on `livspeil-ui-text`'s `Editor`.

use std::rc::Rc;

use livspeil_ui_core::{
    App, DragPhase, Element, EventCx, Render, SharedString, ValueRequest, View, ViewContext,
    actions as core, div, icon,
};
use livspeil_ui_layout::style::{JustifyContent, LengthPercentage};
use livspeil_ui_layout::{Point, Rect};
use livspeil_ui_theme::{MotionClass, Theme};

use crate::env::Env;
use crate::icon_button::{IconButton, button_side};
use crate::keymap::actions;
use crate::semantics::{Role, SemanticAction, Semantics};
use crate::style::{self, metrics};
use crate::text_box::{CARET_WIDTH, Outcome, TextBox};

/// Called with the new text after an edit, or the text on submit.
pub type TextFn = Rc<dyn Fn(&str, &mut App)>;

/// Every action a text field handles.
pub(crate) const TEXT_ACTIONS: &[&str] = &[
    actions::MOVE_LEFT,
    actions::MOVE_RIGHT,
    actions::SELECT_LEFT,
    actions::SELECT_RIGHT,
    actions::MOVE_WORD_LEFT,
    actions::MOVE_WORD_RIGHT,
    actions::SELECT_WORD_LEFT,
    actions::SELECT_WORD_RIGHT,
    actions::MOVE_HOME,
    actions::MOVE_END,
    actions::SELECT_HOME,
    actions::SELECT_END,
    actions::DELETE_BACKWARD,
    actions::DELETE_FORWARD,
    actions::DELETE_WORD_BACKWARD,
    actions::DELETE_WORD_FORWARD,
    actions::SELECT_ALL,
    actions::COPY,
    actions::CUT,
    actions::PASTE,
    actions::UNDO,
    actions::REDO,
    actions::TEXT_KEY,
];

/// How large a field is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FieldSize {
    pub(crate) font: f32,
    pub(crate) height: f32,
    pub(crate) caret: f32,
}

type SizeFn = Rc<dyn Fn(&Theme) -> FieldSize>;

/// A single-line text input.
///
/// - Caret and selection from `livspeil-ui-text` layout hit testing; click
///   places the caret, Shift+click and drag extend, double-click selects a
///   word, triple-click all. The field scrolls horizontally to keep the
///   caret visible.
/// - Keyboard (key context `TextField`): arrows (visual, bidi-aware),
///   Ctrl/Alt+arrows by word, Home/End, Shift extends, Backspace/Delete
///   (Ctrl/Alt by word), select all, copy/cut/paste through
///   [`Env`]'s clipboard, undo/redo (typing is grouped). Enter submits.
///   All are keymap actions (`text.*`, `edit.*`).
/// - IME: the preedit is shown at the caret with a thin underline (thick
///   under the IME's target range); commit inserts it as one undo step.
/// - Placeholder when empty; focus shows the caret and an accent border,
///   however the field got the keyboard (plus the core focus ring when
///   focused from the keyboard). A field can lead with an icon
///   ([`TextField::icon`]) and end with a button that empties it
///   ([`TextField::clearable`]), both inside its frame, so a search field
///   is a field like any other and shows its focus the same way. A
///   [`bare`] field drops the frame: transparent, no border, no hover, no
///   inner padding, and so no focus of its own: text sits where its
///   container puts it, for a panel whose only field always has the
///   keyboard (a launcher's query).
///
/// The focusable element is named [`TextField::element_name`].
pub struct TextField {
    env: Env,
    tb: TextBox,
    placeholder: Option<SharedString>,
    label: Option<SharedString>,
    /// `None`: as wide as what it is in.
    width: Option<f32>,
    /// Asked at every render, so the field follows the theme.
    size: SizeFn,
    disabled: bool,
    bare: bool,
    /// The icon before the text.
    icon: Option<SharedString>,
    /// The label of the button that empties it, if it has one.
    clear: Option<SharedString>,
    on_change: Option<TextFn>,
    on_submit: Option<TextFn>,
    name: Option<SharedString>,
}

impl std::fmt::Debug for TextField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextField")
            .field("text_box", &self.tb)
            .field("placeholder", &self.placeholder)
            .finish_non_exhaustive()
    }
}

impl TextField {
    /// A 200 px wide field with initial `text`.
    #[must_use]
    pub fn new(env: &Env, text: &str) -> Self {
        TextField {
            env: env.clone(),
            tb: TextBox::new(env, &crate::text_box::single_line(text), 13.0, false),
            placeholder: None,
            label: None,
            width: Some(200.0),
            size: Rc::new(|theme| {
                let m = metrics(theme);
                FieldSize {
                    font: m.font,
                    height: m.height,
                    caret: CARET_WIDTH,
                }
            }),
            disabled: false,
            bare: false,
            icon: None,
            clear: None,
            on_change: None,
            on_submit: None,
            name: None,
        }
    }

    /// Placeholder shown when empty.
    #[must_use]
    pub fn placeholder(mut self, p: impl Into<SharedString>) -> Self {
        self.placeholder = Some(p.into());
        self
    }

    /// Accessible name.
    #[must_use]
    pub fn label(mut self, l: impl Into<SharedString>) -> Self {
        self.label = Some(l.into());
        self
    }

    /// Width.
    #[must_use]
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }

    /// Be as wide as what the field is in, instead of a fixed width.
    #[must_use]
    pub fn fill(mut self) -> Self {
        self.width = None;
        self
    }

    /// Font size in px (the theme's body size unless set); the field grows
    /// to twice it, so a large query keeps its proportions.
    #[must_use]
    pub fn font_size(self, size: f32) -> Self {
        self.sized_by(move |_| FieldSize {
            font: size,
            height: size * 2.0,
            caret: CARET_WIDTH,
        })
    }

    /// As large as `size` says for the theme.
    pub(crate) fn sized_by(mut self, size: impl Fn(&Theme) -> FieldSize + 'static) -> Self {
        self.size = Rc::new(size);
        self
    }

    /// Extra letter spacing in em, negative to tighten (macOS queries run
    /// slightly tight at display sizes). The layout is rebuilt from it, so
    /// the caret and selection sit on the glyphs.
    #[must_use]
    pub fn tracking(mut self, em: f32) -> Self {
        self.tb.set_tracking(em);
        self
    }

    /// No frame of its own: transparent, no border, no hover, no inner
    /// padding. For a query field inside a panel that provides the padding.
    #[must_use]
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    /// Lead with the icon `name` (a Boxicons name), inside the frame, in
    /// the tertiary text color: what the field is for (a search).
    #[must_use]
    pub fn icon(mut self, name: impl Into<SharedString>) -> Self {
        self.icon = Some(name.into());
        self
    }

    /// End with a button named `label` while there is text: it empties the
    /// field (one undo step) and tells [`TextField::on_change`].
    #[must_use]
    pub fn clearable(mut self, label: impl Into<SharedString>) -> Self {
        self.clear = Some(label.into());
        self
    }

    /// Disable.
    #[must_use]
    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    /// Element name (must be unique; default `textfield:<entity>`).
    #[must_use]
    pub fn name(mut self, n: impl Into<SharedString>) -> Self {
        self.name = Some(n.into());
        self
    }

    /// Called after every edit with the new text.
    #[must_use]
    pub fn on_change(mut self, f: impl Fn(&str, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    /// Called on Enter with the text.
    #[must_use]
    pub fn on_submit(mut self, f: impl Fn(&str, &mut App) + 'static) -> Self {
        self.on_submit = Some(Rc::new(f));
        self
    }

    /// The committed text.
    #[must_use]
    pub fn text(&self) -> &str {
        self.tb.editor.text()
    }

    /// The editor (selection, preedit, undo state).
    #[must_use]
    pub fn editor(&self) -> &livspeil_ui_text::Editor {
        &self.tb.editor
    }

    /// Horizontal scroll offset.
    #[must_use]
    pub fn scroll(&self) -> f32 {
        self.tb.scroll
    }

    /// Change what is shown when empty.
    pub fn set_placeholder(&mut self, p: impl Into<SharedString>) {
        self.placeholder = Some(p.into());
    }

    /// Replace the text (not undoable).
    pub fn set_text(&mut self, text: &str) {
        self.tb.editor.set_text(&crate::text_box::single_line(text));
    }

    /// The focusable element's name for `view`.
    #[must_use]
    pub fn element_name(view: &View<TextField>, app: &App) -> String {
        view.read(app)
            .name
            .as_deref()
            .map_or_else(|| style::entity_name("textfield", view.id()), str::to_owned)
    }

    /// Semantics: `TextInput` with value, placeholder and selection.
    #[must_use]
    pub fn semantics(&self) -> Semantics {
        let sel = self.tb.editor.selection();
        let mut s = Semantics::new(Role::TextInput)
            .label_opt(self.label.as_deref())
            .value(self.text())
            .placeholder(self.placeholder.as_deref())
            .interactive(
                self.disabled,
                &[
                    SemanticAction::Focus,
                    SemanticAction::SetValue,
                    SemanticAction::SetTextSelection,
                    SemanticAction::Clipboard,
                ],
            );
        s.text_selection = Some((sel.anchor, sel.focus));
        s
    }
}

/// Run `f` on the field, then fire `on_change` if the text changed.
fn edit(view: View<TextField>, cx: &mut App, f: impl FnOnce(&mut TextField, f32) -> Outcome) {
    let size = (view.read(cx).size)(cx.theme()).font;
    let changed = view.update(cx, |tf, vcx| {
        let out = f(tf, size);
        if out != Outcome::Ignored {
            vcx.notify();
        }
        (out == Outcome::Edited)
            .then(|| tf.on_change.clone().map(|cb| (cb, tf.text().to_owned())))
            .flatten()
    });
    if let Some((cb, text)) = changed {
        cb(&text, cx);
    }
}

/// A pointer position in text coordinates.
fn local(cx: &EventCx<'_>, tf: &TextField, p: Point, height: f32, pad: f32) -> Point {
    let b = cx.bounds();
    let p = cx.layout_position(p);
    Point::new(
        p.x - b.x - pad + tf.tb.scroll,
        p.y - b.y - tf.tb.text_y(height),
    )
}

impl Render for TextField {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let view = cx.view();
        let theme = cx.theme().clone();
        let m = metrics(&theme);
        let c = theme.colors();
        let name = self
            .name
            .as_deref()
            .map_or_else(|| style::entity_name("textfield", view.id()), str::to_owned);
        let focused = !self.disabled && self.env.is_focused(cx, &name);
        if !focused {
            self.tb.editor.break_undo_group();
        }
        let FieldSize {
            font,
            height,
            caret,
        } = (self.size)(&theme);
        self.tb.caret_width = caret;
        let pad = if self.bare { 0.0 } else { m.pad_x };
        self.tb.set_face(&theme);
        self.tb.refresh(&self.env, font);
        // A field that fills knows its width once it has been laid out.
        let width = self.width.or_else(|| {
            let laid_out = cx.bounds(cx.find(&name)?)?;
            Some(laid_out.width)
        });
        // Its icon and its clear button take room from the text.
        let clear = self
            .clear
            .clone()
            .filter(|_| !self.disabled && !self.text().is_empty());
        let button = button_side(m.icon);
        let lead = if self.icon.is_some() {
            m.icon + m.gap
        } else {
            0.0
        };
        let trail = if clear.is_some() { button } else { 0.0 };
        let text_x = pad + lead;
        if let Some(width) = width {
            self.tb.keep_caret_visible(width - text_x - pad - trail);
        }
        let el = div().name(name);
        let el = match self.width {
            Some(width) => el.size(width, height),
            None => el.w_full().h(height),
        };
        let mut el = el.clip();
        if !self.bare {
            let border = if focused {
                theme.accent()
            } else {
                style::hairline(&theme)
            };
            el = el.rounded(m.radius).bg(c.surface[1]).border(1.0, border);
        }
        let mut el = el.transition(MotionClass::Micro).children(self.tb.elements(
            &theme,
            height,
            text_x,
            focused,
            c.text_primary,
            self.placeholder.as_deref(),
        ));
        if let Some(name) = self.icon.clone() {
            let y = ((height - m.icon) / 2.0).round();
            el = el.child(
                icon(name)
                    .key("icon")
                    .absolute(Rect::new(pad, y, m.icon, m.icon))
                    .text_color(c.text_tertiary)
                    .hit_test(false),
            );
        }
        if let Some(label) = clear {
            // At the end of the field, in its flow: the text is placed
            // apart from it.
            let end = (pad - m.gap).max(0.0);
            el = el.flex_row().items_center().style(|s| {
                s.justify_content = JustifyContent::FLEX_END;
                s.padding.right = LengthPercentage::length(end);
            });
            let empty = IconButton::new("basic/bx-x-circle", label)
                .icon_px(m.icon)
                .quiet()
                .on_click(move |_, cx| {
                    edit(view, cx, |tf, _| {
                        tf.tb.editor.select_all();
                        tf.tb.editor.insert("");
                        Outcome::Edited
                    });
                })
                .render(&theme);
            el = el.child(empty.key("clear"));
        }
        el = self.semantics().apply(el);
        if self.disabled {
            return style::disabled(el, true);
        }
        let env = self.env.clone();
        el = el.key_context("TextField").focusable();
        if !self.bare {
            el = el.hover(|r| r.bg(c.surface[2]));
        }
        el = el
            .on_pointer_down(move |ev, cx| {
                env.sync_focus(cx);
                let p = ev.position;
                let (shift, time) = (ev.modifiers.shift, ev.time);
                let l = local(cx, view.read(cx), p, height, text_x);
                edit(view, cx, |tf, size| {
                    tf.tb.refresh(&tf.env, size);
                    tf.tb.press(l, p, time, shift);
                    Outcome::Moved
                });
            })
            .on_drag(move |ev, cx| {
                // A cancelled selection drag keeps what it selected so far.
                if matches!(ev.phase, DragPhase::End | DragPhase::Cancel) {
                    return;
                }
                let l = local(cx, view.read(cx), ev.position, height, text_x);
                edit(view, cx, |tf, size| {
                    tf.tb.refresh(&tf.env, size);
                    tf.tb.drag(l);
                    Outcome::Moved
                });
            })
            .on_text_input(move |s, cx| edit(view, cx, |tf, _| tf.tb.insert_text(s)))
            .on_ime(move |ev, cx| edit(view, cx, |tf, _| tf.tb.ime(ev)))
            .on_set_value(move |req, cx| {
                if let ValueRequest::Text(t) = req {
                    edit(view, cx, |tf, _| {
                        tf.tb.editor.select_all();
                        tf.tb.editor.insert(&crate::text_box::single_line(t));
                        Outcome::Edited
                    });
                }
            })
            .on_action(actions::SUBMIT, move |cx| {
                let cb = view.read(cx).on_submit.clone();
                let text = view.read(cx).text().to_owned();
                if let Some(cb) = cb {
                    cb(&text, cx);
                }
            });
        // Escape drops a composition; otherwise it is for what surrounds
        // the field, such as the dialog it is in.
        if self.tb.editor.is_composing() {
            el = el.on_action(core::CANCEL, move |cx| {
                edit(view, cx, |tf, _| {
                    tf.tb.editor.cancel_preedit();
                    Outcome::Moved
                });
            });
        }
        for &a in TEXT_ACTIONS {
            el = el.on_action(a, move |cx| {
                let env = view.read(cx).env.clone();
                edit(view, cx, |tf, size| tf.tb.action(&env, size, a));
            });
        }
        el
    }
}
