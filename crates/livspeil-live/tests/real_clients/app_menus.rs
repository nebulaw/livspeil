// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Real apps' menus in the menubar, on a session bus of the test's own: they
//! come, are filled as they are opened, and an item that is pressed does what
//! it says. Each prints how long that took.

use std::io::{BufRead, BufReader};

use livspeil_app_menus::Bus;

use super::*;

/// A session bus, gone with the test.
struct Daemon {
    child: Child,
    address: String,
}

impl Daemon {
    fn start() -> Option<Self> {
        let mut child = Command::new(find("dbus-daemon")?)
            .args(["--session", "--nofork", "--nopidfile", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut address = String::new();
        let mut out = BufReader::new(child.stdout.take()?);
        out.read_line(&mut address).ok()?;
        let address = address.trim().to_owned();
        Some(Self { child, address })
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// An app and the desktop that shows its menus.
pub(super) struct Shown {
    name: &'static str,
    pub(super) fx: Fx,
    run: Run,
    _app: Spawned,
    _bus: Daemon,
}

impl Shown {
    /// `program` with a home of its own, or `None` (said) if something needed
    /// is not here.
    pub(super) fn start(
        name: &'static str,
        program: &str,
        args: &[&str],
        home: &Path,
    ) -> Option<Self> {
        let (Some(path), Some(bus)) = (find(program), Daemon::start()) else {
            eprintln!("SKIPPING: {program} or dbus-daemon is not installed");
            return None;
        };
        let Some(mut fx) = Fx::new_with_scale(false, 1.0) else {
            eprintln!("SKIPPING: no GPU that imports DMA-BUFs");
            return None;
        };
        let service = livspeil_app_menus::start(Bus::At(bus.address.clone()), || {});
        fx.m.shell
            .set_app_menus(&mut fx.h.app, service.expect("a thread"));
        // The registrar is there before an app looks for it.
        std::thread::sleep(Duration::from_millis(200));
        let socket = fx.nested.socket_name().expect("listening").to_owned();
        let log = home.join("wire.log");
        let home = home.display().to_string();
        let extra = [
            ("MOZ_ENABLE_WAYLAND", "1"),
            ("HOME", home.as_str()),
            ("DBUS_SESSION_BUS_ADDRESS", bus.address.as_str()),
        ];
        let limit = Duration::from_secs(60);
        let app = Spawned::start(&path, args, &socket, &extra, None, &log, limit);
        Some(Self {
            name,
            fx,
            run: Run::default(),
            _app: app.expect("the app"),
            _bus: bus,
        })
    }

    /// Draw until `there` is something, and say how long that took.
    pub(super) fn until<T>(&mut self, what: &str, there: impl Fn(&Self) -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(found) = there(self) {
                println!("{}: {what} after {:?}", self.name, start.elapsed());
                return found;
            }
            let late = start.elapsed() > Duration::from_secs(20);
            assert!(!late, "{}: no {what}; {:?}", self.name, self.windows());
            self.fx.m.shell.hear_app_menus(&mut self.fx.h.app);
            self.fx.frame(&mut self.run);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// The window whose title is `name` has the focus.
    pub(super) fn focus(&mut self, name: &str) {
        let live = self.fx.m.live;
        live.update(&mut self.fx.h.app, |l, cx| {
            let named = l.desktop().stack().find(|w| w.title() == name);
            let window = named.expect("the window").id();
            l.command(livspeil_desk::Command::Focus(window))
                .expect("done");
            cx.notify();
        });
    }

    /// Draw for `time`.
    pub(super) fn for_a_while(&mut self, time: Duration) {
        let start = Instant::now();
        while start.elapsed() < time {
            self.fx.frame(&mut self.run);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub(super) fn windows(&self) -> Vec<String> {
        let desktop = self.fx.m.live.read(&self.fx.h.app).desktop();
        desktop.stack().map(|s| s.title().to_owned()).collect()
    }

    /// Where the element `name` is seen.
    fn at(&self, name: &str) -> Option<livspeil_ui_layout::Point> {
        let app = &self.fx.h.app;
        Some(app.visual_bounds(app.find(name)?)?.center())
    }

    fn press(&mut self, name: &str) {
        // One that fades out is not the one that opens.
        self.fx.h.advance(Duration::from_millis(300));
        let at = self.until(name, |s| s.at(name));
        self.fx.h.click(at.x, at.y);
        self.fx.step();
    }

    /// Choose `item` of the menu `title` with the pointer.
    fn choose(&mut self, title: &str, item: &str) {
        self.press(&format!("menubar:{title}"));
        self.press(&format!("menuitem:{item}"));
    }
}

/// VS Code: matched by its process, and empty until it is opened. "Auto Save"
/// acts on the window that has the keyboard, so the menu must not take it. (An
/// item with a shortcut does what the keys do where the cursor is, which may be
/// something else: Ctrl+N in its chat.)
#[test]
#[ignore = "runs a real app; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn code_does_what_is_chosen_in_the_menubar() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("dir");
    let user = dir.path().join("user/User");
    std::fs::create_dir_all(&user).expect("profile");
    let settings = r#"{"telemetry.telemetryLevel": "off", "update.mode": "none",
        "workbench.startupEditor": "none", "extensions.autoCheckUpdates": false,
        "workbench.enableExperiments": false, "window.titleBarStyle": "native"}"#;
    std::fs::write(user.join("settings.json"), settings).expect("settings");
    let user = format!("--user-data-dir={}/user", dir.path().display());
    let extensions = format!("--extensions-dir={}/ext", dir.path().display());
    let args = [
        user.as_str(),
        extensions.as_str(),
        "--disable-extensions",
        "--disable-workspace-trust",
        "--skip-welcome",
        "--new-window",
        "--ozone-platform=wayland",
    ];
    let program = "/usr/share/code/code";
    let Some(mut code) = Shown::start("code", program, &args, dir.path()) else {
        return;
    };
    code.until("its window", |s| s.windows().first().cloned());
    code.choose("File", "Auto Save");
    code.press("menubar:File");
    code.until("the tick at Auto Save", |s| {
        let app = &s.fx.h.app;
        let item = app.semantic_node(app.find("menuitem:Auto Save")?);
        format!("{item:?}")
            .contains("checked: Some(On)")
            .then_some(())
    });
    code.fx.h.key("escape");
    // One level further.
    code.press("menubar:View");
    let at = code.until("Appearance", |s| s.at("menuitem:Appearance"));
    code.fx.h.pointer_move(at.x, at.y);
    code.until("what is in Appearance", |s| s.at("menuitem:Full Screen"));
    code.fx.h.key("escape");
    code.fx.h.key("escape");
    code.choose("File", "New Window");
    code.until("a second window", |s| {
        (s.windows().len() == 2).then_some(())
    });
    code.choose("File", "Close Window");
    code.until("one window", |s| (s.windows().len() == 1).then_some(()));
    code.until("the menus of the one left", |s| s.at("menubar:File"));
}

/// Firefox: it says where its menus are, once its two settings are on.
#[test]
#[ignore = "runs a real browser; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn firefox_does_what_is_chosen_in_the_menubar() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("dir");
    let page = firefox_probe_page(dir.path());
    let settings = "user_pref(\"widget.gtk.global-menu.enabled\", true);\n\
        user_pref(\"widget.gtk.global-menu.wayland.enabled\", true);\n";
    std::fs::write(dir.path().join("user.js"), settings).expect("settings");
    let args = firefox_args(dir.path(), &page);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let Some(mut firefox) = Shown::start("firefox", "firefox", &args, dir.path()) else {
        return;
    };
    firefox.until("its window", |s| s.windows().first().cloned());
    firefox.choose("File", "New Window");
    firefox.until("a second window", |s| {
        (s.windows().len() == 2).then_some(())
    });
    firefox.press("menubar:View");
    let at = firefox.until("Zoom", |s| s.at("menuitem:Zoom"));
    firefox.fx.h.pointer_move(at.x, at.y);
    firefox.until("what is in Zoom", |s| s.at("menuitem:Zoom In"));
    firefox.fx.h.key("escape");
    firefox.fx.h.key("escape");
    firefox.choose("File", "Close Window");
    firefox.until("one window", |s| (s.windows().len() == 1).then_some(()));
}

/// A Qt program given by `LIVSPEIL_PROBE_QT`, with a File menu.
#[test]
#[ignore = "runs a real app; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn a_qt_apps_menus_come() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(program) = std::env::var("LIVSPEIL_PROBE_QT") else {
        eprintln!("SKIPPING: LIVSPEIL_PROBE_QT names no program");
        return;
    };
    let dir = tempfile::tempdir().expect("dir");
    let args = ["-platform", "wayland"];
    let Some(mut qt) = Shown::start("qt", &program, &args, dir.path()) else {
        return;
    };
    qt.press("menubar:File");
    qt.until("what is in it", |s| s.at("menu-level-0"));
}
