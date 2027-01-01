// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window frame, the top strip and the launcher, rendered headless and
//! compared with `goldens/<name>.png` (plan sections J, J50, and K, K10).
//! `UPDATE_GOLDEN=1` accepts new pictures; look at them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use livspeil_apps::{AppEntry, Catalog, parse};
use livspeil_desk::{Command, Launch, Layout, Rect, Request, Rules, Size, SurfaceId};
use livspeil_live::{
    Blank, Client, ClientEvent, HostMode, Live, MOD, Mounted, Outbox, mount_for_mode,
};
use livspeil_shell::Clock;
use livspeil_shell::{IconLayout, Kept, Recents, load_icons};
use livspeil_ui_core::{App, Element, ImageData, TestHost, div};
use livspeil_ui_layout::Size as ViewSize;
use livspeil_ui_paint::PaintBridge;
use livspeil_ui_render::{
    AtlasStore, Color, DisplayList, FrameOptions, RgbaImage, encode, render_cpu_with,
};
use livspeil_ui_shot::{Tolerance, compare, read_png, shots_dir, write_png};
use livspeil_ui_text::FontSystem;
use livspeil_ui_theme::Theme;
use livspeil_ui_widgets::Env;

struct Fx {
    h: TestHost,
    m: Mounted,
    bridge: PaintBridge,
    atlases: AtlasStore,
    size: ViewSize,
}

/// The desktop in a window of `w` by `h` with `inset` kept free at the
/// top, after `setup` opened its windows.
fn fx(w: f32, h: f32, inset: f32, setup: impl FnOnce(&mut Live)) -> Fx {
    fx_in(HostMode::Augmented, w, h, inset, setup)
}

/// A family a golden chooses: a bundled mono under a name no machine has.
const TEST_MONO: &str = "Test Mono";

/// The bundled fonts and [`TEST_MONO`], the same on every machine.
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

/// The same, mounted for `mode`.
fn fx_in(mode: HostMode, w: f32, h: f32, inset: f32, setup: impl FnOnce(&mut Live)) -> Fx {
    fx_over(fonts, mode, w, h, inset, setup)
}

/// The same over the fonts `fonts` makes (one system to draw, one to
/// offer).
fn fx_over(
    fonts: fn() -> FontSystem,
    mode: HostMode,
    w: f32,
    h: f32,
    inset: f32,
    setup: impl FnOnce(&mut Live),
) -> Fx {
    let bridge = PaintBridge::new(fonts());
    let mut app = App::new();
    app.set_text_measurer(bridge.text.measurer());
    let env = Env::new(&mut app, fonts());
    let mut live = Live::new(Rect::new(0.0, inset, w, h - inset));
    setup(&mut live);
    let m = mount_for_mode(&mut app, &env, live, inset, mode);
    // Always the same minute.
    let clock = Clock::stopped((2026, 12, 26, 14, 5)).expect("a time");
    m.shell.set_clock(&mut app, clock);
    let size = ViewSize::new(w, h);
    let mut h = TestHost::new(app, size);
    h.run_until_idle(1000);
    Fx {
        h,
        m,
        bridge,
        atlases: AtlasStore::default(),
        size,
    }
}

impl Fx {
    fn id(&self, title: &str) -> SurfaceId {
        let desktop = self.m.live.read(&self.h.app).desktop();
        desktop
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
        self.h.run_until_idle(2000);
    }

    fn place(&mut self, title: &str, rect: Rect) {
        let surface = self.id(title);
        self.command(Command::Place { surface, rect });
    }

    /// Draw a frame now: its scene and its picture.
    fn shot(&mut self) -> (livspeil_ui_core::Scene, RgbaImage) {
        self.h.app.request_frame();
        self.h.step();
        let scene = self.h.scene().expect("a frame").clone();
        let image = self.picture(&scene);
        (scene, image)
    }

    /// Compare the window with `goldens/<name>.png`.
    fn golden(&mut self, name: &str) {
        let (_, image) = self.shot();
        check(name, &image);
    }

    /// `scene` drawn on the CPU.
    fn picture(&mut self, scene: &livspeil_ui_core::Scene) -> RgbaImage {
        let mut list = DisplayList::new();
        self.bridge.text.width_slack = 1.0;
        let atlas = self.bridge.paint_scene(scene, 1.0, &mut list).unwrap();
        let options = FrameOptions {
            width: self.size.width as u32,
            height: self.size.height as u32,
            scale: 1.0,
            clear: Color::BLACK,
        };
        self.atlases.apply_all(&atlas).unwrap();
        render_cpu_with(&encode(&list, options).unwrap(), &self.atlases)
    }
}

/// Compare `image` with `goldens/<name>.png`.
fn check(name: &str, image: &RgbaImage) {
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("goldens")
        .join(format!("{name}.png"));
    let actual = shots_dir().join(format!("live-{name}.actual.png"));
    write_png(&actual, image).unwrap();
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        write_png(&golden, image).unwrap();
        return;
    }
    let expected = read_png(&golden).unwrap_or_else(|e| panic!("{e}"));
    let result = compare(image, &expected, Tolerance::CPU);
    assert!(
        result.passed,
        "{name} differs from its golden; see {}",
        actual.display()
    );
}

/// A program with two windows; the second does not take the focus, so it
/// asks for attention.
struct Pair;

impl Client for Pair {
    fn start(&mut self, out: &mut Outbox) {
        for title in ["Unfocused window", "Asks for attention"] {
            out.send(Request::OpenWindow {
                title: title.into(),
                app_id: "test.pair".into(),
                size: Size::new(300.0, 200.0),
                style: livspeil_desk::WindowStyle::Framed,
            });
        }
    }

    fn event(&mut self, _: ClientEvent, _: &mut Outbox) {}

    fn content(&mut self, _: SurfaceId, _: &Theme) -> Element {
        div()
    }
}

