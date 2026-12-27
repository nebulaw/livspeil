// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The menus of the sample windows ([`crate::Blank`]): what the service of
//! app menus gives for a real app, without a bus.

use livspeil_app_menus::{Command, Item, ItemId, Keys, Row, Rows, Server, WindowMenus};
use livspeil_desk::MenuPlace;

/// Where the sample windows say that their menus are.
pub(crate) fn place() -> MenuPlace {
    MenuPlace::Address {
        service: "livspeil.sample".to_owned(),
        path: "/menus".to_owned(),
    }
}

const RECENT: i32 = 12;
const WRAP: i32 = 31;

/// The menus as they are now.
#[derive(Debug, Default)]
pub struct Sample {
    window: Option<u64>,
    /// One is filled as it is opened, as many apps do.
    recent: bool,
    /// One item is a switch.
    wrap: bool,
}

impl Sample {
    /// Answer what is asked of `server`, until nobody asks any more.
    pub fn serve(mut self, server: &Server) {
        while let Some(command) = server.wait() {
            self.answer(command, server);
        }
    }

    /// Answer what `server` was asked by now.
    pub fn answer_all(&mut self, server: &Server) {
        while let Some(command) = server.asked() {
            self.answer(command, server);
        }
    }

    fn answer(&mut self, command: Command, server: &Server) {
        match command {
            Command::Show(window) => self.window = window.map(|(window, _)| window),
            Command::Open(id) if id == ItemId::new(0, RECENT) => self.recent = true,
            Command::Choose(id) if id == ItemId::new(0, WRAP) => self.wrap = !self.wrap,
            Command::Open(_) | Command::Close(_) | Command::Choose(_) => return,
        }
        if let Some(window) = self.window {
            let menus = self.menus();
            server.tell(WindowMenus { window, menus });
        }
    }

    fn menus(&self) -> Vec<Row> {
        let recent = match self.recent {
            true => Rows::Known(vec![item(121, "Notes.txt"), item(122, "Letter.txt")]),
            false => Rows::Waiting,
        };
        let line = || Row::Separator;
        vec![
            menu(
                10,
                "File",
                vec![
                    keys(item(11, "New"), "n"),
                    submenu(RECENT, "Open Recent", recent),
                    line(),
                    keys(item(13, "Save"), "s"),
                    item(14, "Save As…"),
                ],
            ),
            menu(
                20,
                "Edit",
                vec![
                    keys(item(21, "Undo"), "z"),
                    off(item(22, "Redo")),
                    line(),
                    keys(item(23, "Cut"), "x"),
                    keys(item(24, "Copy"), "c"),
                    keys(item(25, "Paste"), "v"),
                ],
            ),
            menu(
                30,
                "View",
                vec![
                    ticked(item(WRAP, "Wrap Lines"), self.wrap),
                    line(),
                    keys(item(32, "Zoom In"), "plus"),
                    keys(item(33, "Zoom Out"), "minus"),
                ],
            ),
            menu(40, "Format", vec![item(41, "Font…")]),
            menu(50, "Tools", vec![item(51, "Count Words")]),
            menu(60, "Help", vec![item(61, "About the Sample")]),
        ]
    }
}

fn submenu(id: i32, label: &str, rows: Rows) -> Row {
    Row::Submenu {
        id: ItemId::new(0, id),
        label: label.to_owned(),
        enabled: true,
        rows,
    }
}

fn menu(id: i32, label: &str, rows: Vec<Row>) -> Row {
    submenu(id, label, Rows::Known(rows))
}

fn item(id: i32, label: &str) -> Row {
    Row::Item(Item {
        id: ItemId::new(0, id),
        label: label.to_owned(),
        enabled: true,
        checked: None,
        keys: None,
    })
}

fn with(mut row: Row, change: impl FnOnce(&mut Item)) -> Row {
    if let Row::Item(item) = &mut row {
        change(item);
    }
    row
}

/// With Ctrl and `key`.
fn keys(row: Row, key: &str) -> Row {
    let keys = Keys {
        ctrl: true,
        key: key.to_owned(),
        ..Keys::default()
    };
    with(row, |item| item.keys = Some(keys))
}

fn off(row: Row) -> Row {
    with(row, |item| item.enabled = false)
}

fn ticked(row: Row, on: bool) -> Row {
    with(row, |item| item.checked = Some(on))
}
