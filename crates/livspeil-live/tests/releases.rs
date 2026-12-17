// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The release offer (D93, spec slice R1): Live run from an installed
//! release offers a newer one in a sticky toast. Headless, with a release
//! store in a temporary folder (never the owner's). Case ids are those of
//! `docs/test-plan.md`, section R.

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use livspeil_desk::{Launch, Rect};
use livspeil_live::releases::{self, ReleaseMonitor, Restart};
use livspeil_live::{Blank, Live, Mounted, mount};
use livspeil_release::{Manifest, Store};
use livspeil_ui_core::{App, TestHost};
use livspeil_ui_layout::Size as ViewSize;
use livspeil_ui_paint::{FontSystem as PaintFonts, PaintBridge};
use livspeil_ui_text::FontSystem;
use livspeil_ui_widgets::Env;

const OLD: &str = "20261205-1000-aaaaaaaa";
const NEW: &str = "20261205-1100-bbbbbbbb";
const NOW: &str = "2026-12-18T09:00:00Z";

struct Fx {
    h: TestHost,
    m: Mounted,
    _bridge: PaintBridge,
}

fn fx() -> Fx {
    let bridge = PaintBridge::new(PaintFonts::test());
    let mut app = App::new();
    app.set_text_measurer(bridge.text.measurer());
    let env = Env::new(&mut app, FontSystem::test());
    let mut live = Live::new(Rect::new(0.0, 0.0, 1000.0, 700.0));
    live.launch(Launch::User, Box::new(Blank::new("Window 1")))
        .unwrap();
    let m = mount(&mut app, &env, live, 0.0);
    let mut h = TestHost::new(app, ViewSize::new(1000.0, 700.0));
    h.run_until_idle(1000);
    Fx {
        h,
        m,
        _bridge: bridge,
    }
}

/// A release `id` in the store at `root`, with `changes`.
fn release(root: &Path, id: &str, date: &str, changes: &[&str]) {
    let dir = root.join("releases").join(id);
    fs::create_dir_all(dir.join("bin")).unwrap();
    let manifest = Manifest {
        id: id.into(),
        commit: id.rsplit('-').next().unwrap().into(),
        version: None,
        name: None,
        candidate: None,
        source: None,
        tag: None,
        date: date.into(),
        previous: None,
        dirty: false,
        changes: changes.iter().map(|s| (*s).to_owned()).collect(),
    };
    fs::write(dir.join("manifest.toml"), manifest.to_toml()).unwrap();
    fs::write(dir.join("bin/livspeil-live"), "a release's program").unwrap();
}

/// A store with OLD current and running, and NEW installed after it.
fn store() -> (tempfile::TempDir, Rc<RefCell<ReleaseMonitor>>) {
    let root = tempfile::tempdir().unwrap();
    release(root.path(), OLD, "2026-12-05T10:00:00+04:00", &[]);
    release(
        root.path(),
        NEW,
        "2026-12-05T11:00:00+04:00",
        &["live: the launcher", "floor: XWayland"],
    );
    std::os::unix::fs::symlink(
        root.path().join("releases").join(OLD),
        root.path().join("current"),
    )
    .unwrap();
    let exe = root
        .path()
        .join("releases")
        .join(OLD)
        .join("bin/livspeil-live");
    let monitor = ReleaseMonitor::for_executable(&exe).expect("a release");
    (root, Rc::new(RefCell::new(monitor)))
}

fn current(root: &Path) -> PathBuf {
    fs::read_link(root.join("current")).unwrap()
}

/// Click the toast button named `name`.
fn click(fx: &mut Fx, name: &str) {
    let id =
        fx.h.app
            .find(name)
            .unwrap_or_else(|| panic!("{name} shown"));
    let b = fx.h.app.visual_bounds(id).expect("laid out");
    fx.h.click(b.x + b.width / 2.0, b.y + b.height / 2.0);
    fx.h.run_until_idle(1000);
}

fn restart_counter() -> (Rc<Cell<u32>>, Restart) {
    let restarts = Rc::new(Cell::new(0));
    let r = restarts.clone();
    (restarts, Rc::new(move |_app: &mut App| r.set(r.get() + 1)))
}

#[test]
fn r01_a_newer_release_is_offered_once_and_later_makes_it_current() {
    let mut fx = fx();
    let (root, monitor) = store();
    let (restarts, restart) = restart_counter();
    releases::check(&mut fx.h.app, fx.m.toasts, &monitor, false, &restart);
    fx.h.run_until_idle(1000);
    let toasts = fx.m.toasts.read(&fx.h.app).active();
    assert_eq!(toasts.len(), 1, "offered");
    assert!(fx.h.app.find("toast-action:1").is_some(), "Restart now");
    // Later: current for the next start, no restart, not offered again.
    click(&mut fx, "toast-action-2:1");
    assert!(current(root.path()).ends_with(NEW));
    assert_eq!(restarts.get(), 0);
    releases::check(&mut fx.h.app, fx.m.toasts, &monitor, false, &restart);
    fx.h.run_until_idle(1000);
    assert!(
        fx.m.toasts.read(&fx.h.app).active().is_empty(),
        "asked once"
    );
}

#[test]
fn r02_restart_now_makes_it_current_and_restarts() {
    let mut fx = fx();
    let (root, monitor) = store();
    let (restarts, restart) = restart_counter();
    releases::check(&mut fx.h.app, fx.m.toasts, &monitor, true, &restart);
    fx.h.run_until_idle(1000);
    click(&mut fx, "toast-action:1");
    assert!(current(root.path()).ends_with(NEW));
    assert_eq!(restarts.get(), 1);
    assert!(
        monitor
            .borrow()
            .current_live()
            .ends_with("current/bin/livspeil-live"),
        "the restart runs the current release"
    );
}

#[test]
fn r04_a_release_rejected_while_its_offer_shows_is_not_made_current() {
    let mut fx = fx();
    let (root, monitor) = store();
    let (restarts, restart) = restart_counter();
    releases::check(&mut fx.h.app, fx.m.toasts, &monitor, false, &restart);
    fx.h.run_until_idle(1000);
    // `livspeil release reject`, run in a terminal meanwhile.
    Store::new(root.path())
        .reject(NEW, "feh flickers".parse().unwrap(), None, NOW)
        .unwrap();
    click(&mut fx, "toast-action:1");
    assert!(current(root.path()).ends_with(OLD), "still the old one");
    assert_eq!(restarts.get(), 0);
    assert_eq!(
        fx.m.toasts.read(&fx.h.app).active().len(),
        1,
        "the owner is told why"
    );
}

#[test]
fn r05_a_rejected_release_is_not_offered() {
    let mut fx = fx();
    let (root, monitor) = store();
    let (_, restart) = restart_counter();
    Store::new(root.path())
        .reject(NEW, "feh flickers".parse().unwrap(), None, NOW)
        .unwrap();
    releases::check(&mut fx.h.app, fx.m.toasts, &monitor, false, &restart);
    fx.h.run_until_idle(1000);
    assert!(fx.m.toasts.read(&fx.h.app).active().is_empty());
}

#[test]
fn r03_run_from_the_development_tree_nothing_is_offered() {
    // This test program is a cargo build, not part of any release.
    let exe = std::env::current_exe().unwrap();
    assert!(ReleaseMonitor::for_executable(&exe).is_none());
}
