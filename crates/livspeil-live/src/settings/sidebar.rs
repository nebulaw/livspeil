// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sidebar, the window's full height: search fixed at its top, in the
//! window's bar, and below it, scrolling, the account, then the panes in the
//! schema's groups and order, a lock on those this host cannot apply.

use livspeil_settings::{Group, PANES, pane};
use livspeil_ui_core::{App, Element, View, div, text};
use livspeil_ui_theme::Theme;
use livspeil_ui_widgets::{Env, NavGroup, NavItem, NavList, ScrollView, TextField};

use super::locked;
use super::look::{body, hair, margins, note, sizes};
use super::shared::Shared;

/// The account's picture.
const AVATAR: f32 = 34.0;
/// Space between the sidebar's edge and its search field.
const EDGE: f32 = 10.0;
/// Space between Live's buttons and the search field after them.
const ROOM_GAP: f32 = 4.0;

/// The sidebar, with `list` (a [`list`] in a scroll view) under the search,
/// which keeps `room` free for Live's buttons before it.
pub(super) fn sidebar(app: &App, shared: &Shared, list: &View<ScrollView>, room: f32) -> Element {
    let theme = app.theme();
    let c = theme.colors();
    div()
        .key("sidebar")
        .name("settings-sidebar")
        .flex_col()
        .w(sizes(theme).sidebar_width)
        .h_full()
        .bg(c.surface[0])
        .child(search_band(shared, theme, room))
        .child(div().key("list").grow().child(Element::view(list)))
        .child(
            div()
                .absolute(livspeil_ui_layout::Rect::new(
                    sizes(theme).sidebar_width - 1.0,
                    0.0,
                    1.0,
                    10_000.0,
                ))
                .bg(hair(theme)),
        )
}

/// The scroll view of the sidebar's list; its content is set when what it
/// shows is made.
pub(super) fn list_view(env: &Env) -> ScrollView {
    ScrollView::new(env, |_, _| div())
        .name("settings-sidebar-scroll")
        .label("Panes")
        .focusable(false)
}

/// What scrolls in the sidebar: the account and the panes.
pub(super) fn list(app: &App, shared: &Shared) -> Element {
    div()
        .key("sidebar-list")
        .name("settings-sidebar-list")
        .flex_col()
        .w_full()
        .px(8.0)
        .gap(2.0)
        .style(|s| s.padding.bottom = livspeil_ui_layout::style::LengthPercentage::length(10.0))
        .child(account(app, shared))
        .child(panes(app, shared))
}

/// The search field at the top of the sidebar, in the window's bar (HIG:
/// search at the top of the sidebar), after `room` kept free for Live's
/// buttons. The band's empty space moves the window.
fn search_band(shared: &Shared, theme: &Theme, room: f32) -> Element {
    use livspeil_ui_layout::style::LengthPercentage;
    let start = if room > 0.0 { room + ROOM_GAP } else { EDGE };
    div()
        .key("search-band")
        .name("settings-search-band")
        .flex_col()
        .justify_center()
        .w_full()
        .h(sizes(theme).toolbar_height)
        .window_handle()
        .style(move |s| {
            s.flex_shrink = 0.0;
            s.padding.left = LengthPercentage::length(start);
            s.padding.right = LengthPercentage::length(EDGE);
        })
        .child(Element::view(&shared.search))
}

/// The account: it opens Users & Accounts.
fn account(app: &App, shared: &Shared) -> Element {
    let theme = app.theme();
    let c = theme.colors();
    let users = pane("users");
    let shared = shared.clone();
    let avatar = div()
        .size(AVATAR, AVATAR)
        .rounded(AVATAR / 2.0)
        .bg(c.tile_face)
        .border(1.0, c.tile_edge)
        .flex_row()
        .items_center()
        .justify_center()
        .child(
            text("O")
                .heading()
                .font_size(14.0)
                .font_weight(600.0)
                .text_color(c.text_primary),
        );
    margins(div(), 2.0, 8.0)
        .key("account")
        .name("account")
        .flex_row()
        .items_center()
        .gap(10.0)
        .p(8.0)
        .rounded(theme.tokens.radii.md)
        .on_click(move |_, cx| {
            if let Some(users) = users {
                shared.go(cx, users, None);
            }
        })
        .child(avatar)
        .child(div().flex_col().child(body("Owner", theme)).child(note(
            "Users & Accounts",
            c.text_secondary,
            theme,
        )))
}

/// The panes, in their groups.
fn panes(app: &App, shared: &Shared) -> Element {
    let theme = app.theme();
    let nav = shared.nav.read(app);
    let host = shared.host;
    let groups = [
        Group::Devices,
        Group::LookAndFeel,
        Group::Desktop,
        Group::Services,
        Group::About,
    ];
    let groups = groups.map(|group| {
        NavGroup::new(PANES.iter().filter(|p| p.group == group).map(|p| {
            let item = NavItem::new(p.id, p.label, format!("basic/bx-{}", p.icon));
            if locked(p, host) {
                item.trailing("basic/bx-lock-keyhole").dimmed(true)
            } else {
                item
            }
        }))
    });
    let selected = (!nav.searching()).then(|| nav.pane().id);
    let go = shared.clone();
    NavList::new(groups)
        .selected(selected)
        .label("Panes")
        .on_select(move |id, cx| {
            if let Some(pane) = pane(id) {
                go.go(cx, pane, None);
            }
        })
        .render(theme)
}

/// The search field of the sidebar.
pub(super) fn search_field(env: &livspeil_ui_widgets::Env) -> TextField {
    TextField::new(env, "")
        .placeholder("Search")
        .label("Search settings")
        .icon("basic/bx-search")
        .clearable("Clear the search")
        .fill()
        .name("settings-search")
}