/// A program with one window drawn as a Wayland window is: its picture
/// (surface 42) at `size`, in a clipped box.
struct Pictured(f32, f32);

impl Client for Pictured {
    fn start(&mut self, out: &mut Outbox) {
        out.send(Request::OpenWindow {
            title: "Pictured".into(),
            app_id: "test.pictured".into(),
            size: Size::new(300.0, 200.0),
            style: livspeil_desk::WindowStyle::Framed,
        });
    }

    fn event(&mut self, _: ClientEvent, _: &mut Outbox) {}

    fn content(&mut self, _: SurfaceId, _: &Theme) -> Element {
        div().w_full().h_full().clip().child(
            div()
                .absolute(livspeil_ui_layout::Rect::new(0.0, 0.0, self.0, self.1))
                .surface(livspeil_ui_core::SurfaceId(42)),
        )
    }
}

/// A program with one window whose content is opaque and light, as an
/// app's picture is: it fills the content to the window's edges.
struct Opaque;

impl Client for Opaque {
    fn start(&mut self, out: &mut Outbox) {
        out.send(Request::OpenWindow {
            title: "Opaque".into(),
            app_id: "test.opaque".into(),
            size: Size::new(300.0, 200.0),
            style: livspeil_desk::WindowStyle::Framed,
        });
    }

    fn event(&mut self, _: ClientEvent, _: &mut Outbox) {}

    fn content(&mut self, _: SurfaceId, _: &Theme) -> Element {
        div()
            .w_full()
            .h_full()
            .bg(livspeil_ui_theme::Color::oklch(0.85, 0.0, 0.0, 1.0))
    }
}

mod films;

const LONG: &str = "A focused window whose title is much too long for its title bar";

#[test]
fn j50_frames() {
    let mut f = fx(760.0, 480.0, 0.0, |live| {
        live.launch(Launch::User, Box::new(Pair)).unwrap();
        live.launch(Launch::User, Box::new(Blank::new(LONG)))
            .unwrap();
    });
    f.place("Unfocused window", Rect::new(24.0, 24.0, 340.0, 200.0));
    f.place("Asks for attention", Rect::new(24.0, 256.0, 340.0, 200.0));
    f.place(LONG, Rect::new(396.0, 24.0, 340.0, 200.0));
    let long = f.id(LONG);
    f.command(Command::Focus(long));
    f.golden("frames");
}

#[test]
fn j50_frame_with_its_arrange_menu() {
    let mut f = fx(760.0, 520.0, 0.0, |live| {
        live.launch(Launch::User, Box::new(Blank::new("Window 1")))
            .unwrap();
    });
    f.place("Window 1", Rect::new(24.0, 24.0, 520.0, 300.0));
    let window = f.h.app.find("window:Window 1").unwrap();
    let arrange = window.child("buttons").child("Arrange");
    let c = f.h.app.visual_bounds(arrange).unwrap().center();
    f.h.pointer_move(c.x, c.y);
    f.h.advance(Duration::from_millis(1000));
    assert!(f.h.app.find("menu-level-0").is_some());
    f.golden("frame-menu");
}

/// The top strip under the macOS traffic lights, with `count` workspaces
/// and the third (if any) holding a window that asks for attention.
fn strip(width: f32, count: usize, tiled: bool) -> Fx {
    let mut f = fx(width, 240.0, 28.0, |live| {
        let rules =
            Rules::parse("[[rule]]\nmatch = { title = \"Mail\" }\nworkspace = 3\n").unwrap();
        live.set_rules(rules);
    });
    for _ in 1..count {
        f.command(Command::AddWorkspace);
    }
    f.command(Command::ShowWorkspace(0));
    if tiled {
        f.command(Command::SetLayout(Layout::Dwindle));
    }
    let live = f.m.live;
    live.update(&mut f.h.app, |l, cx| {
        cx.notify();
        l.launch(Launch::User, Box::new(Blank::new("Mail")))
            .unwrap();
    });
    f.h.run_until_idle(2000);
    // Only the top of it is looked at.
    f.size = ViewSize::new(width, 64.0);
    f
}

#[test]
fn j50_top_strip() {
    strip(640.0, 3, true).golden("strip-3");
    strip(1000.0, 32, false).golden("strip-32-dots");
    strip(480.0, 32, false).golden("strip-32-count");
}

/// The menubar with its Window menu open, over tiles on one of three
/// workspaces.
#[test]
fn j91_menubar() {
    let mut f = strip(900.0, 3, true);
    f.h.app.set_viewport(ViewSize::new(900.0, 560.0));
    f.size = ViewSize::new(900.0, 560.0);
    f.h.run_until_idle(100);
    let live = f.m.live;
    live.update(&mut f.h.app, |l, cx| {
        cx.notify();
        for title in ["Notes", "Letters"] {
            l.launch(Launch::User, Box::new(Blank::new(title))).unwrap();
        }
    });
    f.h.run_until_idle(2000);
    let title = f.h.app.find("menubar:Window").expect("the Window menu");
    let at = f.h.app.visual_bounds(title).expect("on the bar").center();
    f.h.click(at.x, at.y);
    f.h.run_until_idle(2000);
    f.golden("menubar");
}

/// The desktop with a window that has menus (the sample's), one of them open.
fn with_menus(width: f32, menu: &str) -> Fx {
    let mut f = fx(width, 420.0, 0.0, |live| {
        live.launch(Launch::User, Box::new(Blank::new("Notes")))
            .unwrap();
    });
    let (menus, server) = livspeil_app_menus::pair(|| {});
    f.m.shell.set_app_menus(&mut f.h.app, menus);
    livspeil_live::sample_menus::Sample::default().answer_all(&server);
    f.m.shell.hear_app_menus(&mut f.h.app);
    f.h.run_until_idle(100);
    let title = f.h.app.find(&format!("menubar:{menu}")).expect("a menu");
    let at = f.h.app.visual_bounds(title).expect("on the bar").center();
    f.h.click(at.x, at.y);
    f.h.run_until_idle(2000);
    f
}

