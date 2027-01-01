// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The controls that are views of their own (a slider, a stepper, a pop-up
//! menu), one for each setting that has one, made once when the app starts.
//!
//! Each is bound to a model. A change the person makes to a model is
//! written to the setting's file ([`Values::set`]); when the values are read
//! again, every model follows what the file holds, so a refused value springs
//! back and a change made elsewhere is shown. A model that already holds the
//! file's value writes nothing, so following never writes.

use std::collections::HashMap;
use std::rc::Rc;

use livspeil_settings::{ChoiceStyle, Control as Way, Kind, Pick, Scale, Setting, Value, settings};
use livspeil_ui_core::{App, Element, Model, View};
use livspeil_ui_widgets::{Select, Slider, Stepper, step_decimals};

use super::format;
use super::values::{Values, same};
use crate::builtin::Home;

/// The step of a slider over any value (a factor), and its decimals.
const FREE_STEP: f64 = 0.01;

/// Width of a slider's track.
const SLIDER_WIDTH: f32 = 196.0;

/// Width of a pop-up menu.
pub(super) const MENU_WIDTH: f32 = 184.0;

/// One setting's control.
enum Control {
    Slider(View<Slider>, Model<f32>),
    Stepper(View<Stepper>, Model<f64>),
    Menu(View<Select>, Model<Option<usize>>),
}

/// The controls that are views, by setting.
pub(super) struct Controls {
    by_key: HashMap<&'static str, Control>,
}

impl Controls {
    /// A control for each setting that has one, showing `values` and
    /// following them from now on.
    pub(super) fn make(home: &mut Home<'_>, values: Model<Values>) -> Rc<Controls> {
        let mut by_key = HashMap::new();
        for setting in settings() {
            if let Some(control) = make(home, values, setting) {
                by_key.insert(setting.key, control);
            }
        }
        let controls = Rc::new(Controls { by_key });
        let following = Rc::clone(&controls);
        // The subscription goes with the values, which go with the app.
        let _ = home
            .app
            .observe(values.id(), move |app| following.follow(app, values));
        controls
    }

    /// The control of `setting`, if it is a view.
    pub(super) fn element(&self, setting: &Setting) -> Option<Element> {
        Some(match self.by_key.get(setting.key)? {
            Control::Slider(view, _) => Element::view(view),
            Control::Stepper(view, _) => Element::view(view),
            Control::Menu(view, _) => Element::view(view),
        })
    }

    /// Every model holds what the file holds now.
    fn follow(&self, app: &mut App, values: Model<Values>) {
        for (key, control) in &self.by_key {
            let Some(setting) = livspeil_settings::setting(key) else {
                continue;
            };
            let Some(now) = values.read(app).get(setting) else {
                continue;
            };
            match (control, now) {
                (Control::Slider(_, model), Value::Number(n)) => put(app, *model, n as f32),
                (Control::Stepper(_, model), Value::Number(n)) => put(app, *model, n),
                (Control::Menu(_, model), now) => put(app, *model, chosen(setting, &now)),
                _ => {}
            }
        }
    }
}

/// Set `model` to `value` if it holds something else.
fn put<T: PartialEq + 'static>(app: &mut App, model: Model<T>, value: T) {
    model.update(app, |held, cx| {
        if *held != value {
            *held = value;
            cx.notify();
        }
    });
}

