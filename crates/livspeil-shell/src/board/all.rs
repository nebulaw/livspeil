// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Every installed app, as icons in rows: a tab of the board.

use std::rc::Rc;
use std::time::Duration;

use livspeil_desk::clean_text;
use livspeil_ui_core::{
    App, DragEvent, Element, EntityId, EventCx, ImageData, Key, MouseButton, NamedKey, Phase,
    PointerKind, Render, View, ViewContext, div,
};
use livspeil_ui_layout::{Rect, Vec2};
use livspeil_ui_widgets::{Env, Role, ScrollView, Semantics, Tooltip};

use crate::apps::SharedApps;
use crate::icon::app_icon;

/// What is done with an app of the tab.
pub(crate) enum Act<'a> {
    /// It is pressed, or chosen with the keyboard.
    Choose { id: &'a str, name: &'a str },
    /// Its menu is wanted, at this place in the window.
    Menu { id: &'a str, at: Rect },
    /// It is dragged.
    Drag { id: &'a str, event: &'a DragEvent },
    /// Something is typed: for the search.
    Type(&'a str),
}

type OnAct = Rc<dyn Fn(&mut EventCx<'_>, Act<'_>)>;

/// How large everything is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Sizes {
    pub(crate) icon: f32,
    /// From one icon to the next.
    pub(crate) pitch: f32,
    pub(crate) columns: usize,
    /// Above the first row and below the last.
    pub(crate) edge: f32,
    pub(crate) rows: usize,
}

#[derive(Clone, PartialEq)]
struct Item {
    id: String,
    name: String,
    icon: Option<ImageData>,
}

/// The apps by their names, and the one the keys have picked.
pub(crate) struct Apps {
    env: Env,
    name: &'static str,
    list: Option<View<ScrollView>>,
    items: Vec<Item>,
    /// Of the apps that the items are of.
    version: Option<u64>,
    picked: Option<usize>,
    sizes: Sizes,
    on_act: OnAct,
}

/// The rows, in what scrolls them.
struct Rows {
    of: View<Apps>,
}

/// The tab: a handle.
#[derive(Clone, Copy)]
pub(crate) struct AllApps {
    view: View<Apps>,
    list: View<ScrollView>,
    name: &'static str,
}

impl std::fmt::Debug for AllApps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("AllApps").field(&self.name).finish()
    }
}

impl AllApps {
    /// The tab, whose elements are named by `name`: `<name>` itself, and
    /// `<name>:<app>`.
    pub(crate) fn mount(
        app: &mut App,
        env: &Env,
        name: &'static str,
        on_act: impl Fn(&mut EventCx<'_>, Act<'_>) + 'static,
    ) -> AllApps {
        let view = app.new_view(Apps {
            env: env.clone(),
            name,
            list: None,
            items: Vec::new(),
            version: None,
            picked: None,
            sizes: Sizes::default(),
            on_act: Rc::new(on_act),
        });
        let rows = app.new_view(Rows { of: view });
        let list = app.new_view(
            ScrollView::new(env, move |_, _| Element::view(&rows))
                .name(format!("{name}-list"))
                .label("All apps")
                .focusable(false),
        );
        for part in [rows.id(), list.id()] {
            app.own(view.id(), part);
        }
        view.update(app, |v, _| v.list = Some(list));
        AllApps { view, list, name }
    }

    pub(crate) fn id(self) -> EntityId {
        self.view.id()
    }

    /// The element that hears the keys.
    pub(crate) fn name(self) -> &'static str {
        self.name
    }

    pub(crate) fn element(self) -> Element {
        Element::view(&self.view)
    }

    /// Nothing is picked, and the first row is seen.
    pub(crate) fn reset(self, app: &mut App) {
        self.view.update(app, |v, cx| {
            v.picked = None;
            cx.notify();
        });
        ScrollView::jump_to(self.list, app, Vec2::ZERO);
    }

    /// Show the apps as `apps` has them now.
    pub(crate) fn follow(self, app: &mut App, apps: &SharedApps) {
        let apps = apps.borrow();
        let version = Some(apps.version());
        // It is asked at everything that happens on the desktop.
        if self.view.read(app).version == version {
            return;
        }
        let entries = apps.entries().iter();
        let mut items: Vec<Item> = entries
            .map(|e| Item {
                id: e.id.clone(),
                name: clean_text(&e.name),
                icon: apps.large_icon(&e.id).cloned(),
            })
            .collect();
        items.sort_by_cached_key(|i| (i.name.to_lowercase(), i.id.clone()));
        self.view.update(app, |v, cx| {
            v.version = version;
            if v.items != items {
                v.picked = v.picked.filter(|at| *at < items.len());
                v.items = items;
                cx.notify();
            }
        });
    }

    pub(crate) fn set_sizes(self, app: &mut App, sizes: Sizes) {
        self.view.update(app, |v, cx| {
            if v.sizes != sizes {
                v.sizes = sizes;
                cx.notify();
            }
        });
    }

    /// Its height for the rows it is to show.
    #[allow(clippy::cast_precision_loss)]
    pub(crate) fn height(self, app: &App) -> f32 {
        let s = self.view.read(app).sizes;
        s.rows as f32 * s.pitch + 2.0 * s.edge
    }

    /// Pick the app that the keys go to from the one that is picked.
    fn step(self, app: &mut App, key: NamedKey) {
        let to = self.view.update(app, |v, cx| {
            let (last, columns) = (v.items.len().checked_sub(1)?, v.sizes.columns.max(1));
            let to = match (v.picked, key) {
                (None, _) => 0,
                (Some(at), NamedKey::Left) => at.saturating_sub(1),
                (Some(at), NamedKey::Right) => (at + 1).min(last),
                (Some(at), NamedKey::Up) => at.checked_sub(columns).unwrap_or(at),
                (Some(at), NamedKey::Down) if at + columns <= last => at + columns,
                // From above the end of the last row to that end.
                (Some(at), NamedKey::Down) if at / columns < last / columns => last,
                (Some(_), NamedKey::Home) => 0,
                (Some(_), NamedKey::End) => last,
                (Some(at), _) => at,
            };
            v.picked = Some(to);
            cx.notify();
            Some((to / columns, v.sizes))
        });
        if let Some((row, sizes)) = to {
            #[allow(clippy::cast_precision_loss)]
            let y = sizes.edge + row as f32 * sizes.pitch;
            ScrollView::jump_into_view(self.list, app, Rect::new(0.0, y, 1.0, sizes.pitch));
        }
    }
}

