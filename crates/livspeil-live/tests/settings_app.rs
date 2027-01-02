// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Settings app in Live's window, headless (`docs/test-plan.md`,
//! section S, S21 to S29; `specs/desk.md` 5d). Every file is in a
//! temporary folder, never the owner's.

use std::path::PathBuf;

use livspeil_apps::Catalog;
use livspeil_desk::{Command, Rect, SurfaceId};
use livspeil_live::config::{ConfigFiles, settings_changed};
use livspeil_live::settings::{APP_ID, STATE_FILE, builtin};
use livspeil_live::settings_exports::{Exports, Made};
use livspeil_live::settings_store::SettingsStore;
use livspeil_live::{HostMode, Live, MOD, Mounted, SAMPLE_APP, mount_for_mode};
use livspeil_settings::{Kind, PANES, Row, setting};
use livspeil_ui_core::{App, ElementId, Key, Modifiers, TestHost};
use livspeil_ui_layout::Size as ViewSize;
use livspeil_ui_paint::PaintBridge;
use livspeil_ui_text::FontSystem;
use livspeil_ui_theme::{ConfigWatcher, Scheme};
use livspeil_ui_widgets::Env;

const W: f32 = 1280.0;
const H: f32 = 860.0;

struct Fx {
    h: TestHost,
    mode: HostMode,
    m: Mounted,
    dir: tempfile::TempDir,
    watcher: ConfigWatcher,
    env: Env,
    _bridge: PaintBridge,
}

/// The family a test chooses: a bundled mono under a name no machine has,
/// so no test depends on the fonts installed.
const TEST_MONO: &str = "Test Mono";

/// The bundled fonts and [`TEST_MONO`].
fn fonts() -> FontSystem {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/fonts/geist-mono/GeistMono[wght].ttf");
    let mut fonts = FontSystem::test();
    let data = std::fs::read(file).expect("the bundled mono");
    fonts
        .register_font_data_as(data, TEST_MONO)
        .expect("it reads");
    fonts
}

/// The files of `dir`.
fn files(dir: &std::path::Path) -> ConfigFiles {
    ConfigFiles {
        ui: Some(dir.join("ui")),
        rules: Some(dir.join("desk/rules.toml")),
        seat: Some(dir.join("desk/seat.toml")),
    }
}

/// Live in `mode` with Settings over the files of a new folder.
fn fx(mode: HostMode) -> Fx {
    fx_in(mode, tempfile::tempdir().expect("a temporary folder"))
}

/// The same over the files of `dir`, kept from another run.
fn fx_in(mode: HostMode, dir: tempfile::TempDir) -> Fx {
    let bridge = PaintBridge::new(fonts());
    let mut app = App::new();
    app.set_text_measurer(bridge.text.measurer());
    let env = Env::new(&mut app, fonts());
    let mut live = Live::new(Rect::new(0.0, 0.0, W, H));
    let store = SettingsStore::new(files(dir.path()));
    live.add_builtin(builtin(store, Some(dir.path().join(STATE_FILE))));
    // On the seat the cursor plane draws the pointer, not a picture under it.
    live.set_hardware_pointer(true);
    let m = mount_for_mode(&mut app, &env, live, 0.0, mode);
    m.set_apps(&mut app, Catalog::fixed(Vec::new()));
    let mut watcher = files(dir.path()).watcher();
    let _ = watcher.poll_now();
    let mut h = TestHost::new(app, ViewSize::new(W, H));
    h.run_until_idle(1000);
    Fx {
        h,
        mode,
        m,
        dir,
        watcher,
        env,
        _bridge: bridge,
    }
}

impl Fx {
    fn settle(&mut self) {
        self.h.run_until_idle(2000);
    }

    fn key(&mut self, key: &str) {
        self.h.key(key);
        self.settle();
    }

    fn type_text(&mut self, text: &str) {
        self.h.type_text(text);
        self.settle();
    }

    /// Start Settings from the launcher.
    fn open_settings(&mut self) {
        // The seat's desktop key is Super; a window's is Option.
        let desktop = if self.mode == HostMode::Session {
            "super"
        } else {
            MOD
        };
        self.key(&format!("{desktop}-space"));
        self.type_text("settings");
        self.key("enter");
    }

    /// The windows of Settings.
    fn settings_windows(&self) -> Vec<SurfaceId> {
        let desktop = self.m.live.read(&self.h.app).desktop();
        let windows = desktop.stack().filter(|s| s.app_id() == APP_ID);
        windows.map(|s| s.id()).collect()
    }

    fn title(&self) -> String {
        let window = self.settings_windows()[0];
        let desktop = self.m.live.read(&self.h.app).desktop();
        desktop
            .surface(window)
            .expect("its window")
            .title()
            .to_owned()
    }

    fn find(&self, name: &str) -> Option<ElementId> {
        self.h.app.find(name)
    }

