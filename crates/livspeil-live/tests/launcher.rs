// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The app launcher driven through Live's window, headless (plan section
//! K). Case ids are those of `docs/test-plan.md`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use livspeil_apps::{AppEntry, Catalog, Installed, parse};
use livspeil_desk::{Command, Launch, Rect, Request, Size, SurfaceId};
use livspeil_live::{Blank, Builtin, Client, ClientEvent, Home, Live, MOD, Mounted, Outbox, mount};
use livspeil_shell::Recents;
use livspeil_ui_core::{
    App, Element, ElementId, EntityId, KeyEvent, Phase, Render, TestHost, View, ViewContext, div,
};
use livspeil_ui_layout::Size as ViewSize;
use livspeil_ui_paint::{FontSystem as PaintFonts, PaintBridge};
use livspeil_ui_text::FontSystem;
use livspeil_ui_theme::{MotionConfig, Theme};
use livspeil_ui_widgets::Env;

const W: f32 = 1200.0;
const H: f32 = 800.0;

/// The apps of the tests, from desktop entries as they are written.
fn apps() -> Vec<AppEntry> {
    let entries = [
        (
            "alacritty.desktop",
            "Name=Alacritty\nGenericName=Terminal\nExec=alacritty\n\
             Categories=System;TerminalEmulator;\n",
        ),
        (
            "firefox.desktop",
            "Name=Firefox\nGenericName=Web Browser\nKeywords=internet;www;\n\
             Exec=firefox --new-window %u\nCategories=Network;WebBrowser;\n",
        ),
        (
            "foot.desktop",
            "Name=Foot\nGenericName=Terminal\nExec=foot\n\
             Categories=System;TerminalEmulator;\n",
        ),
        (
            "htop.desktop",
            "Name=htop\nGenericName=Process Viewer\nExec=htop\nTerminal=true\n\
             Categories=System;Monitor;\n",
        ),
    ];
    entries
        .iter()
        .map(|(id, body)| parse(id, &format!("[Desktop Entry]\nType=Application\n{body}")).unwrap())
        .collect()
}

/// A client with one window, "Keys", that writes down the keys it gets.
struct KeyLog(Rc<RefCell<Vec<String>>>);

impl Client for KeyLog {
    fn start(&mut self, out: &mut Outbox) {
        out.send(Request::OpenWindow {
            title: "Keys".into(),
            app_id: "test.keys".into(),
            size: Size::new(400.0, 300.0),
            style: livspeil_desk::WindowStyle::Framed,
        });
    }

    fn event(&mut self, _: ClientEvent, _: &mut Outbox) {}

    fn content(&mut self, _: SurfaceId, _: &Theme) -> Element {
        div()
    }

    fn key(&mut self, _: SurfaceId, key: &KeyEvent) -> bool {
        if key.pressed {
            self.0.borrow_mut().push(format!("{:?}", key.key));
        }
        true
    }
}

/// What the launch hook does in a test.
#[derive(Clone, Copy, PartialEq)]
enum Hook {
    /// There is none (augmented Live).
    None,
    /// It records the command and succeeds.
    Records,
    /// It fails.
    Fails,
}

struct Fx {
    h: TestHost,
    m: Mounted,
    /// The commands the hook was given.
    launched: Rc<RefCell<Vec<Vec<String>>>>,
    /// The keys the "Keys" window got.
    keys: Rc<RefCell<Vec<String>>>,
    _bridge: PaintBridge,
}

/// The desktop with the window "Keys" focused above a blank "Other", the
/// test apps, `recent` as the recents, and `hook`.
fn fx(hook: Hook, recent: &[&str]) -> Fx {
    fx_with(hook, recent, MotionConfig::default())
}