/// The control of `setting`, if it is a view, bound to a model that writes
/// what the person chooses.
fn make(home: &mut Home<'_>, values: Model<Values>, setting: &'static Setting) -> Option<Control> {
    let now = values.read(home.app).get(setting);
    let off = !setting.applies_in(home.host);
    let control = match setting.kind {
        Kind::Number {
            default,
            min,
            max,
            step,
            scale,
            unit,
            control: Way::Slider { ends, ticks },
        } => {
            let number = number_of(now.as_ref(), default);
            let model = home.app.new_model(number as f32);
            let grid = step.unwrap_or(FREE_STEP);
            let mut slider = Slider::new(model, min as f32, max as f32, grid as f32)
                .width(SLIDER_WIDTH)
                .label(setting.label)
                .show_value()
                .ticks(ticks.iter().map(|t| *t as f32))
                .format_with(move |v| format::number(f64::from(v), unit, step))
                .disabled(off);
            if scale == Scale::Log {
                slider = slider.logarithmic();
            }
            if let Some((lead, trail)) = ends {
                slider = slider.ends(lead, trail);
            }
            let view = home.app.new_view(slider);
            write_on_change(home, values, setting, model.id(), move |app| {
                Value::Number(on_grid(f64::from(*model.read(app)), min, grid))
            });
            Control::Slider(view, model)
        }
        Kind::Number {
            default,
            min,
            max,
            step,
            unit,
            control: Way::Stepper,
            ..
        } => {
            let model = home.app.new_model(number_of(now.as_ref(), default));
            let stepper = Stepper::new(model, min, max, step.unwrap_or(1.0))
                .label(setting.label)
                .format_with(move |v| format::number(v, unit, step))
                .disabled(off);
            let view = home.app.new_view(stepper);
            write_on_change(home, values, setting, model.id(), move |app| {
                Value::Number(*model.read(app))
            });
            Control::Stepper(view, model)
        }
        Kind::Choice {
            options,
            style: ChoiceStyle::Menu,
            ..
        } => {
            let model = home
                .app
                .new_model(now.as_ref().and_then(|v| chosen(setting, v)));
            let labels = options.iter().map(|p: &Pick| p.label);
            let select = Select::new(home.env, model, labels)
                .label(setting.label)
                .width(MENU_WIDTH)
                .disabled(off);
            let view = home.app.new_view(select);
            write_on_change(home, values, setting, model.id(), move |app| {
                let index = (*model.read(app))?;
                Some(options.get(index)?.value.value())
            });
            Control::Menu(view, model)
        }
        _ => return None,
    };
    let (view, model) = match &control {
        Control::Slider(v, m) => (v.id(), m.id()),
        Control::Stepper(v, m) => (v.id(), m.id()),
        Control::Menu(v, m) => (v.id(), m.id()),
    };
    home.own(view);
    home.own(model);
    Some(control)
}

/// When the model `model` changes, write the value `read` makes of it, if
/// the file does not hold it already.
fn write_on_change<V: Into<Option<Value>>>(
    home: &mut Home<'_>,
    values: Model<Values>,
    setting: &'static Setting,
    model: livspeil_ui_core::EntityId,
    read: impl Fn(&App) -> V + 'static,
) {
    let _ = home.app.observe(model, move |app| {
        let Some(value) = read(app).into() else {
            return;
        };
        if values
            .read(app)
            .get(setting)
            .is_some_and(|v| same(&v, &value))
        {
            return;
        }
        values.update(app, |values, cx| {
            values.set(setting, &value);
            cx.notify();
        });
    });
}

/// The number `now` holds, or `default`.
fn number_of(now: Option<&Value>, default: f64) -> f64 {
    match now {
        Some(Value::Number(n)) => *n,
        _ => default,
    }
}

/// `value` on the grid of `step` from `min`, without the float's noise.
fn on_grid(value: f64, min: f64, step: f64) -> f64 {
    let snapped = min + ((value - min) / step).round() * step;
    let scale = 10f64.powi(i32::try_from(step_decimals(step)).unwrap_or(6));
    (snapped * scale).round() / scale
}

/// The option of `setting` that `value` is.
fn chosen(setting: &Setting, value: &Value) -> Option<usize> {
    let Kind::Choice { options, .. } = setting.kind else {
        return None;
    };
    options.iter().position(|p| same(&p.value.value(), value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_value_is_written_on_its_grid() {
        assert!((on_grid(0.30000001, 0.0, 0.1) - 0.3).abs() < 1e-12);
        assert!((on_grid(1.234_567, 0.1, FREE_STEP) - 1.23).abs() < 1e-12);
        assert!((on_grid(7.4, 2.0, 1.0) - 7.0).abs() < 1e-12);
    }
}