/// The menus of the app with the keyboard in the menubar, and those that do
/// not fit in one.
#[test]
fn j97_app_menus() {
    with_menus(900.0, "Edit").golden("app-menus");
    with_menus(560.0, "…").golden("app-menus-folded");
}

#[test]
fn j50_notice() {
    let mut f = fx(640.0, 420.0, 0.0, |live| {
        live.command(Command::SetLayout(Layout::Dwindle)).unwrap();
        for n in 1..=4 {
            live.launch(Launch::User, Box::new(Blank::new(format!("Window {n}"))))
                .unwrap();
        }
    });
    let words = "Maximum number of windows in tiling mode reached";
    for _ in 0..12 {
        if f.h.app.dump_scene(f.h.scene().unwrap()).contains(words) {
            break;
        }
        f.h.key(&format!("{MOD}-enter"));
        for _ in 0..3 {
            f.h.step();
        }
    }
    // The windows settle; the notice stays a while longer.
    for _ in 0..60 {
        f.h.step();
    }
    assert!(f.h.app.dump_scene(f.h.scene().unwrap()).contains(words));
    f.golden("notice");
}

/// The desktop with two windows and a few installed apps; `hooked`: apps
/// can start (nested Live).
fn with_apps(w: f32, h: f32, recent: &[&str], hooked: bool) -> Fx {
    let mut f = fx(w, h, 0.0, |live| {
        for title in ["Window 1", "Window 2"] {
            live.launch(Launch::User, Box::new(Blank::new(title)))
                .unwrap();
        }
    });
    f.place("Window 1", Rect::new(24.0, 40.0, 380.0, 260.0));
    f.place("Window 2", Rect::new(300.0, 200.0, 420.0, 280.0));
    let entries = [
        (
            "alacritty",
            "Name=Alacritty\nGenericName=Terminal\nExec=alacritty\n",
        ),
        (
            "firefox",
            "Name=Firefox\nGenericName=Web Browser\nExec=firefox %u\n",
        ),
        ("foot", "Name=Foot\nGenericName=Terminal\nExec=foot\n"),
        (
            "htop",
            "Name=htop\nGenericName=Process Viewer\nExec=htop\nTerminal=true\n",
        ),
        (
            "nautilus",
            "Name=Files\nGenericName=File Manager\nExec=nautilus\n",
        ),
        (
            "gimp",
            "Name=GNU Image Manipulation Program\nGenericName=Image Editor\nExec=gimp\n",
        ),
        (
            "thunderbird",
            "Name=Thunderbird\nGenericName=Mail Client\nExec=thunderbird\n",
        ),
        (
            "code",
            "Name=Visual Studio Code\nGenericName=Text Editor\nExec=code\n",
        ),
        (
            "mpv",
            "Name=mpv Media Player\nExec=mpv\nCategories=AudioVideo;Audio;Video;Player;TV;\n",
        ),
        ("vkcube", "Name=Vulkan Cube\nExec=vkcube --wsi wayland\n"),
    ];
    let apps: Vec<_> = entries
        .iter()
        .map(|(id, body)| {
            let text = format!("[Desktop Entry]\nType=Application\nIcon={id}\n{body}");
            parse(&format!("{id}.desktop"), &text).unwrap()
        })
        .collect();
    let shell = f.m.shell;
    shell.set_icons(&mut f.h.app, logos(&apps));
    f.m.set_apps(&mut f.h.app, Catalog::fixed(apps));
    let recent = recent.iter().map(|s| (*s).to_owned()).collect();
    shell.set_recents(&f.h.app, Recents::new(recent));
    if hooked {
        let live = f.m.live;
        live.update(&mut f.h.app, |l, _| l.start_apps_with(|_| Ok(())));
    }
    f
}

/// The launcher, open over it.
fn launcher(recent: &[&str], hooked: bool) -> Fx {
    let mut f = with_apps(760.0, 520.0, recent, hooked);
    f.h.key(&format!("{MOD}-space"));
    f.h.run_until_idle(2000);
    assert!(f.m.shell.shows_launcher(&f.h.app));
    f
}

/// A logo for each of `apps`, installed as apps install theirs: a drawing,
/// each in a color and shape of its own. Vulkan Cube and mpv have none: mpv
/// is drawn by Livspeil's picture of its kind (a player of audio), Vulkan
/// Cube, of no kind Livspeil draws, by a window.
fn logos(apps: &[AppEntry]) -> HashMap<String, ImageData> {
    let data = tempfile::tempdir().unwrap();
    let folder = data.path().join("icons/hicolor/scalable/apps");
    std::fs::create_dir_all(&folder).unwrap();
    let drawn = [
        ("alacritty", "#f0a030", "M32 4 60 60H46L32 30 18 60H4z"),
        (
            "firefox",
            "#ff6a2b",
            "M32 4a28 28 0 1 0 .1 0zM32 20a12 12 0 1 1-.1 0z",
        ),
        ("foot", "#5a8dee", "M8 8h48v48H8z"),
        (
            "htop",
            "#4caf50",
            "M6 40h12v18H6zM26 22h12v36H26zM46 6h12v52H46z",
        ),
        ("nautilus", "#4a90d9", "M4 12h22l6 8h28v34H4z"),
        ("gimp", "#a08060", "M32 6 58 32 32 58 6 32z"),
        ("thunderbird", "#2a6fdb", "M4 14h56v36H4z"),
        ("code", "#23a9f2", "M44 4 60 12v40l-16 8L4 32z"),
    ];
    for (name, color, shape) in drawn {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><path fill="{color}" d="{shape}"/></svg>"#
        );
        std::fs::write(folder.join(format!("{name}.svg")), svg).unwrap();
    }
    let layout = IconLayout::new(24.0, 2.0, &livspeil_ui_theme::Theme::default());
    load_icons(apps, &[data.path().to_owned()], layout)
}

