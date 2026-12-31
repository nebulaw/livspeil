// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`NavList`]: the sidebar of an app's panes, in groups.

use std::rc::Rc;

use livspeil_ui_core::{Element, EventCx, SharedString, div, icon, text};
use livspeil_ui_theme::Theme;

use crate::app_tile::glyph_tile;
use crate::keymap::actions;
use crate::semantics::{Role, SemanticAction, Semantics};
use crate::style::{self, metrics};

type SelectFn = Rc<dyn Fn(&str, &mut EventCx<'_>)>;

/// Of a row's tile, the side of the glyph on it.
const GLYPH: f32 = 14.0 / 22.0;

/// One row: a pane.
#[derive(Clone, Debug, PartialEq)]
pub struct NavItem {
    /// What the app knows it by; [`NavList::on_select`] reports it.
    pub id: SharedString,
    /// Its name.
    pub label: SharedString,
    /// The Boxicons glyph on its tile (`filled/bx-keyboard`).
    pub icon: SharedString,
    /// A Boxicons glyph at its end (`basic/bx-lock`), if any.
    pub trailing: Option<SharedString>,
    /// Shown dimmed (what cannot change here); it can still be chosen.
    pub dimmed: bool,
}

impl NavItem {
    /// The row `id`, named `label`, with `icon` on its tile.
    #[must_use]
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        icon: impl Into<SharedString>,
    ) -> Self {
        NavItem {
            id: id.into(),
            label: label.into(),
            icon: icon.into(),
            trailing: None,
            dimmed: false,
        }
    }

    /// Show `icon` at the row's end.
    #[must_use]
    pub fn trailing(mut self, icon: impl Into<SharedString>) -> Self {
        self.trailing = Some(icon.into());
        self
    }

    /// Show the row dimmed.
    #[must_use]
    pub fn dimmed(mut self, dimmed: bool) -> Self {
        self.dimmed = dimmed;
        self
    }
}

/// Rows that belong together, set apart from the next group by space.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct NavGroup {
    /// Its rows, in order.
    pub items: Vec<NavItem>,
}

impl NavGroup {
    /// A group of `items`.
    #[must_use]
    pub fn new(items: impl IntoIterator<Item = NavItem>) -> Self {
        NavGroup {
            items: items.into_iter().collect(),
        }
    }
}

/// The sidebar of an app's panes: rows of a small app tile with the pane's
/// glyph and its name, in groups set apart by space, with an optional
/// glyph at the end of a row (a lock). The selected row is lit with
/// `highlight.row`. One tab stop (key context `NavList`): Up/Down choose
/// the row above or below (no wrap), Home/End the first and the last.
/// While the app searches it can keep only the rows that match
/// ([`NavList::retain`]) and select none. Its sizes are
/// `components.nav_list`. The caller owns the selection and hears it
/// through [`NavList::on_select`].
#[derive(Clone)]
pub struct NavList {
    groups: Vec<NavGroup>,
    selected: Option<SharedString>,
    label: Option<SharedString>,
    on_select: Option<SelectFn>,
}

impl std::fmt::Debug for NavList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NavList")
            .field("groups", &self.groups)
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

impl NavList {
    /// The rows of `groups`, none selected.
    #[must_use]
    pub fn new(groups: impl IntoIterator<Item = NavGroup>) -> Self {
        NavList {
            groups: groups.into_iter().collect(),
            selected: None,
            label: None,
            on_select: None,
        }
    }

    /// Select the row `id`, or none.
    #[must_use]
    pub fn selected(mut self, id: Option<impl Into<SharedString>>) -> Self {
        self.selected = id.map(Into::into);
        self
    }

    /// Keep only the rows `keep` says, and the groups that still have one.
    #[must_use]
    pub fn retain(mut self, keep: impl Fn(&NavItem) -> bool) -> Self {
        for g in &mut self.groups {
            g.items.retain(&keep);
        }
        self.groups.retain(|g| !g.items.is_empty());
        self
    }

