// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The accent's control: neutral, the person's colour, and a swatch that
//! opens a small popover to type another, which the theme's own colour
//! parser checks before it is written.

use std::cell::Cell;
use std::rc::Rc;

use livspeil_settings::{Setting, Value};
use livspeil_ui_core::{App, Element, Model, View, div};
use livspeil_ui_theme::{Color, Scheme, Theme};
use livspeil_ui_widgets::{Env, Popover, Swatch, Swatches, TextField};

use super::look::note;
use super::rows::RowCx;
use super::values::Values;

/// The accent's key.
const ACCENT: &str = "theme.accent";

/// The popover's size.
const POPOVER: (f32, f32) = (232.0, 108.0);

/// The popover to type a colour in, made once.
#[derive(Clone, Copy)]
pub(super) struct Colour {
    popover: View<Popover>,
    field: View<TextField>,
    /// What the theme's parser said of the colour typed last.
    refused: Model<Option<String>>,
}

impl Colour {
    /// The popover for the accent, writing to `values`.
    pub(super) fn make(app: &mut App, env: &Env, values: Model<Values>) -> Colour {
        let refused = app.new_model(None::<String>);
        let made: Rc<Cell<Option<View<Popover>>>> = Rc::default();
        let popover_of = Rc::clone(&made);
        let field = TextField::new(env, "")
            .placeholder("#a776e8 or oklch(0.7 0.15 300)")
            .label("A colour")
            .fill()
            .name("accent-field")
            .on_submit(move |text, app| {
                let accent = livspeil_settings::setting(ACCENT);
                if let Some((popover, setting)) = popover_of.get().zip(accent) {
                    submit(app, popover, refused, (values, setting), text);
                }
            });
        let field = app.new_view(field);
        let popover = Popover::new(env, move |app| {
            let theme = app.theme();
            let c = theme.colors();
            let mut panel = div()
                .flex_col()
                .gap(8.0)
                .p(12.0)
                .child(note(
                    "A colour, as theme.toml writes one.",
                    c.text_secondary,
                    theme,
                ))
                .child(Element::view(&field));
            if let Some(words) = refused.read(app) {
                panel = panel.child(note(words.clone(), c.danger, theme).key("refused"));
            }
            panel
        })
        .size(POPOVER.0, POPOVER.1)
        .label("Choose a colour")
        .trigger(|_| div());
        let popover = app.new_view(popover);
        made.set(Some(popover));
        Colour {
            popover,
            field,
            refused,
        }
    }

    /// Its views, to own with the app.
    pub(super) fn entities(self) -> [livspeil_ui_core::EntityId; 3] {
        [self.popover.id(), self.field.id(), self.refused.id()]
    }

    /// Where the popover is in the window (it draws nothing until open).
    pub(super) fn element(self) -> Element {
        Element::view(&self.popover)
    }

    /// Open the popover under the custom swatch, its field focused.
    fn open(self, app: &mut App, env: &Env) {
        let Some(anchor) = app.find("swatch-custom").and_then(|s| app.visual_bounds(s)) else {
            return;
        };
        let restore = app.focused();
        self.refused.update(app, |r, cx| {
            *r = None;
            cx.notify();
        });
        Popover::open_at(self.popover, app, anchor, restore);
        let (field, env) = (self.field, env.clone());
        app.after_layout(move |app| {
            let name = TextField::element_name(&field, app);
            if let Some(element) = app.find(&name) {
                env.focus(app, element);
            }
        });
    }
}

/// Write `text` to the setting of `to` if the theme reads it as a colour;
/// what was refused stays in `refused`, and the popover stays open.
fn submit(
    app: &mut App,
    popover: View<Popover>,
    refused: Model<Option<String>>,
    (values, setting): (Model<Values>, &'static Setting),
    text: &str,
) {
    let text = text.trim();
    let refusal = match Color::parse(text) {
        Err(error) => Some(error.to_string()),
        Ok(_) => {
            let value = Value::Color(Some(text.to_owned()));
            values.update(app, |values, cx| {
                values.set(setting, &value);
                cx.notify();
            });
            values.read(app).note(setting).map(str::to_owned)
        }
    };
    let done = refusal.is_none();
    refused.update(app, |r, cx| {
        *r = refusal;
        cx.notify();
    });
    if done {
        Popover::close(popover, app);
    }
}

/// The neutral accent of `theme`'s scheme: near white in dark, near black
/// in light.
fn neutral(theme: &Theme) -> Color {
    match theme.scheme {
        Scheme::Light => Color::oklch(0.22, 0.0, 0.0, 1.0),
        Scheme::Dark => Color::oklch(0.90, 0.0, 0.0, 1.0),
    }
}

/// The swatches of the accent `now`: neutral, the colour set, and the one
/// that opens the popover.
pub(super) fn swatches(
    cx: &RowCx<'_>,
    setting: &'static Setting,
    now: Option<&Value>,
    applies: bool,
) -> Element {
    let set = match now {
        Some(Value::Color(Some(text))) => Some(text.clone()),
        _ => None,
    };
    let mut swatches = vec![Swatch::new(neutral(cx.theme), "Neutral")];
    if let Some(color) = set.as_deref().and_then(|t| Color::parse(t).ok()) {
        swatches.push(Swatch::new(color, "Your colour"));
    }
    let selected = Some(usize::from(set.is_some()));
    let (shared, colour, env) = (cx.shared.clone(), cx.shared.colour, cx.shared.env.clone());
    Swatches::new(swatches, selected)
        .label(setting.label)
        .disabled(!applies)
        .custom("Choose a colour\u{2026}", move |cx| colour.open(cx, &env))
        .on_select(move |index, cx| {
            if index == 0 {
                shared.set(cx, setting, Value::Color(None));
            }
        })
        .render(cx.theme)
}
