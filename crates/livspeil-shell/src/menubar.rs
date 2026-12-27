// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The menubar (F14.1): the app with the keyboard and its menus, the
//! workspaces, the date and the time. It goes out over a fullscreen window
//! and comes back when the pointer reaches the top edge, or while one of its
//! menus is open.

use std::time::Instant;

use livspeil_desk::{Layout, WorkspaceId};
use livspeil_shell_messages::{
    Action, Ask, Entry, State, Window, WindowAsk, Workspace, window_entries,
};
use livspeil_ui_core::{
    App, Element, FontFeature, Model, Render, Role, Semantics, SharedString, View, ViewContext,
    div, icon, text,
};
use livspeil_ui_layout::Rect;
use livspeil_ui_layout::style::{Dimension, JustifyContent};
use livspeil_ui_theme::Theme;
use livspeil_ui_widgets::{Env, Menu, MenuBar};

use crate::apps::Apps;
use crate::clock::Clock;
use crate::slide::Slide;
use crate::window_menu::menu;
use crate::{Core, ask};

/// The bar's element, while there is one.
const NAME: &str = "menubar";

/// The bar's height, in logical pixels.
pub const HEIGHT: u16 = 28;

/// Side of a workspace's dot, and what of the bar belongs to it.
const DOT: f32 = 6.0;
const DOT_CELL: f32 = 12.0;
/// Side of the bell in the place of a dot.
const BELL: f32 = 12.0;
/// The width of "3 / 32" when the dots do not fit.
const COUNT: f32 = 48.0;
/// The most of the bar's width that is for dots.
const DOTS_MOST: f32 = 0.4;
/// The slot of the layout's name beside the dots, and the space before it.
const LABEL: f32 = 64.0;
const LABEL_GAP: f32 = 10.0;
/// Space at either end.
const END: f32 = 8.0;
/// The size of the small words.
const SMALL: f32 = 11.0;

/// What the bar needs of the desktop.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Facts {
    look: Look,
    /// What is in the menu under each title.
    menus: Vec<Vec<Entry>>,
}

/// What is seen of it. The bar is drawn again when this is different, not for
/// each thing that is told (an app that keeps changing its title).
#[derive(Clone, Debug, PartialEq)]
struct Look {
    /// The app with the keyboard, and its menus.
    titles: Vec<String>,
    workspaces: Vec<Workspace>,
    shown: WorkspaceId,
    /// Workspaces with a window that asks for attention, but for the one
    /// that is shown.
    attention: Vec<WorkspaceId>,
    /// A fullscreen window covers the bar's place, and the pointer did not
    /// call the bar out.
    covered: bool,
    /// How wide the screen is, which may be another than the host's window.
    width: f32,
}

impl Facts {
    pub(crate) fn of(state: &State, apps: &mut Apps) -> Facts {
        let window = state.focused();
        let (titles, menus) = match window {
            Some(window) => {
                let app = apps.name_of(&window.app);
                let entries = app_entries(state, window, &app);
                let menus = vec![entries, window_entries(state, window)];
                (vec![app, "Window".to_owned()], menus)
            }
            None => (vec!["Livspeil".to_owned()], vec![session_entries()]),
        };
        let look = Look {
            titles,
            workspaces: state.workspaces.clone(),
            shown: state.shown,
            attention: (state.windows.iter())
                .filter(|w| w.attention && w.workspace != state.shown)
                .map(|w| w.workspace)
                .collect(),
            covered: state.screen.fullscreen.is_some() && !state.screen.revealed,
            width: state.screen.output.width,
        };
        Facts { look, menus }
    }
}

/// The menu under the app's name: close all of its windows.
fn app_entries(state: &State, window: &Window, name: &str) -> Vec<Entry> {
    // An app that does not say what it is has the one window.
    let its = |w: &&Window| w.id == window.id || (!w.app.is_empty() && w.app == window.app);
    let windows: Vec<&Window> = state.windows.iter().filter(its).collect();
    let mut entries: Vec<Entry> = Vec::new();
    if windows.len() > 1 {
        entries.extend(windows.iter().map(|w| {
            Entry::Do(Action {
                label: titled(w, name),
                key: None,
                ask: Ask::Window(w.id, WindowAsk::Focus),
            })
        }));
        entries.push(Entry::Separator);
    }
    entries.push(Entry::Do(Action {
        label: format!("Quit {name}"),
        key: None,
        ask: Ask::CloseApp(window.id),
    }));
    entries
}

/// A window by its title, in a menu.
fn titled(window: &Window, name: &str) -> String {
    const MOST: usize = 48;
    if window.title.is_empty() {
        return name.to_owned();
    }
    let mut chars = window.title.chars();
    let mut title: String = chars.by_ref().take(MOST).collect();
    if chars.next().is_some() {
        title.push('…');
    }
    title
}

