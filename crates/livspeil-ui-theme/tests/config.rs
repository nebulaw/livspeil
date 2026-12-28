// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! motion.toml / theme.toml parsing and hot reload.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use livspeil_testkit::assert_golden;
use livspeil_ui_theme::{
    ChangeKind, Clock, Color, Components, ConfigEvent, ConfigFs, ConfigKind, ConfigWatcher,
    Density, Easing, Interrupt, MotionClass, MotionConfig, MotionProfile, MotionSpec, PropertyKind,
    Scheme, SettingKind, SpringSpec, Style, Theme, Tier,
};

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

const SPEC_EXAMPLE: &str = r#"
# ~/.config/livspeil/ui/motion.toml
profile = "snappy"          # snappy | fluid | calm | off
speed = 1.0                 # global multiplier; 0 = instant
reduce_motion = false       # replaces movement with fades

[profiles.snappy]
micro    = { response = 0.10, damping = 0.90 }   # hover, press, toggle
standard = { response = 0.16, damping = 0.86 }   # menus, popovers, selection
large    = { response = 0.26, damping = 0.82 }   # panels, window tokens, camera moves

[overrides.windows]
speed = 1.2
"#;

#[test]
fn spec_example_parses_exactly() {
    let config = MotionConfig::parse(SPEC_EXAMPLE).unwrap();
    assert_eq!(config.profile, "snappy");
    assert_eq!(config.speed, 1.0);
    assert!(!config.reduce_motion);
    assert_eq!(
        config.profiles["snappy"].micro,
        Style::Spring(SpringSpec::new(0.10, 0.90))
    );
    assert_eq!(config.speed(Some("windows")), 1.2);
    assert_eq!(config.speed(Some("menus")), 1.0);
}

#[test]
fn empty_file_is_defaults() {
    assert_eq!(MotionConfig::parse("").unwrap(), MotionConfig::default());
    assert_eq!(Theme::parse("").unwrap(), Theme::default());
}

#[test]
fn resolve_applies_speed_scope_and_reduce_motion() {
    let config = MotionConfig::parse(SPEC_EXAMPLE).unwrap();
    let spring = |s: MotionSpec| match s {
        MotionSpec::Run(Style::Spring(s)) => s,
        MotionSpec::Run(style) => panic!("expected spring, got {style:?}"),
        MotionSpec::Instant => panic!("expected spring"),
    };
    let micro = spring(config.resolve(None, MotionClass::Micro, PropertyKind::Movement));
    assert_eq!(micro, SpringSpec::new(0.10, 0.90));
    let windows =
        spring(config.resolve(Some("windows"), MotionClass::Large, PropertyKind::Movement));
    assert!((windows.response - 0.26 / 1.2).abs() < 1e-6);

    let zero = MotionConfig::parse("speed = 0").unwrap();
    assert_eq!(
        zero.resolve(None, MotionClass::Micro, PropertyKind::Appearance),
        MotionSpec::Instant
    );
    let off = MotionConfig::parse("profile = \"off\"").unwrap();
    assert_eq!(
        off.resolve(None, MotionClass::Large, PropertyKind::Movement),
        MotionSpec::Instant
    );

    let reduce = MotionConfig::parse("reduce_motion = true").unwrap();
    assert_eq!(
        reduce.resolve(None, MotionClass::Standard, PropertyKind::Movement),
        MotionSpec::Instant
    );
    // Appearance takes the Calm path: the same bounded style as the Calm
    // profile.
    let calm = MotionConfig::parse("profile = \"calm\"").unwrap();
    assert_eq!(
        reduce.resolve(None, MotionClass::Standard, PropertyKind::Appearance),
        calm.resolve(None, MotionClass::Standard, PropertyKind::Appearance)
    );
    assert!(matches!(
        reduce.resolve(None, MotionClass::Micro, PropertyKind::Appearance),
        MotionSpec::Run(Style::Curve { .. })
    ));

    let scoped = MotionConfig::parse(
        "[overrides.shell]\nreduce_motion = true\nprofile = \"fluid\"\nspeed = 0.5\n",
    )
    .unwrap();
    assert_eq!(
        scoped.resolve(Some("shell"), MotionClass::Micro, PropertyKind::Movement),
        MotionSpec::Instant
    );
    assert_eq!(
        scoped.resolve(None, MotionClass::Micro, PropertyKind::Movement),
        MotionSpec::Run(Style::Curve {
            duration: 0.10,
            easing: Easing::CubicBezier(0.2, 0.8, 0.2, 1.0),
        })
    );
}