impl Render for Apps {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let Some(list) = self.list else {
            return div();
        };
        let this = AllApps {
            view: cx.view(),
            list,
            name: self.name,
        };
        let typed = Rc::clone(&self.on_act);
        div()
            .name(self.name)
            .w_full()
            .h_full()
            .tab_index(0)
            .on_key(Phase::Bubble, move |ev, cx| {
                let Key::Named(key) = ev.key else {
                    return;
                };
                if !ev.pressed {
                    return;
                }
                use NamedKey::{Down, End, Enter, Home, Left, Right, Up};
                match key {
                    Left | Right | Up | Down | Home | End => this.step(cx, key),
                    Enter => {
                        let v = this.view.read(cx);
                        let (on_act, picked) = (Rc::clone(&v.on_act), v.picked);
                        let Some(item) = picked.and_then(|at| v.items.get(at)).cloned() else {
                            return;
                        };
                        let (id, name) = (&item.id, &item.name);
                        on_act(cx, Act::Choose { id, name });
                    }
                    _ => return,
                }
                cx.stop_propagation();
            })
            .on_text_input(move |text, cx| {
                if !text.trim().is_empty() {
                    typed(cx, Act::Type(text));
                    cx.stop_propagation();
                }
            })
            .child(Element::view(&list))
    }
}

impl Render for Rows {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let v = self.of.read(cx);
        let s = v.sizes;
        let mut rows = div()
            .key("rows")
            .w_full()
            .flex_col()
            .items_center()
            .py(s.edge);
        for (row, items) in v.items.chunks(s.columns.max(1)).enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let mut line = div()
                .key(format!("row-{row}"))
                .flex_row()
                .w(s.columns as f32 * s.pitch)
                .h(s.pitch);
            for (column, item) in items.iter().enumerate() {
                let picked = v.picked == Some(row * s.columns + column);
                line = line.child(cell(v, item, picked, &theme));
            }
            rows = rows.child(line);
        }
        Semantics::new(Role::ListBox).label("All apps").apply(rows)
    }
}

fn cell(v: &Apps, item: &Item, picked: bool, theme: &livspeil_ui_theme::Theme) -> Element {
    let s = v.sizes;
    let (pressed, asked, dragged) = (
        (Rc::clone(&v.on_act), item.clone()),
        (Rc::clone(&v.on_act), item.id.clone()),
        (Rc::clone(&v.on_act), item.id.clone()),
    );
    let mut cell = div()
        .key(item.id.clone())
        .name(format!("{}:{}", v.name, item.name))
        .size(s.pitch, s.pitch)
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(s.pitch * 0.24)
        .on_click(move |_, cx| {
            let (on_act, Item { id, name, .. }) = &pressed;
            on_act(cx, Act::Choose { id, name });
        })
        .on_pointer_down(move |ev, cx| {
            if ev.kind == PointerKind::Down(MouseButton::Right) {
                let at = cx.visual_bounds(cx.element_id()).unwrap_or(cx.bounds());
                asked.0(cx, Act::Menu { id: &asked.1, at });
                cx.stop_propagation();
            }
        })
        .on_drag(move |event, cx| {
            let id = &dragged.1;
            dragged.0(cx, Act::Drag { id, event });
        })
        .child(app_icon(item.icon.as_ref(), s.icon, theme).press_with_parent());
    if picked {
        cell = cell.bg(theme.colors().row_highlight);
    }
    let semantics = Semantics::new(Role::ListBoxOption)
        .label(&*item.name)
        .selected(picked);
    let cell = semantics.apply(cell);
    Tooltip::new(item.name.clone())
        .delay(Duration::ZERO)
        .attach(&v.env, cell)
}