/// The menu with no window: the session's.
fn session_entries() -> Vec<Entry> {
    vec![Entry::Do(Action {
        label: "Log out".to_owned(),
        key: Some("desk.quit".to_owned()),
        ask: Ask::LogOut,
    })]
}

/// The bar.
pub(crate) struct Menubar {
    core: Model<Core>,
    menus: View<MenuBar>,
    facts: Option<Facts>,
    /// Kept free at the left.
    start: f32,
    clock: Clock,
    time: String,
    slide: Slide,
    /// One of its menus is open.
    open: bool,
    /// It goes out, or is.
    out: bool,
    /// It is all the way out, and nothing of it is drawn.
    gone: bool,
}

impl Menubar {
    pub(crate) fn mount(
        app: &mut App,
        env: &Env,
        core: Model<Core>,
        clock: Clock,
        start: f32,
    ) -> View<Menubar> {
        let menus = MenuBar::new(env)
            .name("menubar-menus")
            .plain(f32::from(HEIGHT), END);
        let menus = app.new_view(menus);
        let bar = app.new_view(Menubar {
            core,
            menus,
            facts: None,
            start,
            time: String::new(),
            clock: clock.clone(),
            slide: Slide::default(),
            open: false,
            out: false,
            gone: false,
        });
        // It stays while a menu is open, and may go when that closes.
        bar.update(app, |_, cx| {
            cx.watch(menus.id(), move |app| {
                let open = menus.update(app, |m, _| m.open_menu().is_some());
                bar.update(app, |b, _| b.open = open);
                go_out_or_in(bar, app);
            });
        });
        set_clock(bar, app, clock);
        bar
    }
}

/// Read the time from `clock` from now on.
pub(crate) fn set_clock(bar: View<Menubar>, app: &mut App, clock: Clock) {
    bar.update(app, |b, _| b.clock = clock);
    tell_time(bar, app);
}

/// Show the time, and look again when it may be another. Only a new minute
/// draws.
fn tell_time(bar: View<Menubar>, app: &mut App) {
    let next = bar.update(app, |b, cx| {
        let time = b.clock.text();
        if b.time != time {
            b.time = time;
            cx.notify();
        }
        b.clock.next()
    });
    app.at(Instant::now() + next, bar.id(), "clock", move |app| {
        tell_time(bar, app);
    });
}

/// Show `facts`.
///
/// The desktop's view calls this while it is drawn, and a view that reads
/// another then is drawn again with it. So here and in what it calls the bar
/// is asked with `update`, which leaves no such tie.
pub(crate) fn show(bar: View<Menubar>, app: &mut App, facts: Facts) {
    let (core, menus, same, same_look) = bar.update(app, |b, _| {
        let was = b.facts.as_ref();
        let same = was == Some(&facts);
        let same_look = was.is_some_and(|f| f.look == facts.look);
        (b.core, b.menus, same, same_look)
    });
    if same {
        return;
    }
    let titled: Vec<(SharedString, Menu)> = (facts.look.titles.iter().zip(&facts.menus))
        .map(|(title, entries)| {
            let menu = menu(app, entries.clone(), move |app, wanted| {
                let _ = ask(app, core, wanted);
            });
            (title.clone().into(), menu)
        })
        .collect();
    // First what is so now: who watches the menus looks at it.
    bar.update(app, |b, cx| {
        b.facts = Some(facts);
        if !same_look {
            cx.notify();
        }
    });
    menus.update(app, |m, cx| {
        m.set_menus(titled);
        if !same_look {
            cx.notify();
        }
    });
    go_out_or_in(bar, app);
}

/// Send the bar where it belongs now.
fn go_out_or_in(bar: View<Menubar>, app: &mut App) {
    let goes = bar.update(app, |b, cx| {
        let covered = b.facts.as_ref().is_some_and(|f| f.look.covered);
        let out = covered && !b.open;
        (out != b.out).then(|| {
            (b.out, b.gone) = (out, false);
            cx.notify();
            (out, b.slide.clone())
        })
    });
    let Some((out, slide)) = goes else {
        return;
    };
    let layer = app.layer(bar.id(), "bar");
    let what = (bar.id(), layer, f32::from(HEIGHT));
    slide.go(app, what, out, move |app| {
        bar.update(app, |b, cx| {
            b.gone = out;
            cx.notify();
        });
    });
}