    fn click_on(&mut self, id: ElementId) {
        let r = self.h.app.visual_bounds(id).expect("it is drawn");
        self.h.click(r.x + r.width / 2.0, r.y + r.height / 2.0);
        self.settle();
    }

    fn click(&mut self, name: &str) {
        let id = self.find(name).unwrap_or_else(|| panic!("no {name}"));
        self.click_on(id);
    }

    /// Click `name` and draw a few frames, not long enough for a toast to
    /// go.
    fn click_briefly(&mut self, name: &str) {
        let id = self.find(name).unwrap_or_else(|| panic!("no {name}"));
        let r = self.h.app.visual_bounds(id).expect("it is drawn");
        self.h.click(r.x + r.width / 2.0, r.y + r.height / 2.0);
        for _ in 0..30 {
            self.h.step();
        }
    }

    /// Show the pane `id` from the sidebar.
    fn pane(&mut self, id: &str) {
        self.click(&format!("nav:{id}"));
    }

    /// The control of the setting `key`'s row.
    fn control(&self, key: &str) -> Option<ElementId> {
        let row = self.find(&format!("setting:{key}"))?;
        let control = row.child("trailing").child("control");
        self.h.app.visual_bounds(control).map(|_| control)
    }

    /// Open the board from the dock's icon.
    fn expand_dock(&mut self) {
        let icon = self.find("dock-expand").expect("the dock's icon");
        let at = self.h.app.visual_bounds(icon).expect("drawn");
        self.h.click(at.center().x, at.y + 20.0);
        self.settle();
        assert!(self.m.shell.shows_board(&self.h.app));
    }

    /// Run `command` on the desktop, as the shell does.
    fn command(&mut self, command: Command) {
        self.m.live.update(&mut self.h.app, |l, cx| {
            cx.notify();
            l.command(command).expect("done");
        });
        self.settle();
    }

    fn says(&self, words: &str) -> bool {
        self.h
            .app
            .dump_scene(self.h.scene().expect("a frame"))
            .contains(words)
    }

    fn path(&self, file: &str) -> PathBuf {
        self.dir.path().join(file)
    }

    fn file(&self, file: &str) -> String {
        std::fs::read_to_string(self.path(file)).unwrap_or_default()
    }

    /// What the host does when the files change: apply each change, the
    /// desktop's part and the app's.
    fn watch(&mut self) {
        for event in self.watcher.poll_now() {
            settings_changed(&mut self.h.app, self.m.live, &event);
            let _ = self.h.app.apply_config_event(event);
        }
        self.settle();
    }
}

#[test]
fn s21_every_row_is_drawn_from_the_schema_each_built_setting_with_its_control() {
    let mut f = fx(HostMode::Session);
    f.open_settings();
    let mut rows = 0;
    for pane in PANES.iter().filter(|p| !p.sections.is_empty()) {
        f.pane(pane.id);
        assert_eq!(f.title(), pane.label);
        for section in pane.sections {
            for row in section.rows {
                match row {
                    Row::Setting(s) if matches!(s.kind, Kind::List(_)) => {
                        assert!(f.find(&format!("list:{}", s.key)).is_some(), "{}", s.key);
                    }
                    Row::Setting(s) => {
                        let drawn = f.find(&format!("setting:{}", s.key));
                        assert!(drawn.is_some(), "no row for {}", s.key);
                        if s.plan.is_none() && !matches!(s.kind, Kind::Info) {
                            // Below the fold it is laid out, if not seen.
                            let row = drawn.expect("a row");
                            let control = row.child("trailing").child("control");
                            assert!(
                                f.h.app.bounds(control).is_some(),
                                "no control for {}",
                                s.key
                            );
                        }
                    }
                    Row::Link { key, .. } => {
                        assert!(f.find(&format!("setting:link:{key}")).is_some(), "{key}");
                    }
                }
                rows += 1;
            }
        }
    }
    assert!(rows > 40, "{rows} rows");
}

#[test]
fn s22_a_change_writes_its_file_and_the_watchers_apply_follows() {
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    assert_eq!(f.title(), "Appearance");
    assert_eq!(f.h.app.theme().scheme, Scheme::Dark);
    f.click("scheme:Light");
    assert!(f.file("ui/theme.toml").contains("scheme = \"light\""));
    // Live applies it, as the file was saved by anyone.
    f.watch();
    assert_eq!(f.h.app.theme().scheme, Scheme::Light);
    // A change made in the file by someone else is shown.
    std::fs::write(
        f.path("ui/theme.toml"),
        "[colors.dark]\naccent = \"oklch(0.7 0.15 300)\"\n",
    )
    .unwrap();
    f.watch();
    assert_eq!(f.h.app.theme().scheme, Scheme::Dark);
    let reset = f
        .find("setting:theme.accent")
        .map(|r| r.child("trailing").child("reset"));
    assert!(reset.is_some_and(|r| f.h.app.visual_bounds(r).is_some()));
}