fn fx_with(hook: Hook, recent: &[&str], motion: MotionConfig) -> Fx {
    let bridge = PaintBridge::new(PaintFonts::test());
    let mut app = App::new();
    app.set_text_measurer(bridge.text.measurer());
    app.set_motion(motion);
    let env = Env::new(&mut app, FontSystem::test());
    let keys = Rc::new(RefCell::new(Vec::new()));
    let mut live = Live::new(Rect::new(0.0, 0.0, W, H));
    live.launch(Launch::User, Box::new(Blank::new("Other")))
        .unwrap();
    live.launch(Launch::User, Box::new(KeyLog(keys.clone())))
        .unwrap();
    let m = mount(&mut app, &env, live, 0.0);
    m.set_apps(&mut app, Catalog::fixed(apps()));
    m.shell.set_recents(
        &app,
        Recents::new(recent.iter().map(|s| (*s).to_owned()).collect()),
    );
    let launched = Rc::new(RefCell::new(Vec::new()));
    let log = launched.clone();
    m.live.update(&mut app, |l, _| match hook {
        Hook::None => {}
        Hook::Records => l.start_apps_with(move |argv| {
            log.borrow_mut().push(argv.to_vec());
            Ok(())
        }),
        Hook::Fails => l.start_apps_with(|_| {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "No such file or directory",
            ))
        }),
    });
    let mut h = TestHost::new(app, ViewSize::new(W, H));
    h.run_until_idle(1000);
    let mut f = Fx {
        h,
        m,
        launched,
        keys,
        _bridge: bridge,
    };
    // "Other" bottom left, out of the launcher's way; "Keys" focused.
    let other = f.id("Other");
    f.command(Command::Place {
        surface: other,
        rect: Rect::new(20.0, 600.0, 300.0, 180.0),
    });
    let keys = f.id("Keys");
    f.command(Command::Focus(keys));
    f
}

impl Fx {
    fn id(&self, title: &str) -> SurfaceId {
        self.m
            .live
            .read(&self.h.app)
            .desktop()
            .stack()
            .find(|s| s.title() == title)
            .map(|s| s.id())
            .unwrap_or_else(|| panic!("no window {title}"))
    }

    fn command(&mut self, command: Command) {
        let live = self.m.live;
        live.update(&mut self.h.app, |l, cx| {
            cx.notify();
            l.command(command).unwrap();
        });
        self.settle();
    }

    fn focus(&self) -> Option<SurfaceId> {
        self.m.live.read(&self.h.app).desktop().focus()
    }

    fn settle(&mut self) {
        self.h.run_until_idle(2000);
    }

    /// The desktop modifier with `keys`.
    fn chord(&mut self, keys: &str) {
        self.h.key(&format!("{MOD}-{keys}"));
        self.settle();
    }

    fn key(&mut self, key: &str) {
        self.h.key(key);
        self.settle();
    }

    fn type_text(&mut self, text: &str) {
        self.h.type_text(text);
        self.settle();
    }

    /// `key`, then a few frames: less than a notice stays.
    fn key_briefly(&mut self, key: &str) {
        self.h.key(key);
        for _ in 0..30 {
            self.h.step();
        }
    }

    /// Whether it is open, on which the core and the shell agree.
    fn open(&self) -> bool {
        let shown = self.m.shell.shows_launcher(&self.h.app);
        let said = self.m.live.read(&self.h.app).launcher_is_open();
        assert_eq!(shown, said, "the shell shows what the core says");
        shown
    }

    fn find(&self, name: &str) -> Option<ElementId> {
        self.h.app.find(name)
    }

    fn shows(&self, name: &str) -> bool {
        self.find(name).is_some()
    }

    /// The names of the rows, top to bottom.
    fn rows(&self) -> Vec<String> {
        let mut rows: Vec<(f32, String)> = ["Alacritty", "Firefox", "Foot", "htop"]
            .iter()
            .filter_map(|n| {
                let id = self.find(&format!("launcher:{n}"))?;
                Some((self.h.app.visual_bounds(id)?.y, (*n).to_owned()))
            })
            .collect();
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        rows.into_iter().map(|(_, n)| n).collect()
    }

    /// The name of the focused element.
    fn focused_name(&self) -> Option<String> {
        self.h
            .app
            .focused()
            .and_then(|f| self.h.app.label(f))
            .map(|l| l.to_string())
    }

    fn says(&self, words: &str) -> bool {
        self.h
            .app
            .dump_scene(self.h.scene().unwrap())
            .contains(words)
    }
}

