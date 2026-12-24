// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`Button`] (see `icon_button.rs` for the icon button).

use std::rc::Rc;

use livspeil_ui_core::{ClickEvent, Element, EventCx, SharedString, div, text};
use livspeil_ui_theme::{Color, MotionClass, Theme};

use crate::semantics::{Role, SemanticAction, Semantics};
use crate::style::{self, ClickFn, metrics};

/// Visual emphasis of a button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum ButtonVariant {
    /// Filled with the accent: the main action.
    Primary,
    /// Raised surface with a hairline (default).
    #[default]
    Secondary,
    /// No surface until hovered.
    Ghost,
    /// Filled with the danger color.
    Destructive,
}

/// The fill at rest, hovered and pressed, and the color on it.
pub(crate) type Fills = (Color, Color, Color, Color);

/// Fill colors of a variant: (rest, hover, pressed, text).
pub(crate) fn palette(theme: &Theme, variant: ButtonVariant) -> Fills {
    let c = theme.colors();
    match variant {
        ButtonVariant::Primary => {
            let a = theme.accent();
            (
                a,
                style::shade(a, 0.05),
                style::shade(a, -0.05),
                style::on_color(a),
            )
        }
        ButtonVariant::Destructive => {
            let d = c.danger;
            (
                d,
                style::shade(d, 0.05),
                style::shade(d, -0.05),
                style::on_color(d),
            )
        }
        ButtonVariant::Secondary => (c.surface[2], c.surface[3], c.surface[3], c.text_primary),
        ButtonVariant::Ghost => (
            c.surface[2].with_alpha(0.0),
            c.surface[2],
            c.surface[3],
            c.text_primary,
        ),
    }
}

/// `button` holding `content`, with the pressed look of every button: the
/// fill `pressed`, and all of it a little smaller, or only the content, as
/// the theme's `[components.button]` says. A button drawn by hand uses this
/// too, so that none feels different.
#[must_use]
pub fn press_look(theme: &Theme, button: Element, pressed: Color, content: Element) -> Element {
    let look = theme.tokens.components.button;
    let (button_scale, content_scale) = if look.press_content {
        (1.0, look.press_scale)
    } else {
        (look.press_scale, 1.0)
    };
    button
        .transition(MotionClass::Micro)
        .active(|r| r.bg(pressed).scale(button_scale))
        .child(
            content
                .transition(MotionClass::Micro)
                .active(|r| r.scale(content_scale))
                .press_with_parent(),
        )
}

/// Shared chrome of buttons: fill, hover/press/focus refinements animated
/// with the micro spring, focusability and the click handler.
pub(crate) fn chrome(
    theme: &Theme,
    variant: ButtonVariant,
    (rest, hover, pressed, _): Fills,
    disabled: bool,
    on_click: Option<ClickFn>,
    content: Element,
) -> Element {
    let m = metrics(theme);
    let mut el = div()
        .h(m.height)
        .items_center()
        .justify_center()
        .rounded(m.radius)
        .bg(rest)
        .transition(MotionClass::Micro);
    if variant == ButtonVariant::Secondary {
        el = el.border(1.0, style::hairline(theme));
    } else {
        el = el.border(1.0, theme.colors().focus_ring.with_alpha(0.0));
    }
    if disabled {
        return style::disabled(el.child(content), true);
    }
    el = press_look(theme, el, pressed, content)
        .hover(|r| r.bg(hover))
        .focus_visual(|r| r.border_color(theme.colors().focus_ring))
        .focusable();
    if let Some(f) = on_click {
        el = el.on_click(move |e, cx| f(e, cx));
    }
    el
}

/// A push button with a text label.
///
/// Hover, press ([`press_look`]) and keyboard focus animate with the micro
/// spring; Space/Enter activate it when focused (`ui.activate`). Disabled
/// buttons are faded, not focusable and ignore input.
#[derive(Clone)]
pub struct Button {
    label: SharedString,
    variant: ButtonVariant,
    disabled: bool,
    on_click: Option<ClickFn>,
}

impl std::fmt::Debug for Button {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Button")
            .field("label", &self.label)
            .field("variant", &self.variant)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

impl Button {
    /// A secondary button.
    #[must_use]
    pub fn new(label: impl Into<SharedString>) -> Self {
        Button {
            label: label.into(),
            variant: ButtonVariant::Secondary,
            disabled: false,
            on_click: None,
        }
    }

    /// Set the variant.
    #[must_use]
    pub fn variant(mut self, v: ButtonVariant) -> Self {
        self.variant = v;
        self
    }

    /// Primary variant.
    #[must_use]
    pub fn primary(self) -> Self {
        self.variant(ButtonVariant::Primary)
    }

    /// Ghost variant.
    #[must_use]
    pub fn ghost(self) -> Self {
        self.variant(ButtonVariant::Ghost)
    }

    /// Destructive variant.
    #[must_use]
    pub fn destructive(self) -> Self {
        self.variant(ButtonVariant::Destructive)
    }

    /// Disable.
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Click (pointer or keyboard) handler.
    #[must_use]
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut EventCx<'_>) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    /// Semantics: `Button` with the label.
    #[must_use]
    pub fn semantics(&self) -> Semantics {
        Semantics::new(Role::Button)
            .label(&*self.label)
            .interactive(
                self.disabled,
                &[SemanticAction::Click, SemanticAction::Focus],
            )
    }

    /// Build the element (name `button:<label>`, label child `label`).
    #[must_use]
    pub fn render(self, theme: &Theme) -> Element {
        let m = metrics(theme);
        let fills = palette(theme, self.variant);
        let sem = self.semantics();
        let label = text(self.label.clone())
            .name("label")
            .font_size(m.font)
            .text_color(fills.3)
            .hit_test(false);
        let el = chrome(
            theme,
            self.variant,
            fills,
            self.disabled,
            self.on_click,
            label,
        )
        .name(format!("button:{}", self.label))
        .px(m.pad_x);
        sem.apply(el)
    }
}