/// A role's family is chosen from a searchable menu of the installed
/// families, found only when it opens; the monospaced role offers only
/// fixed-pitch ones, and "Livspeil default" removes the key (D128).
#[test]
fn s75_a_font_is_chosen_from_the_installed_families() {
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    assert_eq!(f.title(), "Appearance");
    assert!(f.find("setting:theme.fonts.sans").is_some());
    assert!(
        !f.env.fonts().has_discovered(),
        "the pane does not look for fonts"
    );
    f.click("font-menu:theme.fonts.mono");
    assert!(f.env.fonts().has_discovered());
    assert!(f.find("font:Livspeil default").is_some());
    assert!(f.find(&format!("font:{TEST_MONO}")).is_some());
    assert!(f.find("font:Geist Mono").is_some());
    assert!(
        f.find("font:IBM Plex Sans Var").is_none(),
        "a proportional family is not offered for mono"
    );
    // The keyboard is in its search field.
    f.type_text("test");
    assert!(f.find("font:Geist Mono").is_none(), "narrowed by the query");
    f.click(&format!("font:{TEST_MONO}"));
    assert!(
        f.find(&format!("font:{TEST_MONO}")).is_none(),
        "the menu closes"
    );
    let file = f.file("ui/theme.toml");
    assert!(
        file.contains("[fonts.mono]") && file.contains("family = \"Test Mono\""),
        "{file}"
    );
    f.watch();
    assert_eq!(f.h.app.theme().tokens.typography.mono.family, TEST_MONO);

    f.click("font-menu:theme.fonts.mono");
    f.click("font:Livspeil default");
    assert!(
        !f.file("ui/theme.toml").contains("family"),
        "the key is removed"
    );
    f.watch();
    assert_eq!(f.h.app.theme().tokens.typography.mono.family, "Geist Mono");

    // The Interface menu: Livspeil's family by the name people know it by,
    // not its file's, and the menu at its control as a select's list is.
    f.click("font-menu:theme.fonts.sans");
    let dump = f.h.app.dump_scene(f.h.scene().expect("a frame"));
    assert!(
        dump.lines()
            .any(|l| l.contains("text detail") && l.contains("\"IBM Plex Sans\"")),
        "the default's family by its name"
    );
    let bounds = |f: &Fx, name: &str| {
        let id = f.find(name).unwrap_or_else(|| panic!("no {name}"));
        f.h.app.visual_bounds(id).expect("on screen")
    };
    let control = bounds(&f, "font-menu:theme.fonts.sans");
    let menu = bounds(&f, "popover");
    let window = f.h.app.viewport();
    let expected = livspeil_ui_widgets::place_list(
        control,
        livspeil_ui_layout::Vec2::new(menu.width, menu.height),
        livspeil_ui_layout::Vec2::new(window.width, window.height),
    );
    assert!(
        (menu.x - expected.x).abs() < 0.5 && (menu.y - expected.y).abs() < 0.5,
        "{menu:?} where a select's list opens, {expected:?}"
    );
}

/// A theme naming a family that is not installed draws Livspeil's and
/// says so, naming the setting; a file naming one that is clears it.
#[test]
fn s76_a_missing_family_falls_back_with_a_notice() {
    let mut f = fx(HostMode::Augmented);
    std::fs::create_dir_all(f.path("ui")).unwrap();
    std::fs::write(
        f.path("ui/theme.toml"),
        "[fonts.sans]\nfamily = \"Gone Sans\"\n",
    )
    .unwrap();
    f.watch();
    assert!(f.says("Font not available"));
    assert!(f.says("fonts.sans.family"));
    std::fs::write(
        f.path("ui/theme.toml"),
        format!("[fonts.sans]\nfamily = \"{TEST_MONO}\"\n"),
    )
    .unwrap();
    f.watch();
    f.h.run_until_idle(4000);
    assert!(
        !f.says("fonts.sans.family"),
        "cleared by a family that draws"
    );
}

#[test]
fn s23_reset_removes_the_key() {
    let mut f = fx(HostMode::Augmented);
    std::fs::create_dir_all(f.path("ui")).unwrap();
    let mine = "radii = { sm = 6.0 }\n\nscheme = \"light\"\n";
    std::fs::write(f.path("ui/theme.toml"), mine).unwrap();
    f.open_settings();
    let row = f.find("setting:theme.scheme").expect("its row");
    f.click_on(row.child("trailing").child("reset"));
    assert_eq!(f.file("ui/theme.toml").trim(), "radii = { sm = 6.0 }");
    let reset = row.child("trailing").child("reset");
    assert!(
        f.h.app.visual_bounds(reset).is_none(),
        "the default has no reset"
    );
}