#[test]
fn k01_mod_space_opens_it_over_the_desktop_with_recent_apps_first() {
    let mut f = fx(Hook::Records, &["htop.desktop", "foot.desktop"]);
    assert!(!f.open());
    f.chord("space");
    assert!(f.open());
    assert_eq!(f.focused_name().as_deref(), Some("launcher-query"));
    assert_eq!(f.rows(), ["htop", "Foot", "Alacritty", "Firefox"]);
    // It floats centred near the top, above the windows.
    let panel = f.h.app.visual_bounds(f.find("dialog").unwrap()).unwrap();
    assert!((panel.center().x - W / 2.0).abs() < 1.0, "{panel:?}");
    assert!((panel.y - H * 0.24).abs() < 1.0, "{panel:?}");
    // No title drawn, no dimming scrim, and no note: apps can start.
    assert!(!f.shows("dialog-title"));
    assert!(!f.shows("launcher-note"));
    // Opening it does not move the desktop's focus.
    assert_eq!(f.focus(), Some(f.id("Keys")));
}

#[test]
fn k02_typing_filters_at_once() {
    let mut f = fx(Hook::Records, &[]);
    f.chord("space");
    f.type_text("term");
    assert_eq!(f.rows(), ["Alacritty", "Foot"]);
    f.type_text("inal");
    assert_eq!(f.rows(), ["Alacritty", "Foot"]);
    for _ in "terminal".chars() {
        f.key("backspace");
    }
    assert_eq!(f.rows().len(), 4);
    f.type_text("fx");
    assert_eq!(f.rows(), ["Firefox"]);
    f.type_text("zz");
    assert!(f.rows().is_empty());
    assert!(f.shows("launcher-none"));
    assert!(f.says("No app matches"));
    // Enter with nothing to choose keeps it open and starts nothing.
    f.key("enter");
    assert!(f.open());
    assert!(f.launched.borrow().is_empty());
}

#[test]
fn k03_arrows_and_enter_launch_the_selected_app() {
    let mut f = fx(Hook::Records, &[]);
    f.chord("space");
    assert_eq!(f.rows(), ["Alacritty", "Firefox", "Foot", "htop"]);
    // The demo's sample window, Blank, is second.
    f.key("down");
    f.key("down");
    f.key("down");
    f.key("up");
    f.key("enter");
    assert!(!f.open());
    // Field codes are gone.
    assert_eq!(
        *f.launched.borrow(),
        [vec!["firefox".to_owned(), "--new-window".to_owned()]]
    );
    assert_eq!(f.m.shell.recents(&f.h.app), ["firefox.desktop"]);
    // The app launched last comes first next time.
    f.chord("space");
    assert_eq!(f.rows()[0], "Firefox");
    // A terminal app runs in Alacritty.
    f.type_text("htop");
    f.key("enter");
    assert_eq!(
        f.launched.borrow()[1],
        ["alacritty", "-e", "htop"].map(str::to_owned)
    );
    assert_eq!(
        f.m.shell.recents(&f.h.app),
        ["htop.desktop", "firefox.desktop"]
    );
}

#[test]
fn k04_escape_closes_and_the_keyboard_goes_back() {
    let mut f = fx(Hook::Records, &[]);
    let before = f.h.app.focused();
    assert!(before.is_some());
    f.chord("space");
    f.type_text("fire");
    f.key("down");
    f.key("escape");
    assert!(!f.open());
    assert!(f.launched.borrow().is_empty());
    assert_eq!(f.h.app.focused(), before);
    assert_eq!(f.focus(), Some(f.id("Keys")));
    // The window had none of the launcher's keys; it has the next one.
    assert!(f.keys.borrow().is_empty(), "{:?}", f.keys.borrow());
    f.key("x");
    assert_eq!(*f.keys.borrow(), ["Char('x')"]);
    // Opening again starts over, with an empty query.
    f.chord("space");
    assert_eq!(f.rows().len(), 4);
}

#[test]
fn k05_mod_space_again_or_a_press_outside_closes_it() {
    let mut f = fx(Hook::Records, &[]);
    f.chord("space");
    f.chord("space");
    assert!(!f.open());
    assert_eq!(f.focused_name().as_deref(), Some("desktop"));
    // A press outside, on the window "Other": it closes, and the press
    // does not reach the window.
    f.chord("space");
    assert!(f.open());
    f.h.click(170.0, 700.0);
    f.settle();
    assert!(!f.open());
    assert_eq!(f.focus(), Some(f.id("Keys")));
    assert!(f.launched.borrow().is_empty());
    // Desktop keys work again.
    f.chord("f");
    let keys = f.id("Keys");
    let filled =
        f.m.live
            .read(&f.h.app)
            .desktop()
            .surface(keys)
            .unwrap()
            .is_filled();
    assert!(filled);
}