impl Render for Menubar {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let facts = self.facts.as_ref().filter(|_| !self.gone);
        let Some(look) = facts.map(|f| &f.look) else {
            // Nothing is over a fullscreen window: it may go to the screen as
            // it is.
            return div().name("no-menubar");
        };
        let theme = cx.theme().clone();
        let layer = cx.layer("bar");
        // Two sides of one width, so the middle is the middle.
        let side = || {
            let basis = Dimension::length(0.0);
            div().h_full().style(|s| s.flex_basis = basis).grow()
        };
        div()
            .name(NAME)
            .keeps_focus()
            .layer(layer)
            .w_full()
            .h(f32::from(HEIGHT))
            .flex_row()
            .items_center()
            .bg(theme.colors().surface[0])
            .child(
                side()
                    .key("start")
                    .flex_row()
                    .child(div().key("free").w(self.start).hit_test(false))
                    .child(Element::view(&self.menus)),
            )
            .child(self.workspaces(look, &theme))
            .child(
                side()
                    .key("end")
                    .flex_row()
                    .items_center()
                    .style(|s| s.justify_content = JustifyContent::FLEX_END)
                    .child(
                        text(self.time.clone())
                            .name("clock")
                            .font_size(theme.metrics().body)
                            .font_feature(FontFeature::TNUM)
                            .text_color(theme.colors().text_primary),
                    )
                    .child(div().key("edge").w(END)),
            )
    }
}

impl Menubar {
    /// The workspaces, as dots in the middle (the shown one bright, one with
    /// a window that asks for attention as a bell), or as "3 / 32" when the
    /// dots do not fit. The layout's name has a slot of its own beside them,
    /// so its words never move the dots.
    fn workspaces(&self, look: &Look, theme: &Theme) -> Element {
        let colors = theme.colors();
        let height = f32::from(HEIGHT);
        let count = look.workspaces.len();
        let all = count as f32 * DOT_CELL;
        let fits = all <= look.width * DOTS_MOST;
        let position = look.workspaces.iter().position(|w| w.id == look.shown);
        let layout = position.and_then(|at| look.workspaces.get(at));
        let layout = match layout.map(|w| w.layout) {
            Some(Layout::Dwindle) => "Tiled",
            _ => "Floating",
        };
        let middle = div()
            .key("middle")
            .h_full()
            .w(if fits { all } else { COUNT })
            .flex_row()
            .items_center()
            .justify_center()
            .style(|s| s.flex_shrink = 0.0);
        let middle = if fits {
            let dots = look.workspaces.iter().enumerate();
            middle
                .name("dots")
                .children(dots.map(|(i, w)| self.dot(look, i, w.id, theme)))
        } else {
            middle.name("count").child(
                text(format!("{} / {count}", position.unwrap_or(0) + 1))
                    .key("count")
                    .font_size(SMALL)
                    .font_feature(FontFeature::TNUM)
                    .text_color(colors.text_secondary),
            )
        };
        let after = if fits { all } else { COUNT } + LABEL_GAP;
        middle.child(
            div()
                .key("layout-slot")
                .absolute(Rect::new(after, 0.0, LABEL, height))
                .flex_row()
                .items_center()
                .hit_test(false)
                .child(
                    text(layout)
                        .name("layout")
                        .font_size(SMALL)
                        .text_color(colors.text_tertiary),
                ),
        )
    }

    /// The dot of the workspace `id`, at `index`: a press shows it.
    fn dot(&self, look: &Look, index: usize, id: WorkspaceId, theme: &Theme) -> Element {
        let colors = theme.colors();
        let core = self.core;
        let shown = id == look.shown;
        let calls = look.attention.contains(&id);
        let name = format!("dot:{}", index + 1);
        let mark = div().size(DOT, DOT).rounded(DOT / 2.0).hit_test(false);
        let mark = if shown {
            mark.name(name).bg(colors.text_primary)
        } else if calls {
            let over = (DOT - BELL) / 2.0;
            mark.name(format!("{name}:attention")).child(
                icon("filled/bx-bell-ring")
                    .key("bell")
                    .absolute(Rect::new(over, over, BELL, BELL))
                    .text_color(colors.text_primary),
            )
        } else {
            mark.name(name).bg(colors.text_tertiary)
        };
        let label = if calls {
            format!("Workspace {}, asks for attention", index + 1)
        } else {
            format!("Workspace {}", index + 1)
        };
        div()
            .key(format!("dot-{id:?}"))
            .w(DOT_CELL)
            .h_full()
            .items_center()
            .justify_center()
            .style(|s| s.flex_shrink = 0.0)
            .semantics(move |_| Semantics::new(Role::Button).label(&*label).selected(shown))
            .on_click(move |_, cx| {
                let _ = ask(cx, core, Ask::ShowWorkspace(id));
            })
            .child(mark)
    }
}
