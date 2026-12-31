// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`IconButton`]: a square button showing a Boxicons icon.

use std::rc::Rc;

use livspeil_ui_core::{ClickEvent, Element, EventCx, SharedString, icon};
use livspeil_ui_theme::{Scheme, Theme};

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
        button_side(self.px())
    }
}

/// The edge length of a button whose icon is `icon` px: 5 px more on every
/// side.
pub(crate) fn button_side(icon: f32) -> f32 {
    icon + 10.0
}

/// How an icon button looks and behaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum IconButtonStyle {
    /// No surface until hovered (default).
    #[default]
    Plain,
    /// No surface at all, not even while hovered: the press is all it shows.
    Quiet,
    /// Filled with the accent (or the [`ButtonVariant`] color).
    Filled,
    /// Plain, but holds an on/off state: while on it sits on a raised pill
    /// like the selected segment of a [`crate::SegmentedControl`], and is
    /// exposed to assistive technology as a toggle button.
    Toggle,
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
    label: SharedString,
    variant: ButtonVariant,
    style: IconButtonStyle,
    /// The icon's edge length, unless the density's.
    size: Option<f32>,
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
        self.size = Some(size.px());
        self
    }

    /// An icon size of the theme's own, in place of [`IconButton::size`].
    #[must_use]
    pub(crate) fn icon_px(mut self, px: f32) -> Self {
        self.size = Some(px);
        self
    }

    /// No surface, not even under the pointer ([`IconButtonStyle::Quiet`]).
    #[must_use]
    pub fn quiet(mut self) -> Self {
        self.style = IconButtonStyle::Quiet;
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
        let mut fills = palette(theme, variant);
        if self.style == IconButtonStyle::Quiet {
            fills = (fills.0, fills.0, fills.0, fills.3);
        }
        let mut fg = fills.3;
        let sized = self.size.is_some();
        let (side, glyph) = match self.size {
            Some(px) => (button_side(px), px),
            None => (m.height, m.icon),
        };
        let toggled = self.style == IconButtonStyle::Toggle && self.toggled;
        if toggled && !self.disabled {
            fg = theme.accent();
        }
        let shown = match self.toggled_icon {
            Some(on) if toggled => on,
            _ => self.icon,
        };
        let content = icon(shown.clone())
            .size(glyph, glyph)
            .name(format!("icon:{shown}"))
            .text_color(fg)
            .hit_test(false);
        let mut el = chrome(theme, variant, fills, self.disabled, self.on_click, content);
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
            }
        }
        el = el
            .name(format!("icon-button:{}", self.label))
            .size(side, side)
            .rounded(if sized {
                m.radius.min(side / 3.0)
            } else {
                m.radius
            });
        let el = sem.apply(el);
        match self.tooltip {
            Some(env) => Tooltip::new(self.label).attach(&env, el),
            None => el,
        }
    }
}