#[test]
fn s24_a_refused_value_shows_its_words_and_leaves_the_file() {
    let mut f = fx(HostMode::Augmented);
    std::fs::create_dir_all(f.path("ui")).unwrap();
    let broken = "scheme = \"dark\"\ntier = 7\n";
    std::fs::write(f.path("ui/theme.toml"), broken).unwrap();
    f.open_settings();
    f.click("scheme:Light");
    assert_eq!(f.file("ui/theme.toml"), broken);
    let row = f.find("setting:theme.scheme").expect("its row");
    let refused = row.child("words").child("refused");
    assert!(
        f.h.app.visual_bounds(refused).is_some(),
        "its words are shown"
    );
    assert!(f.says("theme.toml"));
}

#[test]
fn s25_where_the_host_cannot_apply_a_row_it_is_dimmed_and_does_not_change() {
    // In the demo the seat's and the services' rows do not change.
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    f.pane("pointer");
    assert!(f.find("pane-note").is_some());
    let switch = f.control("mouse.natural_scroll").expect("its switch");
    f.click_on(switch);
    assert!(!f.path("desk/seat.toml").exists());
    f.pane("sound");
    assert!(f.find("pane-note").is_some());
    // On the seat they do.
    let mut f = fx(HostMode::Session);
    f.open_settings();
    f.pane("pointer");
    assert!(f.find("pane-note").is_none());
    let switch = f.control("mouse.natural_scroll").expect("its switch");
    f.click_on(switch);
    assert!(f.file("desk/seat.toml").contains("natural_scroll = true"));
}

#[test]
fn s26_holding_option_shows_each_rows_key_default_and_plan() {
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    assert!(!f.says("theme.scheme"));
    let alt = Modifiers {
        alt: true,
        ..Modifiers::NONE
    };
    f.h.key_event(Key::Unnamed, alt, true);
    f.settle();
    assert!(f.says("theme.scheme  \u{b7}  default Dark"));
    f.h.key_event(Key::Unnamed, Modifiers::NONE, false);
    f.settle();
    assert!(!f.says("theme.scheme"));
}

#[test]
fn s27_search_finds_a_setting_by_another_word_and_opens_its_row() {
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    f.key("/");
    f.type_text("hidpi");
    assert_eq!(f.title(), "Search");
    assert!(f.says("Results"));
    f.click("setting:result:display.scale");
    assert_eq!(f.title(), "Displays");
    let row = f.find("setting:display.scale").expect("its row");
    let window = f.find("settings").expect("the window");
    let (row, window) = (f.h.app.visual_bounds(row), f.h.app.visual_bounds(window));
    let (row, window) = (row.expect("drawn"), window.expect("drawn"));
    assert!(row.y >= window.y && row.y + row.height <= window.y + window.height);
    // Escape clears a search.
    f.key("/");
    f.type_text("scale");
    f.key("escape");
    assert_eq!(f.title(), "Displays");
}

#[test]
fn s28_the_launcher_starts_settings_in_the_demo_and_asking_again_focuses_it() {
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    let windows = f.settings_windows();
    assert_eq!(windows.len(), 1);
    let focus = |f: &Fx| f.m.live.read(&f.h.app).desktop().focus();
    assert_eq!(focus(&f), Some(windows[0]));
    // Its window has the keyboard: Cmd+F reaches its search field.
    f.key("cmd-f");
    f.type_text("dark");
    assert_eq!(f.title(), "Search");
    f.key("escape");
    f.m.live
        .update(&mut f.h.app, |l, _| {
            l.command(Command::Minimize(windows[0]))
        })
        .unwrap();
    f.settle();
    f.open_settings();
    assert_eq!(f.settings_windows(), windows);
    assert_eq!(focus(&f), Some(windows[0]));
}

#[test]
fn s29_it_opens_on_the_pane_seen_last() {
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    f.pane("motion");
    let dir = f.dir;
    let mut f = fx_in(HostMode::Augmented, dir);
    f.open_settings();
    assert_eq!(f.title(), "Motion");
    assert!(setting("motion.speed").is_some());
}

#[test]
fn s33_the_mantas_menu_opens_settings() {
    let mut f = fx(HostMode::Augmented);
    f.click("menubar:Livspeil");
    f.click("menuitem:Settings\u{2026}");
    assert_eq!(f.settings_windows().len(), 1);
    assert_eq!(f.title(), "Appearance");
}

#[test]
fn s34_the_sample_window_is_an_app_of_the_demo_and_each_start_opens_one() {
    let blanks = |f: &Fx| {
        let desktop = f.m.live.read(&f.h.app).desktop();
        desktop
            .stack()
            .filter(|s| s.app_id() == "livspeil.blank")
            .count()
    };
    // On the seat there is no sample window, in the catalog or on the board.
    let mut f = fx(HostMode::Session);
    assert!(f.m.live.read(&f.h.app).apps().get(SAMPLE_APP).is_none());
    f.expand_dock();
    assert!(f.find("dock-apps:Settings").is_some());
    assert!(f.find("dock-apps:Blank").is_none());
    // In the demo the board lists it, and each start opens a new window,
    // titled as the launch key titles them.
    let mut f = fx(HostMode::Augmented);
    f.expand_dock();
    assert!(f.find("dock-apps:Blank").is_some(), "the board lists it");
    f.key("escape");
    for n in [2, 3] {
        f.key(&format!("{MOD}-space"));
        f.type_text("blank");
        f.key("enter");
        assert_eq!(blanks(&f), n - 1);
        let desktop = f.m.live.read(&f.h.app).desktop();
        let focused = desktop.focus().and_then(|id| desktop.surface(id));
        assert_eq!(
            focused.map(|s| s.title().to_owned()),
            Some(format!("Window {n}"))
        );
    }
}