#[test]
fn k10_launcher() {
    // Nothing typed: the recent apps first, the first selected.
    launcher(&["foot.desktop", "firefox.desktop"], true).golden("launcher-recent");
    // A query, in augmented Live: it says apps start only nested.
    let mut f = launcher(&[], false);
    f.h.type_text("te");
    f.h.key("down");
    f.h.run_until_idle(2000);
    f.golden("launcher-query");
}

#[test]
fn j102_dock() {
    let mut f = with_apps(1000.0, 700.0, &["foot.desktop"], true);
    let kept = ["firefox", "nautilus", "thunderbird", "code", "vkcube"];
    let kept = kept.iter().map(|id| format!("{id}.desktop")).collect();
    let shell = f.m.shell;
    shell.set_kept(&mut f.h.app, Kept::new(kept));
    f.command(Command::SetLayout(Layout::Dwindle));
    f.golden("dock");
    let press = |f: &mut Fx, name: &str| {
        let found = f.h.app.find(name).unwrap_or_else(|| panic!("no {name}"));
        let at = f.h.app.visual_bounds(found).unwrap().center();
        f.h.click(at.x, at.y);
        f.h.pointer_move(4.0, 400.0);
        f.h.run_until_idle(2000);
    };
    press(&mut f, "dock-expand");
    f.golden("dock-board");
    press(&mut f, "dock-find");
    f.h.type_text("te");
    f.h.run_until_idle(2000);
    f.golden("dock-search");
}

#[test]
fn r10_release_offer() {
    use livspeil_live::releases::{self, ReleaseMonitor, Restart};
    // A store in a temporary folder: the running release and a newer one.
    let root = tempfile::tempdir().unwrap();
    let release = |id: &str, candidate: u32, date: &str, changes: &[&str]| {
        let dir = root.path().join("releases").join(id);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let manifest = livspeil_release::Manifest {
            id: id.into(),
            commit: id.rsplit('-').next().unwrap().into(),
            version: Some("0.1.2".parse().unwrap()),
            name: Some("Eden".parse().unwrap()),
            candidate: Some(candidate),
            source: None,
            tag: None,
            date: date.into(),
            previous: None,
            dirty: false,
            changes: changes.iter().map(|s| (*s).to_owned()).collect(),
        };
        std::fs::write(dir.join("manifest.toml"), manifest.to_toml()).unwrap();
        std::fs::write(dir.join("bin/livspeil-live"), "a release's program").unwrap();
    };
    let old = "20261205-1000-aaaaaaaa";
    release(old, 1, "2026-12-05T10:00:00+04:00", &[]);
    release(
        "20261205-2140-bbbbbbbb",
        2,
        "2026-12-05T21:40:00+04:00",
        &[
            "live: X11 menus and tooltips as overlays",
            "widgets: a toast may offer two actions",
            "floor: clippy fixes in the XWayland code",
        ],
    );
    let exe = root
        .path()
        .join("releases")
        .join(old)
        .join("bin/livspeil-live");
    let monitor = std::rc::Rc::new(std::cell::RefCell::new(
        ReleaseMonitor::for_executable(&exe).expect("a release"),
    ));
    let mut f = fx(760.0, 520.0, 0.0, |l| {
        l.launch(Launch::User, Box::new(Blank::new("Window 1")))
            .unwrap();
    });
    let restart: Restart = std::rc::Rc::new(|_| {});
    releases::check(&mut f.h.app, f.m.toasts, &monitor, true, &restart);
    f.h.run_until_idle(2000);
    f.golden("release-offer");
}

#[test]
fn t40_seat_pointer() {
    // On the seat Live draws the pointer, over a window and the backdrop.
    let mut f = fx_in(HostMode::Session, 320.0, 220.0, 0.0, |l| {
        l.launch(Launch::User, Box::new(Blank::new("Window 1")))
            .unwrap();
    });
    f.place("Window 1", Rect::new(20.0, 30.0, 200.0, 150.0));
    f.h.pointer_move(120.0, 100.0);
    f.h.run_until_idle(1000);
    assert!(f.h.app.find("pointer").is_some(), "drawn on the seat");
    f.golden("seat-pointer");
    // A window of the outer desktop has its own pointer: Live draws none.
    let nested = fx_in(HostMode::Nested, 320.0, 220.0, 0.0, |_| {});
    assert!(nested.h.app.find("pointer").is_none());
}

#[test]
fn t41_super_shift_q_leaves_the_seat_only() {
    let mut seat = fx_in(HostMode::Session, 320.0, 220.0, 0.0, |_| {});
    seat.h.key("super-shift-q");
    seat.h.run_until_idle(100);
    assert!(seat.m.live.read(&seat.h.app).quit_requested());
    let mut nested = fx_in(HostMode::Nested, 320.0, 220.0, 0.0, |_| {});
    nested.h.key("alt-shift-q");
    nested.h.key("super-shift-q");
    nested.h.run_until_idle(100);
    assert!(!nested.m.live.read(&nested.h.app).quit_requested());
}

#[test]
fn t47_cursor_plane_picture() {
    // The arrow the cursor plane shows at scale 2, over mid-grey (the
    // plane's pixels are premultiplied: grey shows where it is clear).
    let app = App::new();
    let colors = *app.theme().colors();
    let (pixels, hotspot) =
        livspeil_live::pointer::cursor_image(2.0, colors.surface[0], colors.text_primary, (64, 64))
            .expect("fits a 64-pixel plane");
    assert_eq!(hotspot, (6, 3));
    let mut image = RgbaImage::new(64, 64);
    for (out, p) in image.data.chunks_mut(4).zip(pixels.chunks(4)) {
        let under = 128.0 * (1.0 - f32::from(p[3]) / 255.0);
        // B, G, R, A to R, G, B, A.
        for (o, c) in out.iter_mut().zip([p[2], p[1], p[0]]) {
            *o = (f32::from(c) + under).round().min(255.0) as u8;
        }
        out[3] = 255;
    }
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("goldens/seat-cursor.png");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        write_png(&golden, &image).unwrap();
        return;
    }
    let expected = read_png(&golden).unwrap_or_else(|e| panic!("{e}"));
    assert!(compare(&image, &expected, Tolerance::CPU).passed);
}