#[test]
fn k06_without_a_hook_it_lists_apps_and_launches_nothing() {
    let mut f = fx(Hook::None, &[]);
    f.chord("space");
    assert_eq!(f.rows(), ["Alacritty", "Firefox", "Foot", "htop"]);
    assert!(f.shows("launcher-note"));
    assert!(f.says("Installed apps start only in nested Live"));
    f.key_briefly("enter");
    assert!(!f.open());
    assert!(f.m.shell.recents(&f.h.app).is_empty());
    assert!(f.says("Installed apps start only in nested Live (make nested)"));
    let windows = f.m.live.read(&f.h.app).desktop().stack().count();
    assert_eq!(windows, 2);
}

#[test]
fn k07_an_app_that_cannot_start_is_told() {
    let mut f = fx(Hook::Fails, &[]);
    f.chord("space");
    f.type_text("foot");
    f.key_briefly("enter");
    assert!(!f.open());
    assert!(f.says("App not started"));
    assert!(f.says("Foot: No such file or directory"));
    assert!(f.m.shell.recents(&f.h.app).is_empty());
}

/// The scale and opacity of the launcher's panel on each frame until it
/// is gone or settled.
fn samples(f: &mut Fx) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    for _ in 0..60 {
        f.h.step();
        let Some(panel) = f.find("dialog") else {
            break;
        };
        let (Some(s), Some(o)) = (f.h.app.scale_of(panel), f.h.app.opacity_of(panel)) else {
            break;
        };
        out.push((s, o));
        if !f.h.app.needs_frame() {
            break;
        }
    }
    out
}

#[test]
fn k08_it_fades_and_grows_in_without_overshoot_and_leaves_faster() {
    let mut f = fx(Hook::Records, &[]);
    f.h.key(&format!("{MOD}-space"));
    let open = samples(&mut f);
    assert!(open.len() > 3, "{open:?}");
    assert!(open[0].0 < 1.0 && open[0].1 < 1.0, "{open:?}");
    for w in open.windows(2) {
        assert!(
            w[1].0 >= w[0].0 - 1e-4 && w[1].1 >= w[0].1 - 1e-4,
            "{open:?}"
        );
    }
    assert!(
        open.iter()
            .all(|&(s, o)| s <= 1.0 + 1e-4 && o <= 1.0 + 1e-4)
    );
    let (s, o) = *open.last().unwrap();
    assert!((s - 1.0).abs() < 1e-3 && (o - 1.0).abs() < 1e-3, "{open:?}");
    f.settle();
    // Closing: gone within the overlay's leave time, faster than opening.
    f.h.key("escape");
    let close = samples(&mut f);
    assert!(close.iter().all(|&(s, _)| s <= 1.0 + 1e-4), "{close:?}");
    for w in close.windows(2) {
        assert!(w[1].1 <= w[0].1 + 1e-4, "{close:?}");
    }
    f.h.advance(Duration::from_millis(300));
    assert!(f.find("dialog").is_none());
    let faded = close
        .iter()
        .position(|&(_, o)| o < 0.02)
        .unwrap_or(close.len());
    let shown = open
        .iter()
        .position(|&(_, o)| o > 0.98)
        .unwrap_or(open.len());
    assert!(faded < shown, "close {close:?}\nopen {open:?}");
}

#[test]
fn k09_keys_do_not_wait_for_the_opening() {
    let mut f = fx(Hook::Records, &[]);
    f.h.key(&format!("{MOD}-space"));
    // One frame: the panel is still fading in.
    f.h.step();
    f.h.step();
    let panel = f.find("dialog").unwrap();
    assert!(f.h.app.opacity_of(panel).unwrap() < 1.0);
    f.h.type_text("htop");
    f.h.key("enter");
    // It is asked for with the next picture.
    f.h.step();
    assert_eq!(
        *f.launched.borrow(),
        [["alacritty", "-e", "htop"].map(str::to_owned).to_vec()]
    );
}