#[test]
fn s35_a_window_smaller_than_its_content_keeps_its_bar_and_body() {
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    let window = f.settings_windows()[0];
    // Settings' sidebar and pane want far more than this.
    let rect = Rect::new(100.0, 100.0, 520.0, 240.0);
    f.command(Command::Place {
        surface: window,
        rect,
    });
    let at = |id: ElementId| f.h.app.bounds(id).expect("laid out");
    let frame = f.find(&format!("window:{}", f.title())).expect("its frame");
    let (frame_at, body) = (at(frame), at(frame.child("content")));
    assert_eq!((frame_at.width, frame_at.height), (rect.width, rect.height));
    // Its toolbar is the bar: the body is all of the window, and the band
    // at its top keeps its height.
    assert_eq!(body, frame_at, "the body is the window");
    let band = at(f.find("settings-bar").expect("the band"));
    assert_eq!((band.y, band.height), (frame_at.y, 44.0), "the band");
    // The content is laid out in the body, its sidebar too.
    for name in ["settings", "settings-sidebar"] {
        let shown = at(f.find(name).expect("drawn"));
        assert!(
            shown.y >= body.y && shown.bottom() <= body.bottom() + 0.5,
            "{name} {shown:?} in {body:?}"
        );
        assert!(shown.right() <= body.right() + 0.5, "{name} {shown:?}");
    }
}

#[test]
fn s36_in_a_short_window_the_sidebar_scrolls_under_its_search() {
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    let window = f.settings_windows()[0];
    f.command(Command::Place {
        surface: window,
        rect: Rect::new(100.0, 100.0, 620.0, 360.0),
    });
    let seen = |f: &Fx, name: &str| f.h.app.visual_bounds(f.find(name).expect(name));
    let frame = f.find(&format!("window:{}", f.title())).expect("its frame");
    let body = f.h.app.bounds(frame.child("content")).expect("its body");
    let search = seen(&f, "settings-search").expect("the search");
    let list = seen(&f, "settings-sidebar-scroll").expect("the list");
    assert!(list.y >= search.bottom(), "the list is under the search");
    assert!(list.bottom() <= body.bottom() + 0.5, "{list:?} in {body:?}");
    let about = seen(&f, "nav:about").expect("About");
    assert!(about.y > list.bottom(), "About is below the fold");
    let at = list.center();
    for _ in 0..20 {
        f.h.scroll(at.x, at.y, livspeil_ui_layout::Vec2::new(0.0, -40.0));
        f.h.step();
    }
    f.settle();
    let about = seen(&f, "nav:about").expect("About");
    assert!(
        about.bottom() <= list.bottom() + 0.5,
        "About scrolled into view"
    );
    assert_eq!(
        seen(&f, "settings-search"),
        Some(search),
        "the search stays"
    );
    f.pane("about");
    assert_eq!(f.title(), "About");
}

impl Fx {
    /// The sheet's control in its row `row`.
    fn sheet_control(&self, row: &str) -> ElementId {
        let panel = self.find("rule-sheet").expect("the sheet");
        panel.child(row).child("control")
    }

    /// Press the segment `index` of `of` in the sheet's row `row`.
    fn segment(&mut self, row: &str, index: usize, of: usize) {
        let control = self.sheet_control(row);
        let at = self
            .h
            .app
            .visual_bounds(control.child("segments"))
            .expect("its segments");
        #[allow(clippy::cast_precision_loss)]
        let x = at.x + at.width * (index as f32 + 0.5) / of as f32;
        self.h.click(x, at.center().y);
        self.settle();
    }

    /// Click the field named `name` and type `text` at its end.
    fn type_in(&mut self, name: &str, text: &str) {
        self.click(name);
        self.type_text(text);
    }
}