/// The frame before with only the damage taken from the frame after is
/// the frame after: on real desktop changes, the damage covers every pixel
/// that changed (spec slice T3).
#[test]
fn t48_damage_covers_every_change() {
    use livspeil_ui_core::{Damage, DamageTracker};
    let mut f = fx(760.0, 520.0, 0.0, |l| {
        for title in ["Window 1", "Window 2"] {
            l.launch(Launch::User, Box::new(Blank::new(title))).unwrap();
        }
    });
    f.place("Window 1", Rect::new(20.0, 40.0, 300.0, 200.0));
    f.place("Window 2", Rect::new(400.0, 200.0, 300.0, 200.0));
    let mut tracker = DamageTracker::new();
    let (scene, mut before) = f.shot();
    assert_eq!(tracker.damage(&scene, f.size, |_| false), Damage::Full);
    let (m, same) = (f.m.clone(), f.m.clone());
    let toasts = f.m.toasts;
    type Change = Box<dyn Fn(&mut Fx)>;
    let changes: Vec<(&str, Change)> = vec![
        ("nothing", Box::new(|_: &mut Fx| {})),
        (
            "a move",
            Box::new(|f: &mut Fx| f.place("Window 1", Rect::new(60.0, 90.0, 300.0, 200.0))),
        ),
        (
            "a raise",
            Box::new(|f: &mut Fx| {
                let id = f.id("Window 1");
                f.command(Command::Focus(id));
            }),
        ),
        (
            "the launcher",
            Box::new(move |f: &mut Fx| {
                m.show_launcher(&mut f.h.app, true);
                f.h.run_until_idle(2000);
            }),
        ),
        (
            "its close",
            Box::new(move |f: &mut Fx| {
                same.show_launcher(&mut f.h.app, false);
                f.h.run_until_idle(2000);
            }),
        ),
        (
            "a toast",
            Box::new(move |f: &mut Fx| {
                livspeil_ui_widgets::Toasts::show(
                    toasts,
                    &mut f.h.app,
                    livspeil_ui_widgets::Toast::new("Saved").sticky(),
                );
                f.h.run_until_idle(2000);
            }),
        ),
        (
            "a close",
            Box::new(|f: &mut Fx| {
                let id = f.id("Window 2");
                f.command(Command::Close(id));
            }),
        ),
    ];
    for (name, change) in changes {
        change(&mut f);
        let (scene, after) = f.shot();
        let damage = tracker.damage(&scene, f.size, |_| false);
        let Damage::Rects(rects) = &damage else {
            panic!("{name}: full damage");
        };
        if name == "nothing" {
            assert!(rects.is_empty(), "nothing changed, yet {rects:?}");
        }
        let mut patched = before.clone();
        for r in rects {
            let (x0, y0) = (r.x.floor() as u32, r.y.floor() as u32);
            let (x1, y1) = (
                (r.right().ceil() as u32).min(after.width),
                (r.bottom().ceil() as u32).min(after.height),
            );
            for y in y0..y1 {
                for x in x0..x1 {
                    let at = ((y * after.width + x) * 4) as usize;
                    patched.data[at..at + 4].copy_from_slice(&after.data[at..at + 4]);
                }
            }
        }
        let differ = patched
            .data
            .chunks(4)
            .zip(after.data.chunks(4))
            .filter(|(a, b)| a.iter().zip(b.iter()).any(|(p, q)| p.abs_diff(*q) > 2))
            .count();
        let area: f32 = rects.iter().map(|r| r.width * r.height).sum();
        eprintln!(
            "{name}: {} rects, {:.0}% of the screen, {differ} pixels missed",
            rects.len(),
            100.0 * area / (f.size.width * f.size.height)
        );
        assert_eq!(
            differ, 0,
            "{name}: the damage misses {differ} changed pixels"
        );
        before = after;
    }
}

/// Direct scanout's choice on real desktop scenes (spec slice T3): a
/// fullscreen window with the pointer on its plane is the whole screen;
/// the pointer drawn, the launcher, a toast, or the window not fullscreen
/// stop that.
#[test]
fn t49_a_fullscreen_window_covers_the_screen_alone() {
    use livspeil_ui_core::covering_surface;
    let mut f = fx_in(HostMode::Session, 760.0, 520.0, 0.0, |l| {
        l.launch(Launch::User, Box::new(Pictured(760.0, 520.0)))
            .unwrap();
    });
    let window = f.id("Pictured");
    let id = livspeil_ui_core::SurfaceId(42);
    let live = f.m.live;
    let covering = |f: &mut Fx| {
        f.h.run_until_idle(3000);
        let (scene, _) = f.shot();
        covering_surface(&scene, f.size)
    };
    // Placed: not the whole screen.
    f.place("Pictured", Rect::new(20.0, 40.0, 300.0, 200.0));
    live.update(&mut f.h.app, |l, cx| {
        l.set_hardware_pointer(true);
        cx.notify();
    });
    assert_eq!(covering(&mut f), None, "a placed window");
    f.command(Command::ToggleFullscreen(window));
    assert_eq!(
        covering(&mut f),
        Some(id),
        "fullscreen, the pointer on its plane"
    );
    // The pointer drawn into the frame is over it.
    live.update(&mut f.h.app, |l, cx| {
        l.set_hardware_pointer(false);
        cx.notify();
    });
    f.h.pointer_move(120.0, 100.0);
    assert_eq!(covering(&mut f), None, "the pointer drawn");
    live.update(&mut f.h.app, |l, cx| {
        l.set_hardware_pointer(true);
        cx.notify();
    });
    assert_eq!(covering(&mut f), Some(id));
    // Something of Live's over it.
    let toasts = f.m.toasts;
    let toast = livspeil_ui_widgets::Toasts::show(
        toasts,
        &mut f.h.app,
        livspeil_ui_widgets::Toast::new("Saved").sticky(),
    );
    assert_eq!(covering(&mut f), None, "a toast");
    livspeil_ui_widgets::Toasts::dismiss(toasts, &mut f.h.app, toast);
    assert_eq!(covering(&mut f), Some(id), "the toast gone");
    let m = f.m.clone();
    m.show_launcher(&mut f.h.app, true);
    assert_eq!(covering(&mut f), None, "the launcher");
    m.show_launcher(&mut f.h.app, false);
    assert_eq!(covering(&mut f), Some(id), "the launcher closed");
    // Fullscreen no more.
    f.command(Command::ToggleFullscreen(window));
    assert_eq!(covering(&mut f), None, "back in place");
}