    /// Accessible name.
    #[must_use]
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Called with the id of the row chosen, by a click or a key.
    #[must_use]
    pub fn on_select(mut self, f: impl Fn(&str, &mut EventCx<'_>) + 'static) -> Self {
        self.on_select = Some(Rc::new(f));
        self
    }

    /// Every row shown, in order.
    pub fn items(&self) -> impl Iterator<Item = &NavItem> {
        self.groups.iter().flat_map(|g| &g.items)
    }

    /// The index of the selected row among those shown.
    fn selected_index(&self) -> Option<usize> {
        let selected = self.selected.as_deref()?;
        self.items().position(|i| &*i.id == selected)
    }

    /// Semantics: `ListBox` with a `ListBoxOption` per row.
    #[must_use]
    pub fn semantics(&self) -> Semantics {
        let selected = self.selected_index();
        let mut s = Semantics::new(Role::ListBox)
            .label_opt(self.label.as_deref())
            .interactive(false, &[SemanticAction::Focus]);
        for (i, item) in self.items().enumerate() {
            s = s.child(
                Semantics::new(Role::ListBoxOption)
                    .label(&*item.label)
                    .selected(selected == Some(i))
                    .interactive(false, &[SemanticAction::Click]),
            );
        }
        s
    }

    /// Build the element (name `nav-list`, its rows `nav:<id>`).
    #[must_use]
    pub fn render(self, theme: &Theme) -> Element {
        let look = theme.tokens.components.nav_list;
        let sem = self.semantics();
        let selected = self.selected_index();
        let mut list = div()
            .name("nav-list")
            .key_context("NavList")
            .w_full()
            .flex_col()
            .gap(look.group_gap)
            .rounded(theme.tokens.radii.sm)
            .border(1.0, theme.colors().focus_ring.with_alpha(0.0));
        let mut index = 0;
        for (g, group) in self.groups.iter().enumerate() {
            let mut rows = div().key(format!("group-{g}")).flex_col();
            for item in &group.items {
                let mut row = self.row(theme, item, selected == Some(index));
                if let Some(part) = sem.children.get(index) {
                    row = part.apply(row);
                }
                rows = rows.child(row);
                index += 1;
            }
            list = list.child(rows);
        }
        list = sem.apply(list);
        list = list
            .focusable()
            .focus_visual(|r| r.border_color(theme.colors().focus_ring));
        self.keys(list, selected)
    }

    /// One row: its tile, its name, and its glyph at the end.
    fn row(&self, theme: &Theme, item: &NavItem, selected: bool) -> Element {
        let look = theme.tokens.components.nav_list;
        let c = theme.colors();
        let glyph_side = (look.icon_size * GLYPH).round();
        let glyph = icon(item.icon.clone())
            .size(glyph_side, glyph_side)
            .text_color(c.text_primary);
        let mut row = div()
            .key(format!("row-{}", item.id))
            .name(format!("nav:{}", item.id))
            .flex_row()
            .items_center()
            .h(look.row_height)
            .px(look.row_inset)
            .gap(look.icon_gap)
            .rounded(theme.tokens.radii.sm)
            .child(glyph_tile(glyph, look.icon_size, theme))
            .child(
                text(item.label.clone())
                    .key("label")
                    .font_size(metrics(theme).font)
                    .text_color(if item.dimmed {
                        c.text_tertiary
                    } else {
                        c.text_primary
                    })
                    .truncate()
                    .grow()
                    .hit_test(false),
            );
        if let Some(name) = &item.trailing {
            row = row.child(
                icon(name.clone())
                    .key("trailing")
                    .size(look.trailing_size, look.trailing_size)
                    .text_color(c.text_tertiary)
                    .hit_test(false),
            );
        }
        if selected {
            row = row.bg(style::row_highlight(theme));
        } else {
            let lit = c.row_highlight;
            row = row.hover(move |r| r.bg(lit.with_alpha(lit.alpha * 0.6)));
        }
        match self.on_select.clone() {
            Some(f) => {
                let id = item.id.clone();
                row.on_click(move |_, cx| f(&id, cx))
            }
            None => row,
        }
    }

    /// Up, Down, Home and End choose another row.
    fn keys(&self, list: Element, selected: Option<usize>) -> Element {
        let Some(f) = self.on_select.clone() else {
            return list;
        };
        let ids: Rc<Vec<SharedString>> = Rc::new(self.items().map(|i| i.id.clone()).collect());
        let enabled = Rc::new(vec![true; ids.len()]);
        let nav = |dir: isize, edge: bool| {
            let (f, ids, enabled) = (f.clone(), ids.clone(), enabled.clone());
            move |cx: &mut EventCx<'_>| {
                let next = if edge {
                    style::edge_enabled(&enabled, dir)
                } else {
                    style::step_enabled(&enabled, selected, dir, false)
                };
                if let Some(n) = next.filter(|n| Some(*n) != selected) {
                    f(&ids[n], cx);
                }
            }
        };
        list.on_action(actions::NEXT, nav(1, false))
            .on_action(actions::PREV, nav(-1, false))
            .on_action(actions::FIRST, nav(1, true))
            .on_action(actions::LAST, nav(-1, true))
    }
}
