// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the dock looks like.

use std::time::Duration;

use livspeil_ui_core::{
    App, Element, Layer, MouseButton, PointerKind, Render, View, ViewContext, div, icon, text,
};
use livspeil_ui_layout::{Point, Rect, Transform2D};
use livspeil_ui_theme::{Color, Elevation, Material, MotionClass, Theme};
use livspeil_ui_widgets::{Role, Semantics, Tooltip, app_tile, flat_tile, on_color};

use super::{DockView, Key, click, drag, open_app_menu, press_down, resize};
use crate::apps::IconSizes;
use crate::board::Tab;
use crate::board::cells::Cell;

/// The mark of an open app: its height, and its width; it is wider for the app
/// in use.
const MARK: f32 = 3.0;
const MARK_WIDTH: (f32, f32) = (6.0, 16.0);
/// How far Livspeil's mark turns when the board opens: its leaves point up,
/// down and to the sides then.
const TURN: f32 = std::f32::consts::FRAC_PI_4;
/// Side of the badge of an app that wants attention.
const BADGE: f32 = 18.0;
/// How long an app that starts takes to fade out and in again, and how much of
/// it stays.
const PULSE: f32 = 0.9;
const FAINT: f32 = 0.4;

/// The key of the layer that an app that starts is on.
fn pulse_layer(app: &mut App, view: View<DockView>) -> Layer {
    app.layer(view.id(), "starting")
}

/// Fade the apps that are starting, all together, while there are any.
pub(super) fn pulse(view: View<DockView>, app: &mut App) {
    // Where nothing is drawn there is nothing to fade.
    let any = move |app: &App| {
        let v = view.read(app);
        !v.gone && v.cells.iter().any(|c| c.starting)
    };
    if !any(app) || app.is_animating(view.id(), "pulse") {
        return;
    }
    let mut time = 0.0;
    app.animate(view.id(), "pulse", move |app, dt| {
        time += dt.max(0.0);
        let on = any(app);
        let turn = (time / PULSE * std::f32::consts::TAU).cos();
        let seen = if on {
            FAINT + (1.0 - FAINT) * (turn + 1.0) / 2.0
        } else {
            1.0
        };
        pulse_layer(app, view).set_opacity(app, seen);
        on
    });
}

impl Render for DockView {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let Some(board) = self.board.filter(|_| !self.gone) else {
            // Nothing is over a fullscreen window: it may go to the screen as
            // it is.
            return div().name("no-dock").hit_test(false);
        };
        let view = cx.view();
        let theme = cx.theme().clone();
        let restyled = self
            .style
            .is_some_and(|s| s != theme.tokens.components.dock);
        let sizes = IconSizes::of(&theme, cx.scale_factor());
        let icons_are_others = !self.apps.borrow().icons_are_for(sizes);
        if restyled || icons_are_others {
            cx.animate(view.id(), "sizes", move |app, _| {
                resize(view, app);
                false
            });
        }
        let layer = cx.layer("dock");
        let starting = pulse_layer(cx, view);
        let tab = board.tab(cx);
        let plate = self.plate.seen();
        let mut all = div()
            .name("dock")
            .absolute(Rect::new(0.0, 0.0, self.screen.width, self.screen.height))
            .layer(layer)
            .keeps_focus()
            .hit_test(false)
            .child(self.plate(board.is_drawn(cx).then(|| board.shown(cx)), plate, &theme));
        if self.plan.board.height == 0.0 || !self.plan.lines.is_empty() {
            for (i, at) in self.plan.lines.iter().enumerate() {
                all = all.child(line(*at, &theme).key(format!("line-{i}")));
            }
        }
        // The one the pointer has is over the others.
        let dragged = self.drag.as_ref().map(|d| Key::App(d.id.clone()));
        let is_dragged = |key: &Key| dragged.as_ref() == Some(key);
        let mut placed: Vec<(&Key, Rect, f32)> = (self.placed.iter())
            .map(|(key, p)| (key, p.at.seen(), p.seen.value()))
            .collect();
        placed.sort_by_key(|(key, ..)| is_dragged(key));
        for (key, at, seen) in placed {
            let what = match key {
                Key::Find => self.tool(view, key, at, tab == Some(Tab::Search), &theme),
                Key::Expand => self.tool(view, key, at, tab.is_some(), &theme),
                _ => {
                    let from_board = self.cell(key).is_none() && is_dragged(key);
                    self.app(view, key, at, (!from_board).then_some(starting), &theme)
                }
            };
            all = all.children(what.map(|e| e.opacity(seen).hit_test(seen > 0.5)));
        }
        if let Some(d) = self.drag.as_ref().filter(|d| d.kept && d.hole.is_none()) {
            all = all.child(self.says(cx, "Remove", d.at, &theme));
        }
        all
    }
}

fn line(at: Rect, theme: &Theme) -> Element {
    let color = theme.colors().text_primary.with_alpha(0.16);
    div().absolute(at).bg(color).hit_test(false)
}