#[test]
fn builtins_are_bounded_curves() {
    for profile in [
        MotionProfile::SNAPPY,
        MotionProfile::FLUID,
        MotionProfile::CALM,
    ] {
        for style in [profile.micro, profile.standard, profile.large] {
            let Style::Curve { duration, easing } = style else {
                panic!("built-in style is not a curve: {style:?}");
            };
            assert!(duration.is_finite() && duration > 0.0);
            for i in 0..=100 {
                let t = i as f32 / 100.0;
                let value = easing.apply(t);
                assert!((0.0..=1.0).contains(&value), "{style:?} at {t}: {value}");
            }
        }
    }
    for style in [
        MotionConfig::default().resolve(None, MotionClass::Micro, PropertyKind::Movement),
        MotionConfig::default().resolve(None, MotionClass::Standard, PropertyKind::Movement),
        MotionConfig::default().resolve(None, MotionClass::Large, PropertyKind::Movement),
    ] {
        assert!(matches!(style, MotionSpec::Run(Style::Curve { .. })));
    }
}

#[test]
fn custom_and_partial_profiles() {
    let config = MotionConfig::parse(
        r#"
profile = "mine"
[profiles.mine]
micro = { response = 0.05, damping = 1.0 }
standard = { response = 0.1, damping = 1.0 }
large = { response = 0.2, damping = 1 }
[profiles.fluid]
micro = { response = 0.2, damping = 0.7 }
"#,
    )
    .unwrap();
    assert_eq!(
        config.active_profile().large,
        Style::Spring(SpringSpec::new(0.2, 1.0))
    );
    let fluid = config.profiles["fluid"];
    assert_eq!(fluid.micro, Style::Spring(SpringSpec::new(0.2, 0.7)));
    assert_eq!(fluid.standard, MotionProfile::FLUID.standard);
}

#[test]
fn explicit_springs_remain_available_and_can_be_settled() {
    let config = MotionConfig::parse(
        r#"
profile = "mine"
[profiles.mine]
micro = { response = 0.2, damping = 0.5 }
standard = { response = 0.2, damping = 0.5 }
large = { response = 0.2, damping = 0.5 }
"#,
    )
    .unwrap();
    assert_eq!(
        config.resolve(None, MotionClass::Micro, PropertyKind::Movement),
        MotionSpec::Run(Style::Spring(SpringSpec::new(0.2, 0.5)))
    );
    assert_eq!(
        config.resolve_settled(None, MotionClass::Micro, PropertyKind::Movement),
        MotionSpec::Run(Style::Spring(SpringSpec::new(0.2, 1.0)))
    );
}

#[test]
fn motion_errors_have_locations() {
    let cases = [
        ("unknown-key", "profile = \"snappy\"\nsped = 2\n"),
        ("wrong-type", "speed = \"fast\"\n"),
        ("unknown-profile", "speed = 1.0\nprofile = \"bouncy\"\n"),
        ("negative-speed", "speed = -1\n"),
        (
            "bad-damping",
            "[profiles.snappy]\nmicro = { response = 0.1, damping = 0 }\n",
        ),
        (
            "custom-incomplete",
            "[profiles.mine]\nmicro = { response = 0.1, damping = 1 }\n",
        ),
        (
            "spring-unknown-field",
            "[profiles.calm]\nmicro = { response = 0.1, damping = 1, mass = 2 }\n",
        ),
        (
            "override-profile",
            "[overrides.windows]\nprofile = \"nope\"\n",
        ),
        ("syntax", "profile = \n"),
    ];
    let mut out = String::new();
    for (name, src) in cases {
        let err = MotionConfig::parse(src).unwrap_err();
        assert!(err.line > 0, "{name}: no location: {err}");
        out.push_str(&format!("{name}: {err}\n"));
    }
    assert_golden(&golden_dir(), "motion-errors", &out);
}