/// The window's border goes all round, over an app's opaque content too,
/// not only along the title bar.
#[test]
fn t42_the_border_goes_over_an_apps_content() {
    let mut f = fx(360.0, 260.0, 0.0, |l| {
        l.launch(Launch::User, Box::new(Opaque)).unwrap();
    });
    f.place("Opaque", Rect::new(30.0, 30.0, 300.0, 200.0));
    f.h.run_until_idle(2000);
    f.golden("window-border-over-content");
}

/// A27 and A28: the Debug mode, the desktop shrunk to the bottom-left with
/// the top panel over it and the side panel's Desktop report beside it;
/// then a window selected and the viewport bar's Pick on (A29 slice 7).
#[test]
fn a28_debug_mode() {
    let mut f = fx(1280.0, 800.0, 0.0, |live| {
        live.launch(Launch::User, Box::new(Blank::new("Window 1")))
            .unwrap();
    });
    f.place("Window 1", Rect::new(80.0, 80.0, 640.0, 400.0));
    assert!(
        f.h.app.dispatch_action("mode.debug"),
        "the mode's key is heard"
    );
    f.h.advance(Duration::from_millis(1500));
    assert!(f.h.app.find("debug-side").is_some());
    f.golden("debug-mode");
    // The window's row selected: highlighted, and the window outlined.
    let bits = f.id("Window 1").bits();
    let row = f.h.app.find(&format!("about:Surface({bits})")).unwrap();
    let c = f.h.app.visual_bounds(row).unwrap().center();
    f.h.click(c.x, c.y);
    f.h.advance(Duration::from_millis(500));
    assert!(f.h.app.find("debug-selection").is_some());
    // And Pick on: its filled icon on the lighter pill.
    let pick = f.h.app.find("icon-button:Pick").unwrap();
    let c = f.h.app.visual_bounds(pick).unwrap().center();
    f.h.click(c.x, c.y);
    f.h.advance(Duration::from_millis(500));
    assert!(f.h.app.find("icon:filled/bx-cursor-click").is_some());
    f.golden("debug-mode-selected");
    // Window drawing (A29 slice 7c): outlines, then content only with
    // labels.
    let choose = |f: &mut Fx, name: &str| {
        let toggle = f.h.app.find(&format!("icon-button:{name}")).unwrap();
        let c = f.h.app.visual_bounds(toggle).unwrap().center();
        f.h.click(c.x, c.y);
        f.h.advance(Duration::from_millis(500));
    };
    choose(&mut f, "Pick");
    choose(&mut f, "Window outlines");
    f.golden("debug-outlines");
    choose(&mut f, "Window content only");
    choose(&mut f, "Window labels");
    f.golden("debug-content-labelled");
}

/// The demo, the size of the owner's reference renders, with Settings
/// opened from the launcher on `pane`, over the files of `dir`.
fn settings(dir: &std::path::Path, pane: &str) -> Fx {
    settings_in(HostMode::Augmented, dir, pane)
}

/// The same, mounted for `mode`.
fn settings_in(mode: HostMode, dir: &std::path::Path, pane: &str) -> Fx {
    settings_over(fonts, mode, dir, pane)
}

/// The same over the fonts `fonts` makes.
fn settings_over(
    fonts: fn() -> FontSystem,
    mode: HostMode,
    dir: &std::path::Path,
    pane: &str,
) -> Fx {
    use livspeil_live::config::ConfigFiles;
    use livspeil_live::settings::{STATE_FILE, builtin};
    use livspeil_live::settings_store::SettingsStore;
    let files = ConfigFiles {
        ui: Some(dir.join("ui")),
        rules: Some(dir.join("desk/rules.toml")),
        seat: Some(dir.join("desk/seat.toml")),
    };
    let state = dir.join(STATE_FILE);
    std::fs::write(&state, format!("pane = \"{pane}\"\n")).unwrap();
    let store = SettingsStore::new(files);
    let mut f = fx_over(fonts, mode, 1280.0, 820.0, 0.0, |live| {
        live.add_builtin(builtin(store, Some(state)));
        // On the seat the cursor plane draws the pointer.
        live.set_hardware_pointer(mode == HostMode::Session);
    });
    f.m.set_apps(&mut f.h.app, Catalog::fixed(Vec::new()));
    // The seat's desktop key is Super; a window's is Option.
    let desktop = if mode == HostMode::Session {
        "super"
    } else {
        MOD
    };
    f.h.key(&format!("{desktop}-space"));
    f.h.run_until_idle(2000);
    f.h.type_text("settings");
    f.h.key("enter");
    f.h.run_until_idle(2000);
    f
}