impl DockView {
    /// What the icons are on, with the `tab` of the board while it is drawn.
    /// The tab stands on the row and is uncovered as the plate grows.
    fn plate(&self, tab: Option<Element>, at: Rect, theme: &Theme) -> Element {
        let style = theme.tokens.components.dock;
        let row = self.plan.row.height;
        let plate = div()
            .key("plate")
            .name("dock-plate")
            .absolute(at)
            .rounded(style.radius)
            .clip()
            .material(Material::Frost)
            .elevation(Elevation::E3)
            // A press between two icons is on the dock, and does nothing.
            .on_pointer_down(|_, cx| cx.stop_propagation());
        let Some(tab) = tab else {
            return plate;
        };
        let height = self.board_height;
        let stands = at.height - row;
        plate
            .child(
                div()
                    .key("board")
                    .name("board")
                    .absolute(Rect::new(0.0, stands - height, at.width, height))
                    .clip()
                    .child(tab.key("tab")),
            )
            // One light line parts the apps of the dock from the board.
            .child(
                line(
                    Rect::new(style.pad, stands, at.width - 2.0 * style.pad, 1.0),
                    theme,
                )
                .key("on-the-row"),
            )
    }

    /// The element of something in the row whose icon is at `icon`. It takes
    /// the press for all of its place, down to the edge of the screen.
    fn place(&self, icon: Rect, name: String, theme: &Theme) -> (Element, Rect) {
        let gap =
            theme.tokens.components.dock.gap * icon.width / theme.tokens.components.dock.icon_size;
        let (x, y) = (icon.x - gap / 2.0, icon.y - gap / 2.0);
        let lowest = self.plan.row.bottom() - icon.bottom() < icon.height;
        let bottom = if lowest && self.drag.is_none() {
            self.screen.height
        } else {
            icon.bottom() + gap / 2.0
        };
        let place = Rect::new(x, y, icon.width + gap, bottom - y);
        let inside = Rect::new(icon.x - x, icon.y - y, icon.width, icon.height);
        (div().name(name).absolute(place), inside)
    }

    fn tool(
        &self,
        view: View<DockView>,
        key: &Key,
        at: Rect,
        on: bool,
        theme: &Theme,
    ) -> Option<Element> {
        let find = *key == Key::Find;
        let (name, says) = match (find, on) {
            (true, _) => ("dock-find", "Search"),
            (false, false) => ("dock-expand", "All apps"),
            (false, true) => ("dock-expand", "Close"),
        };
        let (place, inside) = self.place(at, name.to_owned(), theme);
        let accent = theme.accent();
        let (fill, mark) = if find && !on {
            (theme.colors().surface[3], theme.colors().text_primary)
        } else {
            (accent, on_color(accent))
        };
        let glyph = |name: &str, of_it: f32| {
            let side = at.width * of_it;
            icon(name).size(side, side).text_color(mark)
        };
        let shown = if find {
            flat_tile(glyph("basic/bx-search", 0.5), at.width, fill, theme)
        } else {
            let turn = Transform2D::rotate(self.turned.value() * TURN);
            let clover = glyph("lv-clover", 0.55).transform(turn);
            disc(clover, at.width, fill, theme)
        };
        let (pressed, down) = (key.clone(), key.clone());
        let place = place
            .key(name)
            .on_click(move |_, cx| click(view, cx, &pressed))
            .on_pointer_down(move |ev, cx| {
                if ev.kind == PointerKind::Down(MouseButton::Left) {
                    press_down(view, cx, &down);
                }
            })
            .child(centred(shown, inside, theme));
        let semantics = Semantics::new(Role::Button).label(says).expanded(on);
        Some(says_name(
            &self.env,
            says.to_owned(),
            semantics.apply(place),
        ))
    }

    /// The app `key`, with its icon at `at`; `starting` is the layer of those
    /// that are on their way.
    fn app(
        &self,
        view: View<DockView>,
        key: &Key,
        at: Rect,
        starting: Option<Layer>,
        theme: &Theme,
    ) -> Option<Element> {
        let apps = self.apps.borrow();
        let data = key.app().and_then(|id| apps.large_icon(id));
        let shown = app_tile(data, at.width, theme);
        let Some(cell) = self.cell(key) else {
            // It is dragged here from the board, or it is on its way out.
            let (place, inside) = self.place(at, "dock-guest".to_owned(), theme);
            let place = place.key(format!("{key:?}")).hit_test(false);
            return Some(place.child(centred(shown, inside, theme)));
        };
        let (place, inside) = self.place(at, format!("dock:{}", cell.name), theme);
        let mut held = centred(shown, inside, theme);
        if let Some(layer) = starting.filter(|_| cell.starting) {
            held = held.layer(layer);
        }
        let mut place = place.key(format!("{key:?}")).child(held);
        if !cell.windows.is_empty() {
            place = place.child(self.mark(cell, inside, theme));
        }
        if cell.wants_attention() {
            place = place.child(bell(inside, theme));
        }
        let (pressed, asked) = (key.clone(), key.clone());
        place = place
            .on_click(move |_, cx| click(view, cx, &pressed))
            .on_pointer_down(move |ev, cx| {
                if ev.kind == PointerKind::Down(MouseButton::Left) {
                    press_down(view, cx, &asked);
                }
                if ev.kind != PointerKind::Down(MouseButton::Right) {
                    return;
                }
                let at = cx.visual_bounds(cx.element_id()).unwrap_or(cx.bounds());
                if let Some(cell) = view.read(cx).cell(&asked).cloned() {
                    open_app_menu(view, cx, &cell, at);
                }
                cx.stop_propagation();
            });
        if let Some(id) = key.app().map(str::to_owned) {
            place = place.on_drag(move |ev, cx| drag::dragged(view, cx, &id, ev, true));
        }
        let semantics = Semantics::new(Role::Button).label(&*spoken(cell));
        let place = semantics.apply(place);
        Some(if self.drag.is_some() {
            place
        } else {
            says_name(&self.env, cell.name.clone(), place)
        })
    }