#[test]
fn theme_overrides_tokens() {
    let theme = Theme::parse(
        r##"
scheme = "light"
density = "pro"
tier = "T1"
reduce_transparency = true
spacing = [1, 2, 4, 6, 8, 12, 16]
icon_sizes = [12, 14, 18, 22]
[radii]
md = 9
[metrics.pro]
row_height = 22
[elevation]
e2 = ["0 6 16 / 0.3", "0 1 3 1 / 0.2"]
e1 = ["0 1 1"]
[colors.light]
accent = "oklch(0.6 0.2 300)"
"surface.0" = "#ffffff"
"##,
    )
    .unwrap();
    assert_eq!(theme.scheme, Scheme::Light);
    assert_eq!(theme.density, Density::Pro);
    assert_eq!(theme.tier, Tier::T1);
    assert!(theme.reduce_transparency);
    assert_eq!(theme.tokens.spacing.step(6), 16.0);
    assert_eq!(theme.tokens.radii.md, 9.0);
    assert_eq!(theme.tokens.radii.lg, 14.0);
    assert_eq!(theme.metrics().row_height, 22.0);
    assert_eq!(theme.metrics().body, 12.0);
    assert_eq!(theme.tokens.elevations[1].key.y, 6.0);
    assert_eq!(theme.tokens.elevations[1].contact.unwrap().spread, 1.0);
    assert!(theme.tokens.elevations[0].contact.is_none());
    assert_eq!(theme.colors().accent, Color::oklch(0.6, 0.2, 300.0, 1.0));
    assert!((theme.colors().surface[0].l - 1.0).abs() < 1e-3);
}

#[test]
fn theme_sets_component_styles_and_keeps_the_rest() {
    let theme = Theme::parse(
        "[components.picker]\nrow_height = 50\n[components.launcher]\nrows = 5\ntop = 0.1\n",
    )
    .unwrap();
    let mut wanted = Theme::default().tokens.components;
    wanted.picker.row_height = 50.0;
    wanted.launcher.rows = 5;
    wanted.launcher.top = 0.1;
    assert_eq!(theme.tokens.components, wanted);
}

#[test]
#[allow(clippy::cast_possible_truncation)]
fn every_component_setting_takes_its_range_and_nothing_outside() {
    for s in Components::settings() {
        let takes = |x: &str| Theme::parse(&format!("[{}]\n{} = {x}\n", s.table, s.name)).is_ok();
        let (good, bad) = match s.kind {
            SettingKind::Number { default, min, max } => (
                [min, max, f64::from(default.unwrap_or(min as f32))]
                    .iter()
                    .map(f64::to_string)
                    .collect(),
                vec![(min - 1.0).to_string(), (max + 1.0).to_string()],
            ),
            SettingKind::Switch { .. } => (
                vec!["true".to_owned(), "false".to_owned()],
                vec!["1".to_owned()],
            ),
        };
        for x in good {
            assert!(takes(&x), "{}.{} = {x}", s.table, s.name);
        }
        for x in bad {
            assert!(!takes(&x), "{}.{} = {x}", s.table, s.name);
        }
    }
}