#[test]
fn k09_under_reduce_motion_it_only_fades() {
    let motion = MotionConfig {
        reduce_motion: true,
        ..MotionConfig::default()
    };
    let mut f = fx_with(Hook::Records, &[], motion);
    f.h.key(&format!("{MOD}-space"));
    let open = samples(&mut f);
    // Seen only at its full size (the first frame, at opacity 0, is not
    // seen).
    let seen: Vec<_> = open.iter().filter(|&&(_, o)| o > 0.0).collect();
    assert!(seen.len() > 2, "{open:?}");
    assert!(
        seen.iter().all(|&&(s, _)| (s - 1.0).abs() < 1e-4),
        "{open:?}"
    );
    assert!(seen[0].1 < 1.0, "{open:?}");
}

/// Rest on the arrange button of the window "Keys" until its menu opens.
fn hover_menu(f: &mut Fx) {
    let window = f.find("window:Keys").expect("the window");
    let button = window.child("buttons").child("Arrange");
    let c = f.h.app.visual_bounds(button).expect("laid out").center();
    f.h.pointer_move(c.x, c.y);
    f.h.advance(Duration::from_millis(800));
    assert!(f.shows("menuitem:Left half"));
}

/// A menu that only the pointer resting somewhere opened leaves the keyboard
/// with the app: typing goes on in it, and the menu goes.
#[test]
fn k27_a_menu_opened_by_resting_does_not_take_the_typing() {
    let mut f = fx(Hook::Records, &[]);
    hover_menu(&mut f);
    f.key("x");
    assert_eq!(*f.keys.borrow(), ["Char('x')"]);
    assert!(!f.shows("menuitem:Left half"));
    // Escape is for the menu.
    let window = f.find("window:Keys").unwrap();
    let away = f.h.app.visual_bounds(window).unwrap().center();
    f.h.pointer_move(away.x, away.y);
    f.settle();
    hover_menu(&mut f);
    f.key("escape");
    assert_eq!(f.keys.borrow().len(), 1, "{:?}", f.keys.borrow());
    assert!(!f.shows("menuitem:Left half"));
}

/// Desktop keys act while the launcher is open, which closes; the key that
/// closes a window closes only what is in front of it.
#[test]
fn k28_desktop_keys_act_from_the_launcher() {
    let mut f = fx(Hook::Records, &[]);
    let (keys, other) = (f.id("Keys"), f.id("Other"));
    // "Other" closes when it is asked to.
    f.command(Command::Focus(other));
    f.chord("space");
    f.type_text("fire");
    f.chord("q");
    assert!(!f.open());
    assert_eq!(f.focus(), Some(f.id("Other")), "it is still there");
    f.command(Command::Focus(keys));
    f.chord("space");
    f.chord("f");
    assert!(!f.open());
    let live = f.m.live;
    let desktop = live.read(&f.h.app).desktop();
    assert!(desktop.surface(keys).unwrap().is_filled());
    // The field has keys with the same modifier (a word left); the desktop's
    // come first.
    f.chord("f");
    f.chord("space");
    f.chord("left");
    assert!(!f.open());
    assert_eq!(f.focus(), Some(f.id("Other")));
    assert!(f.keys.borrow().is_empty(), "{:?}", f.keys.borrow());
    // A key pressed before the launcher was ever drawn is not lost.
    f.h.key(&format!("{MOD}-space"));
    f.h.key(&format!("{MOD}-right"));
    f.settle();
    assert!(!f.open());
    assert_eq!(f.focus(), Some(keys));
}

/// The same with the dock expanded: what a key closes is what is in front.
#[test]
fn k50_desktop_keys_act_from_the_expanded_dock() {
    let mut f = fx(Hook::Records, &[]);
    f.command(Command::Focus(f.id("Other")));
    let expand = |f: &mut Fx| {
        let found = f.find("dock-expand").expect("the icon");
        let at = f.h.app.visual_bounds(found).unwrap();
        f.h.click(at.center().x, at.y + 20.0);
        f.settle();
        assert!(f.m.shell.shows_board(&f.h.app));
    };
    expand(&mut f);
    f.chord("q");
    assert!(!f.m.shell.shows_board(&f.h.app));
    assert_eq!(f.focus(), Some(f.id("Other")), "it is still there");
    expand(&mut f);
    f.chord("space");
    assert!(!f.m.shell.shows_board(&f.h.app) && f.open());
    f.chord("space");
    expand(&mut f);
    f.chord("f");
    let live = f.m.live;
    let desktop = live.read(&f.h.app).desktop();
    let other = desktop.focus().and_then(|w| desktop.surface(w));
    assert!(other.unwrap().is_filled());
    assert!(!f.m.shell.shows_board(&f.h.app));
}

