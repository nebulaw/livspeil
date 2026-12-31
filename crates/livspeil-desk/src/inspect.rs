// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the desktop model reports to the Debug mode (A28): the output and
//! its area, each workspace with its layout and windows (place, size,
//! state, layer, owner), the focus and the remembered places.

use livspeil_inspect::{Inspect, Inspector, Subject};

use crate::{Desktop, MenuPlace, Rect, Surface, WindowState};

/// A rectangle as `x,y w×h`.
fn rect(r: Rect) -> String {
    format!("{:.0},{:.0} {:.0}x{:.0}", r.x, r.y, r.width, r.height)
}

fn state(s: &Surface) -> &'static str {
    match s.state() {
        _ if s.is_fullscreen() => "fullscreen",
        WindowState::Tiled => "tiled",
        WindowState::Floating => "floating",
        _ => "filled",
    }
}

impl Inspect for Desktop {
    fn inspect(&self, out: &mut Inspector<'_>) {
        out.row("output", rect(self.output()))
            .row("area", rect(self.area()))
            .row(
                "focus",
                self.focus()
                    .map_or_else(|| "none".to_owned(), |f| f.to_string()),
            )
            .row("remembered places", self.places().len());
        let shown = self.shown_workspace();
        for (i, workspace) in self.workspaces().iter().enumerate() {
            let value = format!(
                "{:?}{}",
                workspace.layout(),
                if i == shown { ", shown" } else { "" }
            );
            out.section(
                &format!("workspace {}", i + 1),
                value,
                Some(Subject::Workspace(u64::from(workspace.id().0))),
                |out| {
                    for s in self.stack_on(i) {
                        inspect_surface(s, out);
                    }
                },
            );
        }
    }
}

fn place(menu: &MenuPlace) -> String {
    match menu {
        MenuPlace::Address { service, path } => format!("{service} {path}"),
        MenuPlace::Process(pid) => format!("registered by process {pid}"),
        MenuPlace::X11 { window, .. } => format!("registered for X11 window {window}"),
    }
}

fn inspect_surface(s: &Surface, out: &mut Inspector<'_>) {
    let name = if s.app_id().is_empty() {
        s.title()
    } else {
        s.app_id()
    };
    out.section(
        &s.id().to_string(),
        name,
        Some(Subject::Surface(s.id().bits())),
        |out| {
            out.row("title", s.title())
                .row("app id", s.app_id())
                .row("role", format!("{:?}", s.role()))
                .row("state", state(s))
                .row("place", rect(s.rect()))
                .row("floating place", rect(s.floated()))
                .row("layer", format!("{:?}", s.layer()))
                .row("client", s.owner());
            if let Some(menu) = s.menu() {
                out.row("menus", place(menu));
            }
            if s.wants_attention() {
                out.row("attention", "wanted");
            }
            if s.is_minimized() {
                out.row("minimized", "put away");
            }
            if s.is_closing() {
                out.row("closing", "asked");
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use livspeil_inspect::{Inspection, Subject};

    use crate::{Desktop, Launch, Rect, Reply, Request, Size};

    #[test]
    fn the_desktop_reports_its_workspaces_and_windows() {
        let mut desktop = Desktop::new(Rect::new(0.0, 0.0, 1200.0, 800.0));
        let client = desktop.connect(Launch::User).unwrap();
        let Ok(Reply::Opened(id)) = desktop.request(
            client,
            Request::OpenWindow {
                title: "Notes\n".into(),
                app_id: "org.example.notes".into(),
                size: Size::new(400.0, 300.0),
                style: crate::WindowStyle::Framed,
            },
        ) else {
            panic!("the window did not open");
        };
        let inspection = Inspection::of(&desktop);
        let about: Vec<(String, String)> = inspection
            .about(Subject::Surface(id.bits()))
            .map(|r| (r.label.clone(), r.value.clone()))
            .collect();
        assert_eq!(about[0].1, "org.example.notes");
        // Desk cleans client text where it enters; none reaches a row raw.
        assert!(
            about
                .iter()
                .any(|(l, v)| l == "title" && v.starts_with("Notes") && !v.contains('\n'))
        );
        assert!(about.iter().any(|(l, _)| l == "place"));
        assert!(
            inspection
                .rows()
                .iter()
                .any(|r| r.label == "workspace 1" && r.value.ends_with("shown"))
        );
    }
}
