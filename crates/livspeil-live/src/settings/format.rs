// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Values as a person reads them: a number with its unit, a choice by its
//! label, a switch as on or off.

use livspeil_settings::{Kind, Setting, Unit, Value};
use livspeil_ui_widgets::step_decimals;

/// Decimals of a number with no step (a factor on a logarithmic slider).
const ANY_STEP: f64 = 0.01;

/// `value` of a number counting `unit`, offered in steps of `step`.
pub(super) fn number(value: f64, unit: Unit, step: Option<f64>) -> String {
    let decimals = step_decimals(step.unwrap_or(ANY_STEP));
    let plain = |v: f64| trim(format!("{v:.decimals$}"));
    match unit {
        Unit::Plain => plain(value),
        Unit::Signed if value > 0.0 => format!("+{}", plain(value)),
        Unit::Signed => plain(value),
        Unit::Px => format!("{} px", plain(value)),
        Unit::Times => format!("{}\u{d7}", plain(value)),
        Unit::Seconds => format!("{} s", plain(value)),
        Unit::Fraction => format!("{}%", trim(format!("{:.1}", value * 100.0))),
        Unit::Percent => format!("{}%", plain(value)),
    }
}

/// `text` without the zeros after its decimal point.
fn trim(text: String) -> String {
    if !text.contains('.') {
        return text;
    }
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// `value` of `setting` as its control says it.
pub(super) fn value(setting: &Setting, value: &Value) -> String {
    match (setting.kind, value) {
        (Kind::Switch { .. }, Value::Bool(on)) => if *on { "On" } else { "Off" }.to_owned(),
        (Kind::Choice { options, .. }, value) => options
            .iter()
            .find(|p| super::values::same(&p.value.value(), value))
            .map_or_else(|| value.to_string(), |p| p.label.to_owned()),
        (Kind::Number { unit, step, .. }, Value::Number(n)) => number(*n, unit, step),
        (Kind::Accent, Value::Name(None)) => "Neutral".to_owned(),
        (Kind::Family { .. }, Value::Name(None)) => super::fonts::LIVSPEIL_DEFAULT.to_owned(),
        (Kind::Family { .. }, Value::Name(Some(family))) => family.clone(),
        (_, value) => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_say_their_unit_with_the_decimals_of_their_step() {
        assert_eq!(number(6.0, Unit::Px, Some(1.0)), "6 px");
        assert_eq!(number(1.5, Unit::Times, None), "1.5\u{d7}");
        assert_eq!(number(0.7, Unit::Seconds, Some(0.1)), "0.7 s");
        assert_eq!(number(0.25, Unit::Signed, Some(0.05)), "+0.25");
        assert_eq!(number(0.95, Unit::Fraction, Some(0.01)), "95%");
        assert_eq!(number(60.0, Unit::Percent, Some(5.0)), "60%");
        assert_eq!(number(3.0, Unit::Plain, Some(1.0)), "3");
    }
}
