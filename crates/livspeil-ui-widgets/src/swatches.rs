// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`Swatches`]: a radio group of colour circles.

use std::rc::Rc;

use livspeil_ui_core::{
    Element, EventCx, GradientStops, SharedString, actions as core_actions, div,
};
use livspeil_ui_layout::{Rect, Vec2};
use livspeil_ui_theme::{Color, Theme};

use crate::keymap::actions;
use crate::semantics::{Role, SemanticAction, Semantics};
use crate::style;

type SelectFn = Rc<dyn Fn(usize, &mut EventCx<'_>)>;
type PressFn = Rc<dyn Fn(&mut EventCx<'_>)>;

/// The hues of the custom swatch, around the wheel and back.
const CUSTOM_HUES: [f32; 4] = [25.0, 145.0, 265.0, 25.0];

/// One colour to choose.
#[derive(Clone, Debug, PartialEq)]
pub struct Swatch {
    /// The colour.
    pub color: Color,
    /// Its name, for assistive technology (`Neutral`, `Your colour`).
    pub label: SharedString,
}

impl Swatch {
    /// `color`, named `label`.
    #[must_use]
    pub fn new(color: Color, label: impl Into<SharedString>) -> Self {
        Swatch {
            color,
            label: label.into(),
        }
    }
}

/// Colour circles, one of which is chosen: a ring stands around it. One
/// tab stop (key context `RadioGroup`): the arrows choose the next or the
/// previous (wrapping), Home/End the ends. An optional last swatch,
/// [`Swatches::custom`], is a button of its own with a wheel of hues: it
/// only reports the press, and the app opens what it chooses with. Its
/// sizes are `components.swatches`. The caller owns the choice and hears
/// it through [`Swatches::on_select`].
#[derive(Clone)]
pub struct Swatches {
    swatches: Vec<Swatch>,
    selected: Option<usize>,
    label: Option<SharedString>,
    disabled: bool,
    custom: Option<(SharedString, Option<PressFn>)>,
    on_select: Option<SelectFn>,
}

impl std::fmt::Debug for Swatches {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Swatches")
            .field("swatches", &self.swatches)
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

impl Swatches {
    /// `swatches`, `selected` chosen (or none).
    #[must_use]
    pub fn new(swatches: impl IntoIterator<Item = Swatch>, selected: Option<usize>) -> Self {
        Swatches {
            swatches: swatches.into_iter().collect(),
            selected,
            label: None,
            disabled: false,
            custom: None,
            on_select: None,
        }
    }

    /// Accessible name of the group.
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

    /// End with a swatch named `label` (`Choose a colour…`) that calls
    /// `on_press` when pressed.
    #[must_use]
    pub fn custom(
        mut self,
        label: impl Into<SharedString>,
        on_press: impl Fn(&mut EventCx<'_>) + 'static,
    ) -> Self {
        self.custom = Some((label.into(), Some(Rc::new(on_press))));
        self
    }

    /// Called with the index of the swatch chosen.
    #[must_use]
    pub fn on_select(mut self, f: impl Fn(usize, &mut EventCx<'_>) + 'static) -> Self {
        self.on_select = Some(Rc::new(f));
        self
    }

    /// Semantics: `RadioGroup` with a `RadioButton` per swatch; the custom
    /// swatch is a `Button` of its own.
    #[must_use]
    pub fn semantics(&self) -> Semantics {
        let mut s = Semantics::new(Role::RadioGroup)
            .label_opt(self.label.as_deref())
            .interactive(self.disabled, &[SemanticAction::Focus]);
        for (i, w) in self.swatches.iter().enumerate() {
            s = s.child(
                Semantics::new(Role::RadioButton)
                    .label(&*w.label)
                    .selected(self.selected == Some(i))
                    .interactive(self.disabled, &[SemanticAction::Click]),
            );
        }
        s
    }

    /// Build the element: a row (name `swatches`) of the group (name
    /// `swatch-group`, its swatches `swatch:<label>`) and the custom swatch
    /// (name `swatch-custom`).
    #[must_use]
    pub fn render(self, theme: &Theme) -> Element {
        let look = theme.tokens.components.swatches;
        let sem = self.semantics();
        // The group leaves room for the ring around its swatches, which is
        // also where its focus ring is drawn.
        let out = look.ring_gap + look.ring;
        let mut group = div()
            .name("swatch-group")
            .key("group")
            .key_context("RadioGroup")
            .flex_row()
            .items_center()
            .gap(look.gap)
            .p(out)
            .rounded(look.size / 2.0 + out)
            .border(1.0, theme.colors().focus_ring.with_alpha(0.0));
        for (i, w) in self.swatches.iter().enumerate() {
            let mut swatch = circle(theme, &w.label, self.selected == Some(i)).bg(w.color);
            if let (false, Some(f)) = (self.disabled, self.on_select.clone()) {
                swatch = swatch.on_click(move |_, cx| f(i, cx));
            }
            if let Some(part) = sem.children.get(i) {
                swatch = part.apply(swatch);
            }
            group = group.child(swatch);
        }
        group = sem.apply(group);
        if !self.disabled {
            group = self
                .keys(group)
                .focusable()
                .focus_visual(|r| r.border_color(theme.colors().focus_ring));
        }
        let mut row = div()
            .name("swatches")
            .flex_row()
            .items_center()
            .gap((look.gap - out).max(0.0))
            .child(group);
        if let Some((label, on_press)) = self.custom {
            row = row.child(custom_swatch(theme, &label, on_press, self.disabled));
        }
        style::disabled(row, self.disabled)
    }

    /// The arrows, Home and End choose another swatch.
    fn keys(&self, group: Element) -> Element {
        let Some(f) = self.on_select.clone() else {
            return group;
        };
        let enabled = Rc::new(vec![true; self.swatches.len()]);
        let current = self.selected;
        let nav = |dir: isize, edge: bool| {
            let (f, enabled) = (f.clone(), enabled.clone());
            move |cx: &mut EventCx<'_>| {
                let next = if edge {
                    style::edge_enabled(&enabled, dir)
                } else {
                    style::step_enabled(&enabled, current, dir, true)
                };
                if let Some(n) = next.filter(|n| Some(*n) != current) {
                    f(n, cx);
                }
            }
        };
        let first = nav(1, true);
        group
            .on_action(actions::NEXT, nav(1, false))
            .on_action(actions::PREV, nav(-1, false))
            .on_action(actions::FIRST, nav(1, true))
            .on_action(actions::LAST, nav(-1, true))
            .on_action(core_actions::ACTIVATE, move |cx| {
                if current.is_none() {
                    first(cx);
                }
            })
    }
}

/// A swatch's circle, with its edge, and its ring when `chosen`.
fn circle(theme: &Theme, label: &str, chosen: bool) -> Element {
    let look = theme.tokens.components.swatches;
    let c = theme.colors();
    let side = look.size;
    let mut el = div()
        .key(format!("swatch-{label}"))
        .name(format!("swatch:{label}"))
        .size(side, side)
        .rounded(side / 2.0)
        .border(1.0, c.edge_focused);
    if chosen {
        let out = look.ring_gap + look.ring;
        el = el.child(
            div()
                .key("ring")
                .absolute(Rect::new(-out, -out, side + 2.0 * out, side + 2.0 * out))
                .rounded(side / 2.0 + out)
                .border(look.ring, c.text_primary)
                .hit_test(false),
        );
    }
    el
}

/// The last swatch, a wheel of hues: a button that reports its press.
fn custom_swatch(
    theme: &Theme,
    label: &SharedString,
    on_press: Option<PressFn>,
    disabled: bool,
) -> Element {
    let hues = CUSTOM_HUES.map(|h| Color::oklch(0.7, 0.15, h, 1.0));
    let stops = GradientStops::new(&[
        (0.0, hues[0]),
        (1.0 / 3.0, hues[1]),
        (2.0 / 3.0, hues[2]),
        (1.0, hues[3]),
    ])
    .unwrap_or_else(|| GradientStops::two(hues[0], hues[2]));
    let mut el = circle(theme, label, false)
        .key("custom")
        .name("swatch-custom")
        .gradient(Vec2::new(0.0, 0.0), Vec2::new(1.0, 1.0), stops);
    el = Semantics::new(Role::Button)
        .label(&**label)
        .interactive(disabled, &[SemanticAction::Click, SemanticAction::Focus])
        .apply(el);
    match (disabled, on_press) {
        (false, Some(f)) => el
            .focusable()
            .focus_visual(|r| r.border_color(theme.colors().focus_ring))
            .on_click(move |_, cx| f(cx)),
        _ => el,
    }
}