/// A toast is answered without taking the keyboard from the app.
#[test]
fn k29_after_a_toast_is_closed_the_app_has_the_keyboard() {
    let mut f = fx(Hook::Fails, &[]);
    f.chord("space");
    f.type_text("foot");
    f.key_briefly("enter");
    assert!(f.says("App not started"));
    let close = (0..20).find_map(|i| f.find(&format!("toast-close:{i}")));
    let c = f.h.app.visual_bounds(close.expect("a toast")).unwrap();
    f.h.click(c.center().x, c.center().y);
    // At once, and when the toast is gone.
    f.h.key("x");
    f.settle();
    assert_eq!(*f.keys.borrow(), ["Char('x')"]);
    f.key("y");
    assert_eq!(f.keys.borrow().len(), 2);
    f.chord("f");
    let desktop = f.m.live.read(&f.h.app).desktop();
    assert!(desktop.surface(f.id("Keys")).unwrap().is_filled());
}

/// A menu closed by a press beside it gives the keyboard back, and a press on
/// what takes no keys leaves it where it is.
#[test]
fn k30_after_a_press_beside_a_menu_the_app_has_the_keyboard() {
    let mut f = fx(Hook::Fails, &[]);
    let title = f.find("menubar:Window").expect("the menubar");
    let c = f.h.app.visual_bounds(title).expect("laid out").center();
    f.h.click(c.x, c.y);
    f.settle();
    assert!(f.shows("menu-level-0"));
    f.h.click(900.0, 700.0);
    f.h.key("x");
    f.settle();
    assert!(!f.shows("menu-level-0"));
    f.key("y");
    assert_eq!(*f.keys.borrow(), ["Char('x')", "Char('y')"]);
    // The words of a toast are no button.
    f.chord("space");
    f.type_text("foot");
    f.key_briefly("enter");
    let toast = f.h.app.visual_bounds(f.find("toast").expect("a toast"));
    let toast = toast.unwrap();
    f.h.click(toast.x + 40.0, toast.center().y);
    f.h.key("z");
    assert_eq!(f.keys.borrow().len(), 3, "{:?}", f.keys.borrow());
}

/// Escape, and its key again before anything was drawn: it is open again, and
/// starts over.
#[test]
fn k31_its_key_right_after_escape_opens_it_again() {
    let mut f = fx(Hook::Records, &[]);
    f.chord("space");
    f.type_text("fire");
    f.h.key("escape");
    f.h.key(&format!("{MOD}-space"));
    assert!(f.m.shell.shows_launcher(&f.h.app));
    f.settle();
    assert!(f.open());
    assert_eq!(f.rows().len(), 4);
    f.h.key(&format!("{MOD}-space"));
    f.h.key(&format!("{MOD}-space"));
    f.settle();
    assert!(f.open(), "closed and opened");
}

/// Letters typed before the launcher was ever drawn are not the app's.
#[test]
fn k32_the_first_letters_do_not_go_to_the_app() {
    let mut f = fx(Hook::Records, &[]);
    f.h.key(&format!("{MOD}-space"));
    f.h.type_text("fi");
    f.settle();
    assert!(f.keys.borrow().is_empty(), "{:?}", f.keys.borrow());
    // They are lost (A117); the next ones are the launcher's.
    f.type_text("fox");
    assert_eq!(f.rows(), ["Firefox"]);
}

/// An app that is removed while the launcher shows it: the core looks before
/// it starts anything.
#[test]
fn k33_an_app_removed_meanwhile_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("applications");
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("foot.desktop");
    let entry = "[Desktop Entry]\nType=Application\nName=Foot\nExec=foot\n";
    std::fs::write(&file, entry).unwrap();
    let mut f = fx(Hook::Records, &[]);
    let catalog = Catalog::read(Installed::new(vec![folder], None));
    f.m.set_apps(&mut f.h.app, catalog);
    f.chord("space");
    f.type_text("foot");
    assert_eq!(f.rows(), ["Foot"]);
    std::fs::remove_file(file).unwrap();
    f.key_briefly("enter");
    assert!(f.says("App not started") && f.says("Foot: it is not installed"));
    assert!(f.launched.borrow().is_empty());
    assert!(f.m.shell.recents(&f.h.app).is_empty());
    f.chord("space");
    assert!(f.rows().is_empty());
}