#[test]
fn s41_a_rule_is_added_changed_and_removed_in_its_sheet() {
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    f.pane("windows");
    let rules = f.path("desk/rules.toml");
    std::fs::create_dir_all(rules.parent().unwrap()).unwrap();
    std::fs::write(&rules, "# mine\nremember_size = false\n").unwrap();
    let bar = f.find("rules-list").expect("the list").child("bar");
    f.click_on(bar.child("add"));
    assert!(f.says("Add a window rule"));
    // The pattern has the keyboard; Tiled; Return writes it.
    f.type_text("term*");
    f.segment("open", 1, 3);
    f.key("enter");
    assert!(f.find("rule-sheet").is_none(), "it closed");
    let file = f.file("desk/rules.toml");
    assert!(
        file.starts_with("# mine\nremember_size = false\n"),
        "{file}"
    );
    assert!(
        file.contains("[[rule]]\nmatch = { app_id = \"term*\" }\nstate = \"tiled\"\n"),
        "{file}"
    );
    // A double-click changes it: floating at a size the file refuses.
    let row = f.find("rule:0").expect("its row");
    let at = f.h.app.visual_bounds(row).expect("drawn").center();
    f.h.click(at.x, at.y);
    f.h.click(at.x, at.y);
    f.settle();
    assert!(f.says("Change the rule"));
    f.segment("open", 0, 3);
    f.type_in("rule-width", "0");
    f.type_in("rule-height", "0");
    f.key("enter");
    assert!(
        f.find("rule-sheet").is_some(),
        "a refused rule keeps it open"
    );
    assert!(
        f.says("a size is two numbers above 0"),
        "the parser's words"
    );
    assert!(f.file("desk/rules.toml").contains("state = \"tiled\""));
    f.click("rule-width");
    f.key("backspace");
    f.type_text("480");
    f.click("rule-height");
    f.key("backspace");
    f.type_text("270");
    f.click_on(f.find("rule-sheet").unwrap().child("actions").child("done"));
    let file = f.file("desk/rules.toml");
    assert!(
        file.contains("state = \"floating\"\nsize = [480, 270]"),
        "{file}"
    );
    // Selected, - removes it.
    let bar = f.find("rules-list").expect("the list").child("bar");
    f.click_on(bar.child("remove"));
    assert_eq!(f.file("desk/rules.toml"), "# mine\nremember_size = false\n");
    assert!(f.says("No rules."));
}

#[test]
fn s44_a_shortcut_is_changed_by_pressing_new_keys_and_a_taken_one_is_refused() {
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    f.pane("keyboard");
    // Each action by its words, not its name in the keymap.
    assert!(f.says("Fill or restore"));
    f.click("keys:desk.fill");
    f.key("alt-g");
    let file = f.file("ui/keymap.toml");
    assert_eq!(
        file, "[bindings]\nalt-f = \"none\"\nalt-g = \"desk.fill\"\n",
        "the new keys, the old ones taken from it"
    );
    f.watch();
    let key = |f: &Fx, k: &str| {
        let stroke = livspeil_ui_core::Keystroke::parse(k).unwrap();
        f.h.app.keymap().action_for(&stroke, &[])
    };
    assert_eq!(key(&f, "alt-g").as_deref(), Some("desk.fill"));
    assert_eq!(key(&f, "alt-f").as_deref(), Some("none"));
    // Keys another action has: refused, naming it, and nothing written.
    f.click("keys:desk.fill");
    f.key("alt-q");
    assert!(f.says("Close has these keys."));
    assert_eq!(f.file("ui/keymap.toml"), file);
    let shown = livspeil_ui_widgets::format_keystroke_as(
        &livspeil_ui_core::Keystroke::parse("alt-g").unwrap(),
        f.h.app.key_labels(),
    );
    assert!(f.says(&shown), "the keycap springs back");
}

#[test]
fn s45_a_shortcut_is_removed_by_delete_and_reset_puts_the_default_back() {
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    f.pane("keyboard");
    f.click("keys:desk.close");
    f.key("backspace");
    assert_eq!(f.file("ui/keymap.toml"), "[bindings]\nalt-q = \"none\"\n");
    assert!(f.says(livspeil_ui_widgets::NO_SHORTCUT));
    let row = f.find("setting:shortcut:desk.close").expect("its row");
    f.click_on(row.child("trailing").child("reset"));
    assert_eq!(f.file("ui/keymap.toml"), "", "nothing left to say");
    assert!(!f.says(livspeil_ui_widgets::NO_SHORTCUT));
    // Restore Defaults takes back every change and keeps the person's own.
    std::fs::write(
        f.path("ui/keymap.toml"),
        "[bindings]\n\"ctrl-z\" = \"edit.undo\" # mine\nalt-f = \"none\"\nalt-h = \"desk.fill\"\n",
    )
    .unwrap();
    f.watch();
    // At the end of the list, below the fold.
    let pane = f.find("settings-scroll").expect("the pane");
    let at = f.h.app.visual_bounds(pane).expect("drawn").center();
    for _ in 0..60 {
        f.h.scroll(at.x, at.y, livspeil_ui_layout::Vec2::new(0.0, -60.0));
        f.h.step();
    }
    f.settle();
    let list = f.find("shortcuts-list").expect("the list");
    f.click_on(list.child("bar").child("restore"));
    assert_eq!(
        f.file("ui/keymap.toml"),
        "[bindings]\n\"ctrl-z\" = \"edit.undo\" # mine\n"
    );
}