    /// The mark of an open app, between its icon and the next row or the edge.
    fn mark(&self, cell: &Cell, icon: Rect, theme: &Theme) -> Element {
        let width = if cell.is_in_use() {
            MARK_WIDTH.1
        } else {
            MARK_WIDTH.0
        };
        let seen = match (cell.is_in_use(), cell.is_put_away()) {
            (true, _) => 1.0,
            (_, true) => 0.32,
            _ => 0.62,
        };
        let below = theme.tokens.components.dock.pad / 2.0;
        div()
            .key("mark")
            .name("dock-mark")
            .absolute(Rect::new(
                icon.center().x - width / 2.0,
                icon.bottom() + below - MARK / 2.0,
                width,
                MARK,
            ))
            .rounded(MARK / 2.0)
            .bg(theme.colors().text_primary.with_alpha(seen))
            .hit_test(false)
    }

    /// `words` over what the pointer has at `at`.
    fn says(&self, app: &App, words: &'static str, at: Point, theme: &Theme) -> Element {
        let size = theme.metrics().body;
        let icon = app.theme().tokens.components.dock.icon_size;
        let (width, height) = (size * 6.0, size * 1.9);
        div()
            .key("says")
            .name("dock-says")
            .absolute(Rect::new(
                at.x - width / 2.0,
                at.y - icon / 2.0 - height - 8.0,
                width,
                height,
            ))
            .flex_row()
            .items_center()
            .justify_center()
            .rounded(theme.tokens.radii.sm)
            .bg(theme.colors().surface[2])
            .hit_test(false)
            .child(
                text(words)
                    .key("words")
                    .font_size(size)
                    .text_color(theme.colors().text_primary),
            )
    }
}

/// `shown` in the middle of its place, a little smaller while it is pressed.
fn centred(shown: Element, at: Rect, theme: &Theme) -> Element {
    let pressed = theme.tokens.components.button.press_scale;
    div()
        .key("held")
        .absolute(at)
        .flex_row()
        .items_center()
        .justify_center()
        .hit_test(false)
        .transition(MotionClass::Micro)
        .active(move |r| r.scale(pressed))
        .press_with_parent()
        .child(shown)
}

/// `glyph` on a disc of `color` as wide as an app's tile in an icon of
/// `side`.
fn disc(glyph: Element, side: f32, color: Color, theme: &Theme) -> Element {
    let wide = side - 2.0 * (side * theme.tokens.components.tile.inset).round();
    div()
        .key("icon")
        .size(wide, wide)
        .rounded(wide)
        .bg(color)
        .flex_row()
        .items_center()
        .justify_center()
        .hit_test(false)
        .child(glyph.key("glyph").hit_test(false))
}

/// The badge of an app that wants attention, on the corner of its icon.
fn bell(at: Rect, theme: &Theme) -> Element {
    let accent = theme.accent();
    let (x, y) = (at.right() - BADGE * 0.8, at.y - BADGE * 0.2);
    div()
        .key("bell")
        .name("dock-bell")
        .absolute(Rect::new(x, y, BADGE, BADGE))
        .rounded(BADGE / 2.0)
        .flex_row()
        .items_center()
        .justify_center()
        .bg(accent)
        .hit_test(false)
        .child(
            icon("filled/bx-bell-ring")
                .key("glyph")
                .size(BADGE * 0.7, BADGE * 0.7)
                .text_color(on_color(accent))
                .hit_test(false),
        )
}

/// What assistive technology says of an app.
fn spoken(cell: &Cell) -> String {
    let mut words = cell.name.clone();
    match cell.windows.len() {
        0 if cell.starting => words.push_str(", starting"),
        0 => {}
        1 => words.push_str(", 1 window"),
        n => words.push_str(&format!(", {n} windows")),
    }
    if cell.is_put_away() {
        words.push_str(", minimised");
    }
    if cell.wants_attention() {
        words.push_str(", wants attention");
    }
    words
}

/// `name` over `place` while the pointer is on it.
fn says_name(env: &livspeil_ui_widgets::Env, name: String, place: Element) -> Element {
    Tooltip::new(name).delay(Duration::ZERO).attach(env, place)
}
