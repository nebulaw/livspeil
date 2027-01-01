// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The font controls (D128): a role's family shown in itself, which opens
//! a menu to search the installed families, each drawn in itself, with
//! "Livspeil default" first. The monospaced role lists only fixed-pitch
//! families. The list is found when the menu first opens, never before.

use std::cell::Cell;
use std::rc::Rc;

use livspeil_settings::{Kind, Setting, Value};
use livspeil_ui_core::{App, Element, Model, View, actions, div, text};
use livspeil_ui_theme::{FontRole, Typography};
use livspeil_ui_widgets::{
    Env, ListLook, PickerItem, Placement, Popover, Role, SearchList, Select, SemanticAction,
    Semantics, search_items,
};

use super::rows::RowCx;
use super::values::Values;

/// What the menu calls Livspeil's family for the role.
pub(super) const LIVSPEIL_DEFAULT: &str = "Livspeil default";

/// The width of a font control, and of its menu: a pop-up menu's.
const WIDTH: f32 = super::controls::MENU_WIDTH;

/// The menu's height.
const HEIGHT: f32 = 340.0;

/// The menu of families, made once and shared by the roles.
#[derive(Clone)]
pub(super) struct FontMenu {
    popover: View<Popover>,
    list: SearchList,
    env: Env,
    /// The setting the menu is open for.
    open_for: OpenFor,
}

/// The setting the menu is open for, read by its list's source.
type OpenFor = Rc<Cell<Option<&'static Setting>>>;

impl FontMenu {
    /// The menu, writing the family chosen to `values`.
    pub(super) fn make(app: &mut App, env: &Env, values: Model<Values>) -> FontMenu {
        let open_for: OpenFor = Rc::default();
        let made: Rc<Cell<Option<SearchList>>> = Rc::default();
        let shown = Rc::clone(&made);
        let popover = app.new_view(
            Popover::new(env, move |_| {
                shown.get().map_or_else(div, SearchList::element)
            })
            .label("Choose a font")
            .placement(Placement::List)
            .size(WIDTH, HEIGHT),
        );
        let fonts = env.clone();
        let list = SearchList::new(
            app,
            env,
            popover.id(),
            "font",
            {
                let open_for = Rc::clone(&open_for);
                move |query| offered(&fonts, open_for.get(), query)
            },
            {
                let open_for = Rc::clone(&open_for);
                move |item, app| {
                    let Some(setting) = open_for.get() else {
                        return;
                    };
                    let value = if &*item.label == LIVSPEIL_DEFAULT {
                        Value::Name(None)
                    } else {
                        Value::Name(Some(item.label.to_string()))
                    };
                    values.update(app, |values, cx| {
                        values.set(setting, &value);
                        cx.notify();
                    });
                    Popover::close(popover, app);
                }
            },
        );
        list.set_look(app, ListLook::Menu);
        list.set_height(app, Some(HEIGHT));
        made.set(Some(list));
        FontMenu {
            popover,
            list,
            env: env.clone(),
            open_for,
        }
    }

    /// Its view, to own with the app.
    pub(super) fn entity(&self) -> livspeil_ui_core::EntityId {
        self.popover.id()
    }

    /// Where the menu is in the window (it draws nothing until open).
    pub(super) fn element(&self) -> Element {
        Element::view(&self.popover)
    }

    /// Open the menu for `setting` at its control, as a select's list opens.
    fn open(&self, app: &mut App, setting: &'static Setting) {
        let Some(anchor) = app
            .find(&control_name(setting))
            .and_then(|c| app.visual_bounds(c))
        else {
            return;
        };
        self.open_for.set(Some(setting));
        let restore = app.focused();
        self.list.reset(app, "");
        Popover::open_at(self.popover, app, anchor, restore);
        // Typing searches at once.
        let (list, env) = (self.list, self.env.clone());
        app.after_layout(move |app| {
            if let Some(query) = app.find(&list.query_name(app)) {
                env.focus(app, query);
            }
        });
    }
}

/// What the menu offers for `query`: Livspeil's family, then the installed
/// families that fit the role, each drawn in itself.
fn offered(env: &Env, open_for: Option<&'static Setting>, query: &str) -> Vec<PickerItem> {
    let Some(setting) = open_for else {
        return Vec::new();
    };
    let monospaced = matches!(setting.kind, Kind::Family { monospaced: true });
    let default = Typography::livspeil().get(role(setting));
    let mut items = vec![
        PickerItem::new(LIVSPEIL_DEFAULT, default.name.as_str()).in_family(default.family.as_str()),
    ];
    items.extend(
        env.fonts()
            .installed_families()
            .iter()
            .filter(|f| f.monospaced || !monospaced)
            .map(|f| PickerItem::new(f.name.as_str(), "").in_family(f.name.as_str())),
    );
    search_items(&items, query)
        .into_iter()
        .filter_map(|i| items.get(i).cloned())
        .collect()
}

/// The role a font setting sets: the table its key is in (`fonts.mono`).
fn role(setting: &Setting) -> FontRole {
    FontRole::ALL
        .into_iter()
        .find(|r| setting.path.get(1) == Some(&r.key()))
        .unwrap_or_default()
}

/// The element name of `setting`'s control.
fn control_name(setting: &Setting) -> String {
    format!("font-menu:{}", setting.key)
}

/// The control of the font `setting`, now `now`: the family's name drawn
/// in it, opening the menu.
pub(super) fn control(cx: &RowCx<'_>, setting: &'static Setting, now: Option<&Value>) -> Element {
    let default = &Typography::livspeil().get(role(setting)).family;
    let (shown, family) = match now {
        Some(Value::Name(Some(family))) => (family.clone(), family.clone()),
        _ => (LIVSPEIL_DEFAULT.to_owned(), default.clone()),
    };
    let c = cx.theme.colors();
    let (click, activate) = (cx.shared.fonts.clone(), cx.shared.fonts.clone());
    let frame = Select::frame(
        cx.theme,
        WIDTH,
        text(shown.clone())
            .font_family(&family)
            .text_color(c.text_primary),
    );
    Semantics::new(Role::Button)
        .label(format!("{}: {shown}", setting.label))
        .interactive(false, &[SemanticAction::Click, SemanticAction::Focus])
        .apply(frame)
        .name(control_name(setting))
        .focusable()
        .hover(|r| r.bg(c.surface[3]))
        .focus_visual(|r| r.border_color(c.focus_ring))
        .on_click(move |_, cx| click.open(cx, setting))
        .on_action(actions::ACTIVATE, move |cx| activate.open(cx, setting))
}
