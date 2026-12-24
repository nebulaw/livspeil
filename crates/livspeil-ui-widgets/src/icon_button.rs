// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`IconButton`]: a square button showing a Boxicons icon.

use std::rc::Rc;

use livspeil_ui_core::{ClickEvent, Element, EventCx, SharedString, icon, text};
use livspeil_ui_theme::{MotionClass, Scheme, Theme};

use crate::button::{ButtonVariant, chrome, palette};
use crate::env::Env;
use crate::semantics::{Role, SemanticAction, Semantics, Toggled};
use crate::style::{self, ClickFn, metrics};
use crate::tooltip::Tooltip;

/// Icon sizes of the design system (UI spec §7), in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconSize {
    /// 14 px.
    S14,
    /// 16 px.
    S16,
    /// 20 px.
    S20,
    /// 24 px.
    S24,
}

impl IconSize {
    /// Every size, ascending.
    pub const ALL: [IconSize; 4] = [IconSize::S14, IconSize::S16, IconSize::S20, IconSize::S24];

    /// The icon's edge length.
    #[must_use]
    pub fn px(self) -> f32 {
        match self {
            IconSize::S14 => 14.0,
            IconSize::S16 => 16.0,
            IconSize::S20 => 20.0,
            IconSize::S24 => 24.0,
        }
    }

    /// The button's edge length: the icon plus 5 px on every side.
    #[must_use]
    pub fn button(self) -> f32 {
        self.px() + 10.0
    }
}

/// How an icon button looks and behaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum IconButtonStyle {
    /// No surface until hovered (default).
    #[default]
    Plain,
    /// Filled with the accent (or the [`ButtonVariant`] color).
    Filled,
    /// Plain, but holds an on/off state: while on it sits on a raised pill
    /// like the selected segment of a [`crate::SegmentedControl`], and is
    /// exposed to assistive technology as a toggle button.
    Toggle,
}

/// How a close button's cross looks.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Cross {
    /// Its size.
    pub(crate) size: f32,
    /// How small the button gets while pressed.
    pub(crate) press_scale: f32,
}

impl Cross {
    /// The button's edge length: 4 px more on every side.
    fn button(self) -> f32 {
        self.size + 8.0
    }
}

/// A square button showing an icon.
///
/// The icon is a Boxicons name from the embedded set (`filled/bx-copy`; the list
/// is `livspeil_ui_icons::IconId::all`), drawn in the button's foreground
/// color. A name the set does not have draws an outlined box. Sizes are
/// 14, 16, 20 and 24 px ([`IconSize`]). The label is required: it is the
/// accessible name, and with [`IconButton::tooltip`] also the tooltip
/// text.
///
/// Styles ([`IconButtonStyle`]): plain (default), filled, and toggle
/// (`toggle(bool)`; the caller owns the state and flips it in
/// `on_click`). A toggle can show another icon while on
/// ([`IconButton::toggled_icon`]): the Boxicons convention is the outline
/// (`basic/`) off and the filled one on.
#[derive(Clone)]
pub struct IconButton {
    icon: SharedString,
    /// The icon while toggled on, if it differs.
    toggled_icon: Option<SharedString>,
    /// A cross drawn as text in place of the icon.
    cross: Option<Cross>,
    label: SharedString,
    variant: ButtonVariant,
    style: IconButtonStyle,
    size: Option<IconSize>,
    toggled: bool,
    disabled: bool,
    tooltip: Option<Env>,
    on_click: Option<ClickFn>,
}

impl std::fmt::Debug for IconButton {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IconButton")
            .field("icon", &self.icon)
            .field("label", &self.label)
            .field("style", &self.style)
            .field("size", &self.size)
            .field("toggled", &self.toggled)
            .finish_non_exhaustive()
    }
}

impl IconButton {
    /// A plain icon button with icon `name` (Boxicons name) and accessible
    /// `label`.
    #[must_use]
    pub fn new(name: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        IconButton {
            icon: name.into(),
            toggled_icon: None,
            cross: None,
            label: label.into(),
            variant: ButtonVariant::Ghost,
            style: IconButtonStyle::Plain,
            size: None,
            toggled: false,
            disabled: false,
            tooltip: None,
            on_click: None,
        }
    }

    /// A close button. The icon set has no cross, so it is the "×"
    /// character, as on tabs. The pointer over it changes nothing; it
    /// shrinks while pressed.
    #[must_use]
    pub(crate) fn close(label: impl Into<SharedString>, cross: Cross) -> Self {
        IconButton {
            cross: Some(cross),
            ..IconButton::new("close", label)
        }
    }