#[test]
fn s30_settings_appearance_dark_and_light() {
    let dir = tempfile::tempdir().unwrap();
    settings(dir.path(), "appearance").golden("settings-appearance-dark");
    // Light, as its file says and as Live applies it.
    std::fs::create_dir_all(dir.path().join("ui")).unwrap();
    let light = "scheme = \"light\"\n";
    std::fs::write(dir.path().join("ui/theme.toml"), light).unwrap();
    let mut f = settings(dir.path(), "appearance");
    f.h.app.set_theme(Theme::parse(light).unwrap());
    f.h.run_until_idle(2000);
    f.golden("settings-appearance-light");
}

/// Settings on Appearance over `theme` (the monospaced role set to
/// [`TEST_MONO`]): its Font group is in view.
fn font_group(dir: &std::path::Path, theme: &str) -> Fx {
    std::fs::create_dir_all(dir.join("ui")).unwrap();
    let theme = format!("{theme}[fonts.mono]\nfamily = \"{TEST_MONO}\"\n");
    std::fs::write(dir.join("ui/theme.toml"), &theme).unwrap();
    let mut f = settings(dir, "appearance");
    f.h.app.set_theme(Theme::parse(&theme).unwrap());
    f.h.run_until_idle(2000);
    assert!(f.h.app.find("setting:theme.fonts.sans").is_some());
    f
}

#[test]
fn s77_settings_font_group_dark_and_light() {
    let dir = tempfile::tempdir().unwrap();
    font_group(dir.path(), "").golden("settings-fonts-dark");
    let dir = tempfile::tempdir().unwrap();
    font_group(dir.path(), "scheme = \"light\"\n").golden("settings-fonts-light");
}

#[test]
fn s78_settings_font_menu_open() {
    let dir = tempfile::tempdir().unwrap();
    let mut f = font_group(dir.path(), "");
    press_named(&mut f, "font-menu:theme.fonts.sans");
    assert!(
        f.h.app.find("font:Livspeil default").is_some(),
        "the menu is open"
    );
    f.golden("settings-fonts-menu");
}

/// As many families as the owner's Mac has (469), each a copy of the
/// bundled mono under its own long name, so each draws its own glyphs.
fn many_fonts() -> FontSystem {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/fonts/geist-mono/GeistMono[wght].ttf");
    let data = std::fs::read(file).expect("the bundled mono");
    let mut fonts = FontSystem::test();
    for i in 0..MANY_FAMILIES {
        fonts
            .register_font_data_as(data.clone(), &format!("Installed Family Number {i:03}"))
            .expect("it reads");
    }
    fonts
}

/// The families on the owner's Mac (A139).
const MANY_FAMILIES: usize = 469;

/// The Interface menu over hundreds of families draws a whole frame: only
/// the rows in view are built and drawn, and the glyphs fit (A139).
#[test]
fn s79_settings_font_menu_over_hundreds_of_families() {
    let dir = tempfile::tempdir().unwrap();
    let mut f = settings_over(many_fonts, HostMode::Augmented, dir.path(), "appearance");
    press_named(&mut f, "font-menu:theme.fonts.sans");
    assert!(
        f.h.app.find("font:Livspeil default").is_some(),
        "the menu is open"
    );
    let (_, image) = f.shot();
    let rows = (0..MANY_FAMILIES)
        .filter(|i| {
            f.h.app
                .find(&format!("font:Installed Family Number {i:03}"))
                .is_some()
        })
        .count();
    assert!(rows < 20, "{rows} rows built, only those in view should be");
    let text = f.bridge.text.stats();
    assert_eq!(
        (text.atlas_side, text.overflowed),
        (livspeil_ui_paint::DEFAULT_ATLAS_SIZE, 0),
        "the glyphs in view fit the first atlas"
    );
    check("settings-fonts-many", &image);
}

#[test]
fn s31_settings_displays_locked_in_the_demo() {
    let dir = tempfile::tempdir().unwrap();
    settings(dir.path(), "displays").golden("settings-displays-demo");
}

#[test]
fn s37_settings_in_a_narrow_window() {
    let dir = tempfile::tempdir().unwrap();
    // On the seat, which names the desktop key alike on every system.
    let mut f = settings_in(HostMode::Session, dir.path(), "keyboard");
    f.place("Keyboard", Rect::new(40.0, 60.0, 620.0, 520.0));
    // The pane's head: its title beside its tile, its intro wrapped
    // inside the window.
    let at = |f: &Fx, id: livspeil_ui_core::ElementId| f.h.app.bounds(id).expect("laid out");
    let head = f.h.app.find("pane-head").expect("the head");
    let (tile, title, intro) = (
        at(&f, head.child("icon")),
        at(&f, head.child("words").child("title")),
        at(&f, head.child("words").child("intro")),
    );
    assert_eq!(tile.width, 56.0, "the tile keeps its side");
    assert!(title.x >= tile.right(), "{title:?} beside {tile:?}");
    assert!(intro.right() <= 660.0, "{intro:?} inside the window");
    assert!(intro.height > title.height, "the intro wraps: {intro:?}");
    f.golden("settings-keyboard-narrow");
}

/// Two rules, as the owner's prototype shows them.
const RULES: &str = "[[rule]]\nmatch = { app_id = \"terminal\" }\nstate = \"tiled\"\nworkspace = 2\n\n[[rule]]\nmatch = { title = \"Picture in picture*\" }\nstate = \"floating\"\nsize = [480, 270]\nlayer = \"pinned\"\n";