#[test]
fn theme_errors_have_locations() {
    let cases = [
        ("unknown-key", "colour = 1\n"),
        ("scheme", "scheme = \"sepia\"\n"),
        ("spacing-length", "spacing = [1, 2, 3]\n"),
        ("negative-radius", "[radii]\nsm = -2\n"),
        ("color-role", "[colors.dark]\nprimary = \"#fff\"\n"),
        ("color-value", "[colors.dark]\naccent = \"oklch(2 0 0)\"\n"),
        ("shadow", "[elevation]\ne3 = [\"0 x 4\"]\n"),
        ("elevation-name", "[elevation]\ne9 = [\"0 1 2\"]\n"),
        ("tier", "tier = \"t3\"\n"),
        ("component", "[components.shelf]\nradius = 1\n"),
        ("component-key", "[components.picker]\nheight = 1\n"),
        ("component-range", "[components.picker]\nrow_height = 0\n"),
        ("component-nan", "[components.launcher]\nradius = nan\n"),
        ("component-whole", "[components.launcher]\nrows = 2.5\n"),
    ];
    let mut out = String::new();
    for (name, src) in cases {
        let err = Theme::parse(src).unwrap_err();
        assert!(err.line > 0, "{name}: no location: {err}");
        out.push_str(&format!("{name}: {err}\n"));
    }
    assert_golden(&golden_dir(), "theme-errors", &out);
}

// ---- hot reload -------------------------------------------------------

#[derive(Clone, Default)]
struct MemFs {
    files: Rc<RefCell<HashMap<PathBuf, (u64, String)>>>,
    reads: Rc<Cell<usize>>,
    stats: Rc<Cell<usize>>,
}

impl MemFs {
    fn write(&self, path: &str, mtime: u64, text: &str) {
        self.files
            .borrow_mut()
            .insert(PathBuf::from(path), (mtime, text.to_owned()));
    }
    fn remove(&self, path: &str) {
        self.files.borrow_mut().remove(Path::new(path));
    }
}

impl ConfigFs for MemFs {
    fn modified(&self, path: &Path) -> io::Result<Option<SystemTime>> {
        self.stats.set(self.stats.get() + 1);
        Ok(self
            .files
            .borrow()
            .get(path)
            .map(|(m, _)| SystemTime::UNIX_EPOCH + Duration::from_secs(*m)))
    }
    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        self.reads.set(self.reads.get() + 1);
        self.files
            .borrow()
            .get(path)
            .map(|(_, t)| t.clone())
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
}

#[derive(Clone, Default)]
struct ManualClock(Rc<Cell<Duration>>);

impl ManualClock {
    fn advance(&self, ms: u64) {
        self.0.set(self.0.get() + Duration::from_millis(ms));
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Duration {
        self.0.get()
    }
}

#[test]
fn hot_reload_with_injected_clock() {
    let fs = MemFs::default();
    let clock = ManualClock::default();
    let mut w = ConfigWatcher::with(fs.clone(), clock.clone(), Duration::from_millis(500));
    w.watch_dir(Path::new("/cfg"));
    w.watch("/cfg/keymap.toml", ConfigKind::Raw("keymap"));

    // Nothing exists: defaults, no events.
    assert!(w.poll().is_empty());

    // A file appears, but the interval has not passed: not even stat'ed.
    fs.write("/cfg/motion.toml", 1, "speed = 2.0");
    let stats = fs.stats.get();
    clock.advance(100);
    assert!(w.poll().is_empty());
    assert_eq!(fs.stats.get(), stats);

    clock.advance(400);
    let events = w.poll();
    assert_eq!(events.len(), 1);
    match &events[0] {
        ConfigEvent::Motion(m) => assert_eq!(m.speed, 2.0),
        other => panic!("unexpected {other:?}"),
    }

    // Touch without content change: no event.
    fs.write("/cfg/motion.toml", 2, "speed = 2.0");
    clock.advance(500);
    assert!(w.poll().is_empty());

    // Broken edit: error event with location; nothing else.
    fs.write("/cfg/motion.toml", 3, "speed = 2.0\nprofile = \"zippy\"\n");
    clock.advance(500);
    let events = w.poll();
    match events.as_slice() {
        [ConfigEvent::Error { kind, error }] => {
            assert_eq!(*kind, ConfigKind::Motion);
            assert_eq!((error.line, error.column), (2, 11));
            assert_eq!(error.file, "motion.toml");
        }
        other => panic!("unexpected {other:?}"),
    }

    // Theme and raw file change in the same poll.
    fs.write("/cfg/theme.toml", 4, "density = \"pro\"");
    fs.write("/cfg/keymap.toml", 4, "[bindings]\n");
    clock.advance(500);
    let events = w.poll();
    assert_eq!(events.len(), 2);
    assert!(matches!(&events[0], ConfigEvent::Theme(t) if t.density == Density::Pro));
    assert!(matches!(
        &events[1],
        ConfigEvent::Raw {
            tag: "keymap",
            contents: Some(_)
        }
    ));

    // Removal reverts to defaults.
    fs.remove("/cfg/motion.toml");
    fs.remove("/cfg/keymap.toml");
    clock.advance(500);
    let events = w.poll();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0], ConfigEvent::Motion(MotionConfig::default()));
    assert_eq!(
        events[1],
        ConfigEvent::Raw {
            tag: "keymap",
            contents: None
        }
    );
    clock.advance(500);
    assert!(w.poll().is_empty());
}