    /// Set the color variant (ghost by default; primary and destructive
    /// are filled).
    #[must_use]
    pub fn variant(mut self, v: ButtonVariant) -> Self {
        self.variant = v;
        self
    }

    /// Set the style.
    #[must_use]
    pub fn style(mut self, s: IconButtonStyle) -> Self {
        self.style = s;
        self
    }

    /// Filled with the accent.
    #[must_use]
    pub fn filled(mut self) -> Self {
        self.style = IconButtonStyle::Filled;
        self
    }

    /// A toggle button in state `on`.
    #[must_use]
    pub fn toggle(mut self, on: bool) -> Self {
        self.style = IconButtonStyle::Toggle;
        self.toggled = on;
        self
    }

    /// The icon shown while the toggle is on (by default the same icon).
    #[must_use]
    pub fn toggled_icon(mut self, name: impl Into<SharedString>) -> Self {
        self.toggled_icon = Some(name.into());
        self
    }

    /// Icon size (the button grows with it). Without it the icon size and
    /// the button size follow the theme density.
    #[must_use]
    pub fn size(mut self, size: IconSize) -> Self {
        self.size = Some(size);
        self
    }

    /// Show the label as a [`Tooltip`] (needs [`Env::root`]).
    #[must_use]
    pub fn tooltip(mut self, env: &Env) -> Self {
        self.tooltip = Some(env.clone());
        self
    }

    /// Disable.
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Click handler.
    #[must_use]
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut EventCx<'_>) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    /// Semantics: `Button` named by the label; a toggle also reports its
    /// state.
    #[must_use]
    pub fn semantics(&self) -> Semantics {
        let s = Semantics::new(Role::Button)
            .label(&*self.label)
            .interactive(
                self.disabled,
                &[SemanticAction::Click, SemanticAction::Focus],
            );
        if self.style == IconButtonStyle::Toggle {
            s.toggled(if self.toggled {
                Toggled::True
            } else {
                Toggled::False
            })
        } else {
            s
        }
    }

    /// Build the element (name `icon-button:<label>`, icon `icon:<name>`).
    #[must_use]
    pub fn render(self, theme: &Theme) -> Element {
        let m = metrics(theme);
        let c = theme.colors();
        let sem = self.semantics();
        let variant = match self.style {
            IconButtonStyle::Filled if self.variant == ButtonVariant::Ghost => {
                ButtonVariant::Primary
            }
            _ => self.variant,
        };
        let (rest, .., mut fg) = palette(theme, variant);
        let (side, glyph) = match (self.cross, self.size) {
            (Some(cross), _) => (cross.button(), cross.size),
            (None, Some(s)) => (s.button(), s.px()),
            (None, None) => (m.height, m.icon),
        };
        let mut el = chrome(theme, variant, self.disabled, self.on_click);
        if let Some(cross) = self.cross
            && !self.disabled
        {
            el = el
                .hover(|r| r.bg(rest))
                .active(|r| r.bg(rest).scale(cross.press_scale));
        }
        if self.style == IconButtonStyle::Toggle && !self.disabled {
            // The segmented control's pill: lighter in dark, bright on a
            // darker surface in light.
            let (pill, hover) = match theme.scheme {
                Scheme::Dark => (c.surface[3], style::shade(c.surface[3], 0.03)),
                Scheme::Light => (c.surface[0], c.surface[0]),
            };
            if self.toggled {
                el = el
                    .bg(pill)
                    .border(1.0, style::hairline(theme))
                    .hover(|r| r.bg(hover));
                fg = theme.accent();
            }
        }
        let shown = match self.toggled_icon {
            Some(on) if self.style == IconButtonStyle::Toggle && self.toggled => on,
            _ => self.icon,
        };
        let content = match self.cross {
            Some(_) => text("\u{d7}").font_size(glyph),
            None => icon(shown.clone()).size(glyph, glyph),
        };
        el = el
            .name(format!("icon-button:{}", self.label))
            .size(side, side)
            .rounded(if self.size.is_some() || self.cross.is_some() {
                m.radius.min(side / 3.0)
            } else {
                m.radius
            })
            .transition(MotionClass::Micro)
            .child(
                content
                    .name(format!("icon:{shown}"))
                    .text_color(fg)
                    .hit_test(false),
            );
        let el = sem.apply(el);
        match self.tooltip {
            Some(env) => Tooltip::new(self.label).attach(&env, el),
            None => el,
        }
    }
}
