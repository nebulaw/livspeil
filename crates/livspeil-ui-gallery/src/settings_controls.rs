// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The Settings app's controls, on the "Sliders & numbers" page: a slider
//! with ticks and end labels on a logarithmic scale, a stepper, colour
//! swatches, a key recorder and a sidebar of panes.

use livspeil_ui_core::{App, Element, Keystroke, Model, View, div};
use livspeil_ui_theme::{Color, Theme};
use livspeil_ui_widgets::{
    KeyRecorder, NavGroup, NavItem, NavList, Slider, Stepper, Swatch, Swatches,
};

use crate::pages::{caption, card, column, columns, labeled, set};

/// State of the Settings controls.
pub struct SettingsControls {
    /// Animation speed, 0.25× to 4× on a logarithmic scale.
    pub speed: View<Slider>,
    /// Apps in a row of the dock's board.
    pub columns: View<Stepper>,
    /// The accent swatch chosen.
    pub accent: Model<Option<usize>>,
    /// How often the custom swatch was pressed.
    pub custom_presses: Model<u32>,
    /// The launcher's shortcut.
    pub shortcut: View<KeyRecorder>,
    /// The pane chosen in the sidebar.
    pub pane: Model<Option<String>>,
}

impl std::fmt::Debug for SettingsControls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsControls").finish_non_exhaustive()
    }
}

impl SettingsControls {
    /// Create the controls' state.
    pub fn new(app: &mut App) -> SettingsControls {
        let speed = app.new_model(1.0_f32);
        let speed = app.new_view(
            Slider::new(speed, 0.25, 4.0, 0.05)
                .logarithmic()
                .label("Animation speed")
                .width(200.0)
                .ticks([0.25, 0.5, 1.0, 2.0, 4.0])
                .ends("Slow", "Fast")
                .format_with(|v| format!("{v:.2}\u{d7}"))
                .show_value(),
        );
        let columns = app.new_model(8.0_f64);
        let columns = app.new_view(Stepper::new(columns, 3.0, 24.0, 1.0).label("Apps in a row"));
        let shortcut = app.new_model(Keystroke::parse("alt-space").ok());
        let shortcut = app.new_view(KeyRecorder::new(shortcut).label("Open the launcher"));
        SettingsControls {
            speed,
            columns,
            accent: app.new_model(Some(0)),
            custom_presses: app.new_model(0),
            shortcut,
            pane: app.new_model(Some("appearance".to_owned())),
        }
    }
}

/// The swatches of the accent.
pub(crate) fn accent_swatches() -> [Swatch; 3] {
    [
        Swatch::new(Color::oklch(0.9, 0.0, 0.0, 1.0), "Neutral"),
        Swatch::new(Color::oklch(0.62, 0.16, 300.0, 1.0), "Your colour"),
        Swatch::new(Color::oklch(0.7, 0.13, 200.0, 1.0), "Another colour"),
    ]
}

/// The panes of a sidebar, in groups, the first locked.
pub(crate) fn panes() -> Vec<NavGroup> {
    vec![
        NavGroup::new([
            NavItem::new("displays", "Displays", "filled/bx-windows")
                .trailing("basic/bx-lock")
                .dimmed(true),
            NavItem::new("keyboard", "Keyboard", "filled/bx-keyboard"),
        ]),
        NavGroup::new([
            NavItem::new("appearance", "Appearance", "filled/bx-brush-sparkles"),
            NavItem::new("motion", "Motion", "filled/bx-meteor"),
        ]),
        NavGroup::new([
            NavItem::new("dock", "Dock & Launcher", "filled/bx-dock-bottom-arrow"),
            NavItem::new("notifications", "Notifications", "filled/bx-bell"),
        ]),
        NavGroup::new([NavItem::new("about", "About", "filled/bx-info-circle")]),
    ]
}

/// The cards of the Settings controls.
pub(crate) fn cards(theme: &Theme, s: &SettingsControls, cx: &App) -> Element {
    let accent = s.accent;
    let presses = s.custom_presses;
    let swatches = Swatches::new(accent_swatches(), *accent.read(cx))
        .label("Accent colour")
        .on_select(move |i, cx| set(accent, cx, Some(i)))
        .custom("Choose a colour\u{2026}", move |cx| {
            let n = *presses.read(cx) + 1;
            set(presses, cx, n);
        })
        .render(theme);
    let controls = card(theme, "Settings controls")
        .child(labeled(theme, "Speed", Element::view(&s.speed)))
        .child(labeled(theme, "Columns", Element::view(&s.columns)))
        .child(labeled(theme, "Accent", swatches))
        .child(labeled(theme, "Launcher", Element::view(&s.shortcut)))
        .child(caption(
            theme,
            format!(
                "Press the keycap, then the new keys; Escape keeps the old ones. Custom colour pressed {} times.",
                presses.read(cx)
            ),
        ));
    let pane = s.pane;
    let sidebar = NavList::new(panes())
        .label("Panes")
        .selected(pane.read(cx).clone())
        .on_select(move |id, cx| set(pane, cx, Some(id.to_owned())))
        .render(theme);
    let list = card(theme, "Sidebar of panes")
        .child(div().w(220.0).child(sidebar))
        .child(caption(theme, "Up and Down choose a pane."));
    column().child(columns(controls, list))
}