// ---- interrupt (D106) -------------------------------------------------

fn interrupt_of(src: &str, kind: ChangeKind) -> Interrupt {
    MotionConfig::parse(src).unwrap().resolve_interrupt(kind)
}

#[test]
fn interrupt_builtin_continues_except_workspace() {
    let config = MotionConfig::default();
    for kind in ChangeKind::ALL {
        let want = if kind == ChangeKind::Workspace {
            Interrupt::Finish
        } else {
            Interrupt::Continue
        };
        assert_eq!(config.resolve_interrupt(kind), want, "{kind:?}");
    }
}

#[test]
fn interrupt_precedence_person_kind_over_person_all_over_builtin() {
    use Interrupt::{Continue, Finish};
    // (top-level, per-kind for the kind under test, builtin for it) -> result.
    for kind in ChangeKind::ALL {
        let name = kind.name();
        for all in [None, Some(Continue), Some(Finish)] {
            for own in [None, Some(Continue), Some(Finish)] {
                let mut src = String::new();
                if let Some(a) = all {
                    src.push_str(&format!("interrupt = \"{}\"\n", a.name()));
                }
                if let Some(o) = own {
                    src.push_str(&format!("[changes.{name}]\ninterrupt = \"{}\"\n", o.name()));
                }
                let want = own.or(all).unwrap_or(kind.builtin_interrupt());
                assert_eq!(
                    interrupt_of(&src, kind),
                    want,
                    "{name} all={all:?} own={own:?}"
                );
                // A setting for one kind never leaks to another.
                for other in ChangeKind::ALL.into_iter().filter(|k| *k != kind) {
                    let want = all.unwrap_or(other.builtin_interrupt());
                    assert_eq!(interrupt_of(&src, other), want, "{other:?} next to {name}");
                }
            }
        }
    }
}

#[test]
fn interrupt_errors_have_locations() {
    let cases = [
        ("bad-value", "interrupt = \"stop\"\n"),
        ("wrong-type", "interrupt = true\n"),
        ("bad-kind-value", "[changes.move]\ninterrupt = \"later\"\n"),
        (
            "unknown-kind",
            "[changes.teleport]\ninterrupt = \"finish\"\n",
        ),
        ("unknown-key", "[changes.move]\nfinish = true\n"),
        ("kind-wrong-type", "[changes.move]\ninterrupt = 3\n"),
        ("changes-not-table", "changes = 1\n"),
    ];
    for (name, src) in cases {
        let err = MotionConfig::parse(src).unwrap_err();
        assert!(err.line > 0, "{name}: no location: {err}");
        assert_eq!(err.file, "motion.toml");
    }
    let err = MotionConfig::parse("[changes.move]\ninterrupt = \"later\"\n").unwrap_err();
    assert_eq!((err.line, err.column), (2, 13));
    let err = MotionConfig::parse("[changes.teleport]\ninterrupt = \"finish\"\n").unwrap_err();
    assert_eq!(err.line, 1);
    assert!(err.to_string().contains("teleport") && err.to_string().contains("workspace"));
}

