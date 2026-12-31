// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`Stepper`]: a value between a minus and a plus button.

use std::rc::Rc;

use livspeil_ui_core::{
    App, Element, EventCx, FontFeature, Model, Render, SharedString, ValueRequest, View,
    ViewContext, actions as core_actions, div, icon, text,
};
use livspeil_ui_layout::style::LengthPercentageAuto;
use livspeil_ui_theme::Theme;

use crate::button::press_look;
use crate::semantics::{Role, SemanticAction, Semantics};
use crate::style::{self, metrics};

type FormatFn = Rc<dyn Fn(f64) -> String>;

/// A count (apps in a row, rows shown) bound to a `Model<f64>`: the value
/// between a minus and a plus button, which step it by `step` within
/// `min..=max`. One tab stop (key context `Stepper`): Up/Right step up,
/// Down/Left down, with Shift or Page Up/Down ten steps, Home/End go to
/// the ends; a held key repeats. A button at its end is dimmed and does
/// nothing. Its sizes are `components.stepper`.
pub struct Stepper {
    /// The value.
    pub value: Model<f64>,
    /// Minimum.
    pub min: f64,
    /// Maximum.
    pub max: f64,
    /// Step (> 0).
    pub step: f64,
    /// Accessible name.
    pub label: Option<SharedString>,
    /// Disabled.
    pub disabled: bool,
    format: Option<FormatFn>,
}

impl std::fmt::Debug for Stepper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stepper")
            .field("min", &self.min)
            .field("max", &self.max)
            .field("step", &self.step)
            .finish_non_exhaustive()
    }
}

impl Stepper {
    /// A stepper over `min..=max` in steps of `step` (> 0; 1 otherwise).
    #[must_use]
    pub fn new(value: Model<f64>, min: f64, max: f64, step: f64) -> Self {
        Stepper {
            value,
            min,
            max: max.max(min),
            step: if step > 0.0 { step } else { 1.0 },
            label: None,
            disabled: false,
            format: None,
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

    /// Write the value with `f`; without it, with as many decimals as the
    /// step.
    #[must_use]
    pub fn format_with(mut self, f: impl Fn(f64) -> String + 'static) -> Self {
        self.format = Some(Rc::new(f));
        self
    }

    /// `v` on the step grid (from `min`), within the range.
    #[must_use]
    pub fn snap(&self, v: f64) -> f64 {
        (self.min + ((v - self.min) / self.step).round() * self.step).clamp(self.min, self.max)
    }

    /// The value as shown.
    #[must_use]
    pub fn format(&self, v: f64) -> String {
        if let Some(f) = &self.format {
            return f(v);
        }
        let decimals = style::step_decimals(self.step);
        format!("{v:.decimals$}")
    }

    /// Semantics: `SpinButton` with value and range, and its two buttons.
    #[must_use]
    pub fn semantics(&self, app: &App) -> Semantics {
        let v = *self.value.read(app);
        let button = |label: &str, on: bool| {
            Semantics::new(Role::Button)
                .label(label)
                .interactive(self.disabled || !on, &[SemanticAction::Click])
        };
        Semantics::new(Role::SpinButton)
            .label_opt(self.label.as_deref())
            .value(self.format(v))
            .numeric(v, self.min, self.max, self.step)
            .interactive(
                self.disabled,
                &[
                    SemanticAction::Increment,
                    SemanticAction::Decrement,
                    SemanticAction::SetValue,
                    SemanticAction::Focus,
                ],
            )
            .child(button("Decrease", v > self.min))
            .child(button("Increase", v < self.max))
    }
}

/// Set the stepper's value to what `f` makes of the one it has now.
fn set_value(stepper: &View<Stepper>, cx: &mut App, f: impl FnOnce(&Stepper, f64) -> f64) {
    let (model, new) = {
        let s = stepper.read(cx);
        let current = *s.value.read(cx);
        (s.value, s.snap(f(s, current)))
    };
    model.update(cx, |v, mcx| {
        if (*v - new).abs() > f64::EPSILON {
            *v = new;
            mcx.notify();
        }
    });
}

impl Stepper {
    /// The minus (`steps < 0`) or the plus button.
    fn button(&self, theme: &Theme, view: View<Stepper>, value: f64, steps: f64) -> Element {
        let look = theme.tokens.components.stepper;
        let c = theme.colors();
        let (key, name, glyph) = if steps < 0.0 {
            ("decrease", "stepper-decrease", "basic/bx-minus")
        } else {
            ("increase", "stepper-increase", "basic/bx-plus")
        };
        let on = !self.disabled && self.snap(value + steps * self.step) != value;
        let glyph = icon(glyph)
            .size(look.icon_size, look.icon_size)
            .text_color(c.text_secondary)
            .hit_test(false);
        let el = div()
            .key(key)
            .name(name)
            .size(look.button_width, look.height)
            .items_center()
            .justify_center()
            .rounded(metrics(theme).radius);
        if !on {
            return el.child(glyph).opacity(style::DISABLED_OPACITY);
        }
        let el = el
            .hover(|r| r.bg(c.surface[3]))
            .on_click(move |_, cx| set_value(&view, cx, |s, v| v + steps * s.step));
        press_look(theme, el, c.surface[3], glyph)
    }
}

impl Render for Stepper {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let look = theme.tokens.components.stepper;
        let c = theme.colors();
        let m = metrics(&theme);
        let view = cx.view();
        let value = *self.value.read(cx);
        let sem = self.semantics(cx);
        let mut minus = self.button(&theme, view, value, -1.0);
        let mut plus = self.button(&theme, view, value, 1.0);
        if let [less, more] = &sem.children[..] {
            minus = less.apply(minus);
            plus = more.apply(plus);
        }
        let shown = text(self.format(value))
            .key("value")
            .name("stepper-value")
            .font_size(m.font)
            .font_feature(FontFeature::TNUM)
            .text_color(c.text_primary)
            .hit_test(false);
        let middle = div()
            .key("middle")
            .flex_row()
            .justify_center()
            .style(|s| s.min_size.width = LengthPercentageAuto::length(look.value_width))
            .hit_test(false)
            .child(shown);
        let mut el = div()
            .name("stepper")
            .key_context("Stepper")
            .flex_row()
            .items_center()
            .h(look.height)
            .rounded(m.radius)
            .bg(c.surface[2])
            .border(1.0, style::hairline(&theme))
            .child(minus)
            .child(middle)
            .child(plus);
        el = sem.apply(el);
        if self.disabled {
            return style::disabled(el, true);
        }
        let by = |steps: f64| {
            move |cx: &mut EventCx<'_>| {
                set_value(&view, cx, |s, v| v + steps * s.step);
            }
        };
        el.focusable()
            .focus_visual(|r| r.border_color(c.focus_ring))
            .on_action(core_actions::INCREMENT, by(1.0))
            .on_action(core_actions::DECREMENT, by(-1.0))
            .on_action(core_actions::INCREMENT_LARGE, by(10.0))
            .on_action(core_actions::DECREMENT_LARGE, by(-10.0))
            .on_action(core_actions::MIN, move |cx| {
                set_value(&view, cx, |s, _| s.min)
            })
            .on_action(core_actions::MAX, move |cx| {
                set_value(&view, cx, |s, _| s.max)
            })
            .on_set_value(move |req, cx| {
                if let ValueRequest::Number(v) = req {
                    set_value(&view, cx, |_, _| *v);
                }
            })
    }
}