#[test]
fn s66_about_exports_imports_and_resets_with_a_backup_to_undo() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(STATE_FILE), "pane = \"about\"\n").unwrap();
    std::fs::create_dir_all(dir.path().join("ui")).unwrap();
    let light = "# Mine.\nscheme = \"light\"\n";
    std::fs::write(dir.path().join("ui/theme.toml"), light).unwrap();
    let mut f = fx_in(HostMode::Session, dir);
    f.open_settings();
    let exports = Exports::new(SettingsStore::new(files(f.dir.path())), f.path("exports"));
    f.click_briefly("button:Export");
    assert!(f.says("Settings exported"), "a toast names it");
    let [export] = exports.list().try_into().expect("one export");
    // Imported over another file: written, and a backup made first.
    std::fs::write(f.path("ui/theme.toml"), "scheme = \"dark\"\n").unwrap();
    f.click("button:Import\u{2026}");
    f.click_briefly(&format!("button:{}", export.title()));
    assert_eq!(f.file("ui/theme.toml"), light);
    assert!(
        f.says("To undo, import the backup"),
        "the toast says how to undo"
    );
    f.settle();
    let listed = exports.list();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].made, Made::Backup);
    // Reset everything, after its confirmation: the comment stays.
    f.click("button:Reset All Settings\u{2026}");
    assert!(f.says("Reset all settings?"));
    f.click("button:Reset All");
    assert_eq!(f.file("ui/theme.toml"), "# Mine.\n");
    assert_eq!(exports.list().len(), 3, "another backup");
    // An export with a file its parser refuses: nothing is written, and
    // the dialog names the file in the parser's words.
    let bad = f.path("exports/settings-2000-01-01-000000.toml");
    std::fs::write(&bad, "[\"ui/motion.toml\"]\ntext = \"speed = -2\\n\"\n").unwrap();
    let before = (f.file("ui/theme.toml"), exports.list().len());
    f.click("button:Import\u{2026}");
    f.click("button:1 Jan 2000, 00:00");
    assert!(f.says("Not imported"), "a dialog says so");
    assert!(f.says("motion.toml"), "and names the file");
    assert_eq!((f.file("ui/theme.toml"), exports.list().len()), before);
}

#[test]
fn s65_about_names_the_release_as_the_release_commands_do() {
    let cargo_toml = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml");
    let text = std::fs::read_to_string(cargo_toml).expect("the workspace's manifest");
    let product = livspeil_release::Product::of_workspace(&text).expect("named");
    assert_eq!(product.version.to_string(), env!("CARGO_PKG_VERSION"));
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(STATE_FILE), "pane = \"about\"\n").unwrap();
    let mut f = fx_in(HostMode::Session, dir);
    f.open_settings();
    let shown = format!("\"{product}\"");
    assert!(f.says(&shown), "About shows {shown}");
}

#[test]
fn k56_the_launcher_says_only_installed_apps_cannot_start_in_the_demo() {
    // The demo starts no programs; its only apps are built in.
    let mut f = fx(HostMode::Augmented);
    f.key(&format!("{MOD}-space"));
    f.type_text("settings");
    assert!(!f.says("start only in nested"), "built-in apps start here");
    f.key("enter");
    assert_eq!(f.settings_windows().len(), 1, "and Settings does");
    // With an installed app among them, the note is for those.
    let foot = livspeil_apps::parse(
        "foot.desktop",
        "[Desktop Entry]\nType=Application\nName=Foot\nExec=foot\n",
    )
    .expect("an entry");
    f.m.set_apps(&mut f.h.app, Catalog::fixed(vec![foot]));
    f.key(&format!("{MOD}-space"));
    assert!(f.says("Installed apps start only in nested Live"));
}

#[test]
fn s68_the_dock_shows_settings_by_its_picture() {
    // No installed app is read from the disk: the picture is Livspeil's.
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    let button = f.find("dock:Settings").expect("its window's button");
    let at = f.h.app.visual_bounds(button).expect("drawn");
    let scene = f.h.scene().expect("a frame");
    let pictured = scene
        .commands
        .iter()
        .any(|c| matches!(c, livspeil_ui_core::PaintCmd::Image(i) if at.contains(i.rect.center())));
    assert!(pictured, "a picture, not the window's glyph");
}

#[test]
fn s69_the_search_field_shows_it_has_the_keyboard() {
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    let field = |f: &Fx| {
        let dump = f.h.app.dump_scene(f.h.scene().expect("a frame"));
        let line = dump
            .lines()
            .find(|l| l.trim_start().starts_with("quad settings-search"));
        line.expect("the field's frame").trim().to_owned()
    };
    let resting = field(&f);
    // Cmd or Ctrl+F gives it the keyboard, not from Tab: its frame says so.
    f.key("cmd-f");
    let focused = field(&f);
    assert_ne!(resting, focused, "its frame changes");
    // Typed, it has a button that empties it, which searches for nothing.
    f.type_text("scale");
    f.click("icon-button:Clear the search");
    assert!(!f.says("\"scale\""), "emptied");
    assert!(f.find("nav:appearance").is_some(), "the panes again");
}