#[test]
fn interrupt_hot_reloads() {
    let fs = MemFs::default();
    let clock = ManualClock::default();
    let mut w = ConfigWatcher::with(fs.clone(), clock.clone(), Duration::from_millis(500));
    w.watch_dir(Path::new("/cfg"));
    fs.write(
        "/cfg/motion.toml",
        1,
        "[changes.workspace]\ninterrupt = \"continue\"\n",
    );
    clock.advance(500);
    let rule = |events: Vec<ConfigEvent>, kind| match events.as_slice() {
        [ConfigEvent::Motion(m)] => m.resolve_interrupt(kind),
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(rule(w.poll(), ChangeKind::Workspace), Interrupt::Continue);
    fs.write("/cfg/motion.toml", 2, "interrupt = \"finish\"\n");
    clock.advance(500);
    // Move continues by default, so only a live config makes it finish.
    assert_eq!(rule(w.poll(), ChangeKind::Move), Interrupt::Finish);
    // Removing the file restores the built-in defaults: a watcher that kept
    // the stale config would still answer Finish for Move.
    fs.remove("/cfg/motion.toml");
    clock.advance(500);
    assert_eq!(rule(w.poll(), ChangeKind::Move), Interrupt::Continue);
}

// ---- one kind of change (A58, S4) -------------------------------------

fn change_seconds(src: &str, kind: ChangeKind) -> f32 {
    let config = MotionConfig::parse(src).unwrap();
    match config.resolve_change(kind, PropertyKind::Appearance) {
        MotionSpec::Run(Style::Curve { duration, .. }) => duration,
        MotionSpec::Instant => 0.0,
        other => panic!("not a curve: {other:?}"),
    }
}

#[test]
fn what_leaves_is_a_little_faster_unless_a_person_says_otherwise() {
    let open = change_seconds("", ChangeKind::Open);
    let close = change_seconds("", ChangeKind::Close);
    assert!((close - 0.85 * open).abs() < 1e-5, "{close} of {open}");
    let (stay, send) = (ChangeKind::Move, ChangeKind::Send);
    let (stay, send) = (change_seconds("", stay), change_seconds("", send));
    assert!((send - 0.85 * stay).abs() < 1e-5, "{send} of {stay}");
    let same = "[changes.close]\nspeed = 1.0\n";
    assert!((change_seconds(same, ChangeKind::Close) - open).abs() < 1e-6);
    // One kind only, on top of the global speed; 0 is instant.
    let src = "speed = 2.0\n[changes.move]\nspeed = 0.5\n[changes.open]\nspeed = 0\n";
    assert!(
        (change_seconds(src, ChangeKind::Move) - change_seconds("", ChangeKind::Move)).abs() < 1e-6
    );
    assert!(
        (change_seconds(src, ChangeKind::Send) * 2.0 - change_seconds("", ChangeKind::Send)).abs()
            < 1e-6
    );
    assert_eq!(change_seconds(src, ChangeKind::Open), 0.0);
}

/// A nudge ends where it starts, begun at a speed: it takes the time of a
/// move, whether that is a curve or a spring.
#[test]
fn a_nudge_takes_the_time_of_a_move() {
    let out_and_back = |src: &str| {
        let config = MotionConfig::parse(src).unwrap();
        let spec = config.resolve_change(ChangeKind::Nudge, PropertyKind::Movement);
        let MotionSpec::Run(style) = spec else {
            panic!("it moves");
        };
        let motion = livspeil_ui_theme::Motion {
            from: [0.0],
            velocity: [400.0],
            style,
        };
        let there = |step: &u16| {
            let at = motion.sample(
                [0.0],
                f32::from(*step) / 1000.0,
                livspeil_ui_theme::Rest::of(0.05),
            );
            at.done
        };
        f32::from((1..5000).find(there).expect("it ends")) / 1000.0
    };
    let took = out_and_back("");
    let all = change_seconds("", ChangeKind::Move);
    assert!(took <= all + 0.001 && took > all * 0.6, "{took} of {all}");
    let spring = "{ response = 0.4, damping = 1.0 }";
    let mine = format!(
        "profile = \"mine\"\n[profiles.mine]\nmicro = {spring}\nstandard = {spring}\n\
         large = {spring}\nwindow = {spring}\n"
    );
    let quick = out_and_back(&mine);
    let slow = out_and_back(&format!("{mine}[changes.nudge]\nspeed = 0.5\n"));
    assert!((slow / quick - 2.0).abs() < 0.3, "{quick} and {slow}");
}

/// Under Reduce Motion what would move fades instead, and soon: a window's
/// length is for a way to go.
#[test]
fn a_fade_instead_of_a_motion_is_short() {
    let config = MotionConfig::parse("reduce_motion = true").unwrap();
    for kind in [ChangeKind::Workspace, ChangeKind::Open, ChangeKind::Close] {
        let spec = config.resolve_change(kind, PropertyKind::Appearance);
        let MotionSpec::Run(Style::Curve { duration, .. }) = spec else {
            panic!("{kind:?} fades");
        };
        assert!(duration <= 0.28, "{kind:?}: {duration}");
    }
}

#[test]
fn a_kind_of_change_follows_the_overrides_of_its_scope() {
    let src = "[overrides.workspaces]\nspeed = 0\n";
    assert_eq!(change_seconds(src, ChangeKind::Workspace), 0.0);
    assert!(change_seconds(src, ChangeKind::Move) > 0.0);
    let src = "[overrides.windows]\nspeed = 0\n";
    assert!(change_seconds(src, ChangeKind::Workspace) > 0.0);
    for kind in ChangeKind::ALL {
        let windows = kind.scope() == "windows";
        assert_eq!(change_seconds(src, kind) == 0.0, windows, "{kind:?}");
    }
    // What moves all of a workspace is of the workspaces.
    let spaces = [ChangeKind::Workspace, ChangeKind::Nudge];
    assert!(spaces.iter().all(|kind| kind.scope() == "workspaces"));
    let reduced = MotionConfig::parse("[overrides.windows]\nreduce_motion = true\n").unwrap();
    assert_eq!(
        reduced.resolve_change(ChangeKind::Close, PropertyKind::Movement),
        MotionSpec::Instant
    );
    assert_ne!(
        reduced.resolve_change(ChangeKind::Close, PropertyKind::Appearance),
        MotionSpec::Instant
    );
}

#[test]
fn a_bad_speed_of_one_kind_has_a_location() {
    for src in [
        "[changes.close]\nspeed = -1\n",
        "[changes.close]\nspeed = 101\n",
        "[changes.close]\nspeed = nan\n",
        "[changes.close]\nspeed = \"fast\"\n",
    ] {
        let err = MotionConfig::parse(src).unwrap_err();
        assert_eq!(err.line, 2, "{src}: {err}");
    }
}

#[test]
fn a_profile_of_ones_own_moves_windows_as_its_large_things_unless_it_says() {
    let own = "profile = \"own\"\n[profiles.own]\n\
               micro = { response = 0.1, damping = 1.0 }\n\
               standard = { response = 0.2, damping = 1.0 }\n\
               large = { response = 0.3, damping = 1.0 }\n";
    let response = |src: &str| {
        let config = MotionConfig::parse(src).unwrap();
        match config.resolve_change(ChangeKind::Move, PropertyKind::Movement) {
            MotionSpec::Run(Style::Spring(s)) => s.response,
            other => panic!("{other:?}"),
        }
    };
    assert!((response(own) - 0.3).abs() < 1e-6);
    let said = format!("{own}window = {{ response = 0.5, damping = 1.0 }}\n");
    assert!((response(&said) - 0.5).abs() < 1e-6);
    // The same where only `large` of a built-in profile is one's own.
    let large = "[profiles.snappy]\nlarge = { response = 0.4, damping = 1.0 }\n";
    assert!((response(large) - 0.4).abs() < 1e-6);
}