/// Settings on Desktop & Windows over `RULES`, the second rule's sheet
/// open; in light when `light`, and in dark the list with the second rule
/// selected first.
fn rule_sheet(dir: &std::path::Path, light: bool) -> Fx {
    std::fs::create_dir_all(dir.join("desk")).unwrap();
    std::fs::write(dir.join("desk/rules.toml"), RULES).unwrap();
    let theme = if light { "scheme = \"light\"\n" } else { "" };
    std::fs::create_dir_all(dir.join("ui")).unwrap();
    std::fs::write(dir.join("ui/theme.toml"), theme).unwrap();
    let mut f = settings(dir, "windows");
    if light {
        f.h.app.set_theme(Theme::parse(theme).unwrap());
        f.h.run_until_idle(2000);
    }
    let row = f.h.app.find("rule:1").expect("the second rule");
    let at = f.h.app.visual_bounds(row).expect("drawn").center();
    f.h.click(at.x, at.y);
    f.h.run_until_idle(2000);
    if !light {
        f.golden("settings-rules");
    }
    f.h.key("enter");
    f.h.run_until_idle(2000);
    assert!(f.h.app.find("rule-sheet").is_some(), "the sheet is open");
    f
}

#[test]
fn s42_settings_window_rules_and_a_rules_sheet_dark_and_light() {
    let dir = tempfile::tempdir().unwrap();
    rule_sheet(dir.path(), false).golden("settings-rule-sheet-dark");
    let dir = tempfile::tempdir().unwrap();
    rule_sheet(dir.path(), true).golden("settings-rule-sheet-light");
}

/// Settings on Keyboard with Fill changed to Option-G, the keys of
/// Minimise recording; in light when `light`.
fn shortcut_recording(dir: &std::path::Path, light: bool) -> Fx {
    std::fs::create_dir_all(dir.join("ui")).unwrap();
    let keymap = "[bindings]\nalt-f = \"none\"\nalt-g = \"desk.fill\"\n";
    std::fs::write(dir.join("ui/keymap.toml"), keymap).unwrap();
    let theme = if light { "scheme = \"light\"\n" } else { "" };
    std::fs::write(dir.join("ui/theme.toml"), theme).unwrap();
    let mut f = settings(dir, "keyboard");
    if light {
        f.h.app.set_theme(Theme::parse(theme).unwrap());
        f.h.run_until_idle(2000);
    }
    let keys = f.h.app.find("keys:desk.minimize").expect("its keys");
    let at = f.h.app.visual_bounds(keys).expect("drawn").center();
    f.h.click(at.x, at.y);
    f.h.run_until_idle(2000);
    f
}

#[test]
fn s46_settings_shortcuts_recording_dark_and_light() {
    let dir = tempfile::tempdir().unwrap();
    shortcut_recording(dir.path(), false).golden("settings-shortcuts-dark");
    let dir = tempfile::tempdir().unwrap();
    shortcut_recording(dir.path(), true).golden("settings-shortcuts-light");
}

/// Press the element named `name`, as the pointer does.
fn press_named(f: &mut Fx, name: &str) {
    let found = f.h.app.find(name).unwrap_or_else(|| panic!("no {name}"));
    let at = f.h.app.visual_bounds(found).expect("on screen").center();
    f.h.click(at.x, at.y);
    f.h.run_until_idle(2000);
}

#[test]
fn s67_settings_about_its_import_and_its_reset() {
    // A folder whose path reads the same on every system, as About shows
    // it; on the seat, which About names alike on every system.
    let dir = std::path::Path::new("/tmp/livspeil-golden-about");
    let _ = std::fs::remove_dir_all(dir);
    let exports = dir.join("exports");
    std::fs::create_dir_all(&exports).unwrap();
    let made = [
        ("settings-2026-12-30-091500.toml", 100),
        ("settings-2027-01-01-103112-backup.toml", 200),
    ];
    for (name, second) in made {
        let path = exports.join(name);
        std::fs::write(&path, "").unwrap();
        let when = std::time::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + second);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(when).unwrap();
    }
    let mut f = settings_in(HostMode::Session, dir, "about");
    f.golden("settings-about-dark");
    press_named(&mut f, "button:Import\u{2026}");
    f.golden("settings-about-import");
    f.h.key("escape");
    f.h.run_until_idle(2000);
    press_named(&mut f, "button:Reset All Settings\u{2026}");
    f.golden("settings-about-reset");
    let light = "scheme = \"light\"\n";
    std::fs::create_dir_all(dir.join("ui")).unwrap();
    std::fs::write(dir.join("ui/theme.toml"), light).unwrap();
    let mut f = settings_in(HostMode::Session, dir, "about");
    f.h.app.set_theme(Theme::parse(light).unwrap());
    f.h.run_until_idle(2000);
    f.golden("settings-about-light");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn s32_settings_search_results() {
    let dir = tempfile::tempdir().unwrap();
    let mut f = settings(dir.path(), "appearance");
    f.h.key("/");
    f.h.type_text("scale");
    f.h.run_until_idle(2000);
    f.golden("settings-search");
}

#[test]
fn s72_settings_with_the_window_buttons_at_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let leading = "[window]\nbuttons = \"leading\"\n";
    std::fs::create_dir_all(dir.path().join("desk")).unwrap();
    std::fs::write(dir.path().join("desk/rules.toml"), leading).unwrap();
    let mut f = settings(dir.path(), "windows");
    let live = f.m.live;
    live.update(&mut f.h.app, |l, cx| {
        l.set_rules(Rules::parse(leading).unwrap());
        cx.notify();
    });
    f.h.run_until_idle(2000);
    f.golden("settings-leading");
}

#[test]
fn s74_settings_shortcuts_with_the_labels_of_macos() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("ui")).unwrap();
    let keymap = "[bindings]\nalt-f = \"none\"\nalt-g = \"desk.fill\"\n";
    std::fs::write(dir.path().join("ui/keymap.toml"), keymap).unwrap();
    let mut f = settings(dir.path(), "keyboard");
    f.h.app.set_key_labels(livspeil_ui_core::KeyLabels::Mac);
    f.h.run_until_idle(2000);
    f.golden("settings-shortcuts-mac");
}