impl Fx {
    /// The rect of the Settings window.
    fn window_rect(&self) -> Rect {
        let window = self.settings_windows()[0];
        let desktop = self.m.live.read(&self.h.app).desktop();
        desktop.surface(window).expect("its window").rect()
    }

    fn seen(&self, name: &str) -> livspeil_ui_layout::Rect {
        let id = self.find(name).unwrap_or_else(|| panic!("no {name}"));
        self.h.app.visual_bounds(id).expect("it is drawn")
    }

    fn drag(&mut self, from: livspeil_ui_layout::Point, by: (f32, f32)) {
        let to = livspeil_ui_layout::Point::new(from.x + by.0, from.y + by.1);
        self.h.drag(from, to, 8);
        self.settle();
    }
}

#[test]
fn s70_settings_is_one_bar_its_empty_space_moves_the_window() {
    use livspeil_ui_layout::Point;
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    let window = f.window_rect();
    let style = {
        let desktop = f.m.live.read(&f.h.app).desktop();
        desktop.surface(f.settings_windows()[0]).unwrap().style()
    };
    assert_eq!(style, livspeil_desk::WindowStyle::Unified);
    // One band: the search over the sidebar and the toolbar over the pane
    // are at the window's top, the sidebar its full height.
    let (band, search) = (f.seen("settings-bar"), f.seen("settings-search-band"));
    let sidebar = f.seen("settings-sidebar");
    assert!((band.y - window.y).abs() < 0.5 && (search.y - window.y).abs() < 0.5);
    assert!((band.height - search.height).abs() < 0.5);
    assert!((sidebar.height - window.height).abs() < 0.5, "{sidebar:?}");
    // The toolbar keeps Live's buttons free.
    let close = f.seen("button:Close");
    let pill = f.seen("host-pill");
    assert!(pill.right() < close.x - 30.0, "{pill:?} under {close:?}");
    // The empty space of the pane's toolbar moves the window, and the
    // sidebar's band too.
    let from = Point::new(band.x + band.width / 2.0, band.y + band.height / 2.0);
    f.drag(from, (-40.0, 30.0));
    let moved = f.window_rect();
    assert_eq!((moved.x, moved.y), (window.x - 40.0, window.y + 30.0));
    let search = f.seen("settings-search-band");
    f.h.advance(std::time::Duration::from_secs(1));
    f.drag(Point::new(search.x + 4.0, search.y + 3.0), (10.0, 10.0));
    let moved_again = f.window_rect();
    assert_eq!(
        (moved_again.x, moved_again.y),
        (moved.x + 10.0, moved.y + 10.0)
    );
    // A press on the search field gives it the keyboard and moves nothing.
    let field = f.seen("settings-search-band").center();
    f.h.advance(std::time::Duration::from_secs(1));
    f.drag(field, (30.0, 0.0));
    assert_eq!(f.window_rect(), moved_again);
}

#[test]
fn s71_with_the_buttons_at_the_start_the_search_keeps_their_place_free() {
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    std::fs::create_dir_all(f.path("desk")).unwrap();
    std::fs::write(
        f.path("desk/rules.toml"),
        "[window]\nbuttons = \"leading\"\n",
    )
    .unwrap();
    f.watch();
    let window = f.window_rect();
    let (close, arrange) = (f.seen("button:Close"), f.seen("button:Arrange"));
    let band = f.seen("settings-search-band");
    assert!(
        close.x < arrange.x && close.x - window.x < 12.0,
        "{close:?}"
    );
    // The search field starts after them, and takes the keyboard.
    f.h.click(arrange.right() + 20.0, band.y + band.height / 2.0);
    f.settle();
    let focused = f.h.app.focused().expect("the field has the keyboard");
    let field = f.h.app.visual_bounds(focused).expect("drawn");
    assert!(field.x > arrange.right(), "{field:?} under {arrange:?}");
    assert!(field.right() <= band.right(), "{field:?}");
    // The pane's toolbar reaches the window's end, with nothing kept free.
    let bar = f.seen("settings-bar");
    assert!((bar.right() - window.right()).abs() < 0.5, "{bar:?}");
    assert_eq!(f.window_rect(), window);
}

#[test]
fn s73_every_keycap_and_the_desktop_key_follow_the_app_s_labels() {
    use livspeil_ui_core::KeyLabels;
    let mut f = fx(HostMode::Augmented);
    f.open_settings();
    f.pane("keyboard");
    // As the host has it: symbols on macOS, words elsewhere, wherever the
    // build was made.
    f.h.app.set_key_labels(KeyLabels::Mac);
    f.settle();
    assert!(f.says("\u{2325} Option"), "the desktop key");
    assert!(f.says("\u{2325}F") && !f.says("Alt+F"), "the keycaps");
    f.h.app.set_key_labels(KeyLabels::Words);
    f.settle();
    assert!(f.says("Alt+F") && !f.says("\u{2325}"), "words throughout");
}