/// A built-in app with one window, "Probe", whose content is a view that
/// writes down the keys it gets.
struct Probe {
    view: View<ProbeView>,
}

struct ProbeView(Rc<RefCell<Vec<String>>>);

impl Render for ProbeView {
    fn render(&mut self, _: &mut ViewContext<'_, Self>) -> Element {
        let keys = self.0.clone();
        div()
            .name("probe")
            .w_full()
            .h_full()
            .focusable()
            .on_key(Phase::Bubble, move |ev, cx| {
                if ev.pressed {
                    keys.borrow_mut().push(format!("{:?}", ev.key));
                    cx.stop_propagation();
                }
            })
    }
}

impl Client for Probe {
    fn start(&mut self, out: &mut Outbox) {
        out.send(Request::OpenWindow {
            title: "Probe".into(),
            app_id: "test.probe".into(),
            size: Size::new(400.0, 300.0),
            style: livspeil_desk::WindowStyle::Framed,
        });
    }

    fn event(&mut self, event: ClientEvent, out: &mut Outbox) {
        if let ClientEvent::CloseRequested(surface) = event {
            out.send(Request::Destroy(surface));
        }
    }

    fn content(&mut self, _: SurfaceId, _: &Theme) -> Element {
        Element::view(&self.view)
    }

    fn content_view(&self, _: SurfaceId) -> Option<EntityId> {
        Some(self.view.id())
    }
}

#[test]
fn k55_a_built_in_app_starts_in_the_demo_once_and_ends_with_its_window() {
    let mut f = fx(Hook::None, &[]);
    let views: Rc<RefCell<Vec<View<ProbeView>>>> = Rc::default();
    let (made, keys) = (views.clone(), f.keys.clone());
    let entry = parse(
        "test.probe.desktop",
        "[Desktop Entry]\nType=Application\nName=Probe\nExec=probe\n",
    )
    .unwrap();
    let probe = Builtin::new(entry, move |home: &mut Home<'_>| {
        let view = home.app.new_view(ProbeView(keys.clone()));
        home.own(view.id());
        made.borrow_mut().push(view);
        Box::new(Probe { view })
    });
    f.m.live.update(&mut f.h.app, |l, _| l.add_builtin(probe));
    f.m.set_apps(&mut f.h.app, Catalog::fixed(apps()));
    let probes = |f: &Fx| {
        let desktop = f.m.live.read(&f.h.app).desktop();
        desktop.stack().filter(|s| s.title() == "Probe").count()
    };
    f.keys.borrow_mut().clear();

    // No program starts in the demo; the built-in app does, in process,
    // and its window has the keyboard.
    f.chord("space");
    f.type_text("probe");
    f.key("enter");
    assert_eq!(probes(&f), 1);
    assert_eq!(f.focus(), Some(f.id("Probe")));
    assert!(
        f.m.shell
            .recents(&f.h.app)
            .contains(&"test.probe.desktop".to_owned())
    );
    f.key("z");
    assert_eq!(*f.keys.borrow(), ["Char('z')"]);

    // Asked again, the one that runs is focused.
    f.command(Command::Focus(f.id("Keys")));
    f.chord("space");
    f.type_text("probe");
    f.key("enter");
    assert_eq!(probes(&f), 1);
    assert_eq!(f.focus(), Some(f.id("Probe")));
    assert_eq!(views.borrow().len(), 1);

    // Its window closed, it ends and its view is released; asked again, it
    // starts anew.
    f.command(Command::Close(f.id("Probe")));
    f.h.advance(Duration::from_secs(2));
    f.settle();
    assert_eq!(probes(&f), 0);
    assert!(!views.borrow()[0].is_alive(&f.h.app));
    f.chord("space");
    f.type_text("probe");
    f.key("enter");
    assert_eq!(probes(&f), 1);
    assert_eq!(views.borrow().len(), 2);
}
