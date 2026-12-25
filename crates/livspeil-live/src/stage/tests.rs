// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The rules of the stage, on the real desktop model and the real scene,
//! with no interface.

use livspeil_desk::{
    Actor, ClientId, Command, Desktop, Launch, Layout, Reply, Request, Size, Surface,
};
use livspeil_ui_compositor::{NodeFlags, Prop, PropKind};
use livspeil_ui_layout::Vec2;

use super::*;

const W: f32 = 1200.0;
const STEP: Duration = Duration::from_millis(8);

struct Fixture {
    desktop: Desktop,
    client: ClientId,
    stage: Stage,
    now: Duration,
}

fn fixture(motion: &str) -> Fixture {
    let mut desktop = Desktop::new(Rect::new(0.0, 0.0, W, 800.0));
    let client = desktop.connect(Launch::User).unwrap();
    let mut stage = Stage::default();
    stage.set_motion(&MotionConfig::parse(motion).unwrap());
    let mut f = Fixture {
        desktop,
        client,
        stage,
        now: Duration::ZERO,
    };
    f.follow();
    f
}

impl Fixture {
    fn follow(&mut self) {
        self.stage.follow(&Desk::of(&self.desktop, W));
        self.check();
    }

    fn open(&mut self) -> SurfaceId {
        let request = Request::OpenWindow {
            title: "w".into(),
            app_id: "test.w".into(),
            size: Size::new(600.0, 400.0),
        };
        let Ok(Reply::Opened(id)) = self.desktop.request(self.client, request) else {
            panic!("no window");
        };
        self.follow();
        id
    }

    fn user(&mut self, command: Command) {
        self.desktop.command(Actor::User, command).unwrap();
        self.follow();
    }

    fn close(&mut self, id: SurfaceId) {
        self.desktop
            .request(self.client, Request::Destroy(id))
            .unwrap();
        self.follow();
    }

    /// Two workspaces, the first shown.
    fn two_spaces(&mut self) {
        self.user(Command::AddWorkspace);
        self.user(Command::ShowWorkspace(0));
        self.settle();
    }

    fn step(&mut self) -> bool {
        self.now += STEP;
        let moving = self.stage.tick(self.now);
        self.check();
        moving
    }

    fn settle(&mut self) {
        for _ in 0..1000 {
            if !self.step() {
                return;
            }
        }
        panic!("it never comes to rest");
    }

    /// The workspace at `index`.
    fn space(&self, index: usize) -> livspeil_desk::WorkspaceId {
        self.desktop.workspaces()[index].id()
    }

    /// How many steps until rest.
    fn steps(&mut self) -> usize {
        (1..1000).find(|_| !self.step()).expect("rest")
    }

    fn node(&self, id: SurfaceId) -> NodeId {
        self.stage.book.node(id).expect("a node")
    }

    /// Where `node` is seen on the screen, and how opaque.
    fn on_screen(&self, node: NodeId) -> (Rect, f32) {
        let tree = &self.stage.tree;
        let mut at = changes::seen(tree, node).expect("seen");
        let mut opacity = 1.0;
        let flat = tree.flatten();
        let mut next = Some(node);
        while let Some(id) = next {
            let n = flat.iter().find(|n| n.node == id).expect("in the scene");
            let (Prop::Opacity(o), Prop::Dim(dim)) =
                (n.shown.get(PropKind::Opacity), n.shown.get(PropKind::Dim))
            else {
                panic!()
            };
            opacity *= o * (1.0 - dim);
            if id != node
                && let Prop::Translate(by) = n.shown.get(PropKind::Translate)
            {
                at.x += by.x;
                at.y += by.y;
            }
            next = n.parent;
        }
        (at, opacity)
    }

    fn seen(&self, id: SurfaceId) -> (Rect, f32) {
        self.on_screen(self.node(id))
    }

    fn placed(&self, id: SurfaceId) -> Rect {
        self.desktop.surface(id).unwrap().rect()
    }

    fn inert(&self, node: NodeId) -> bool {
        let flags = self.stage.tree.flags(node).unwrap();
        flags.contains(NodeFlags::INERT)
    }

    /// What always holds: every window of the desktop has a node, and once
    /// nothing moves each that the pointer does not hold is seen exactly where
    /// the desktop has it, those of the shown workspace and no others.
    fn check(&self) {
        let tree = &self.stage.tree;
        let windows: Vec<(usize, SurfaceId)> = (0..self.desktop.workspaces().len())
            .flat_map(|i| self.desktop.stack_on(i).map(move |s| (i, s.id())))
            .collect();
        for &(_, id) in &windows {
            assert!(tree.shown(self.node(id), PropKind::Frame).is_some());
        }
        if tree.is_animating() {
            return;
        }
        let groups = self.desktop.workspaces().len();
        assert_eq!(tree.len(), 2 + groups + windows.len(), "nothing is left");
        for (i, id) in windows {
            if self.stage.is_held(id) {
                continue;
            }
            let (at, opacity) = self.seen(id);
            let here = i == self.desktop.shown_workspace();
            assert_eq!(opacity, if here { 1.0 } else { 0.0 }, "{id}");
            assert_eq!(at, self.placed(id), "{id}");
            assert!(!self.inert(self.node(id)), "{id}");
        }
    }
}

fn x_of(f: &Fixture, id: SurfaceId) -> f32 {
    f.seen(id).0.x
}

#[test]
fn a_window_sent_away_leaves_toward_its_workspace_and_waits_there() {
    let mut f = fixture("");
    f.two_spaces();
    let w = f.open();
    f.settle();
    let home = f.placed(w);
    f.user(Command::ToWorkspace {
        surface: w,
        index: 1,
    });
    f.step();
    f.step();
    let (at, opacity) = f.seen(w);
    assert!(
        at.x > home.x && at.x < home.x + 48.5,
        "to the right: {at:?}"
    );
    assert_eq!((at.y, at.width), (home.y, home.width), "it does not scale");
    assert!(opacity > 0.0 && opacity < 1.0, "it fades where it was");
    assert!(f.inert(f.node(w)), "and takes no input");
    f.settle();
    // There, it is as any other window: showing its workspace shows it.
    f.user(Command::ShowWorkspace(1));
    f.settle();
    assert_eq!(f.seen(w), (f.placed(w), 1.0));
    // Back, it goes to the left.
    f.user(Command::ToWorkspace {
        surface: w,
        index: 0,
    });
    f.step();
    assert!(x_of(&f, w) < home.x);
    f.settle();
}

#[test]
fn a_window_sent_back_before_it_is_gone_turns_round() {
    let mut f = fixture("");
    f.two_spaces();
    let w = f.open();
    f.settle();
    let home = f.placed(w);
    let send = |index| Command::ToWorkspace { surface: w, index };
    f.user(send(1));
    f.step();
    f.step();
    let (at, opacity) = f.seen(w);
    f.user(send(0));
    assert_eq!(f.seen(w), (at, opacity), "nothing jumps");
    assert!(!f.inert(f.node(w)));
    f.settle();
    assert_eq!(f.seen(w), (home, 1.0));
}

#[test]
fn the_workspace_a_window_goes_to_has_it_when_it_is_shown_at_once() {
    let mut f = fixture("");
    f.two_spaces();
    let w = f.open();
    f.settle();
    f.user(Command::ToWorkspace {
        surface: w,
        index: 1,
    });
    f.step();
    f.user(Command::ShowWorkspace(1));
    f.step();
    let (at, opacity) = f.seen(w);
    assert_eq!(opacity, 1.0);
    assert!(at.x > f.placed(w).x, "it slides in with it");
    f.settle();
}

#[test]
fn a_closing_window_takes_no_input_and_leaves_from_where_it_is_seen() {
    let mut f = fixture("");
    let w = f.open();
    f.step();
    f.step();
    let node = f.node(w);
    let before = f.on_screen(node);
    f.close(w);
    assert_eq!(f.on_screen(node), before, "nothing jumps");
    assert!(f.inert(node));
    f.step();
    assert!(f.on_screen(node).1 < 1.0);
    f.settle();
    assert!(f.stage.tree.flags(node).is_none(), "it is gone");
}

#[test]
fn closing_is_a_little_faster_than_opening() {
    let mut f = fixture("profile = \"calm\"");
    let w = f.open();
    let open = f.steps();
    f.close(w);
    let close = f.steps();
    assert!(close < open, "{close} steps, {open} to open");
}

#[test]
fn more_windows_than_may_be_leaving_close_at_once() {
    let mut f = fixture("");
    let mut clients = vec![f.client];
    clients.push(f.desktop.connect(Launch::User).unwrap());
    for &c in &clients {
        f.client = c;
        for _ in 0..40 {
            f.open();
        }
    }
    f.settle();
    for c in clients {
        f.desktop.disconnect(c);
    }
    f.follow();
    f.settle();
    // And the stage still works.
    f.client = f.desktop.connect(Launch::User).unwrap();
    let w = f.open();
    f.settle();
    assert_eq!(f.seen(w).0, f.placed(w));
}

/// A window that is closed or sent away on its way somewhere leaves from where
/// it is seen, as it did before the scene: it does not go on to its place.
#[test]
fn a_window_that_leaves_on_its_way_stays_where_it_is_seen() {
    let finish = "interrupt = \"finish\"";
    for (sent, motion) in [(false, ""), (true, ""), (false, finish), (true, finish)] {
        let mut f = fixture(motion);
        f.two_spaces();
        let w = f.open();
        f.settle();
        f.user(Command::Fill(w));
        for _ in 0..5 {
            f.step();
        }
        let node = f.node(w);
        let seen = f.on_screen(node).0;
        assert!(
            seen.x > 100.0 && seen.width < W - 200.0,
            "on its way: {seen:?}"
        );
        if sent {
            f.user(Command::ToWorkspace {
                surface: w,
                index: 1,
            });
        } else {
            f.close(w);
        }
        assert_eq!(f.on_screen(node).0, seen, "nothing jumps");
        while f.stage.tree.flags(node).is_some() && f.step() {
            if f.stage.tree.flags(node).is_none() || f.stage.space(w) == Some(f.space(1)) {
                break;
            }
            if sent {
                // Its app is asked for the size it left with, and no other.
                let size = Size::new(seen.width, seen.height);
                let ask = f.ask(w, Duration::from_millis(100), None).0;
                assert_eq!(ask, Ask::at_rest(size), "it keeps its size");
            }
            let at = f.on_screen(node).0;
            // Its speed runs out, and a sent one goes 48 px to the side.
            assert!((at.width - seen.width).abs() < 60.0, "{at:?} from {seen:?}");
            assert!((at.y - seen.y).abs() < 30.0, "{at:?} from {seen:?}");
        }
        f.settle();
    }
}

/// The windows of a workspace that is shown again come in with it, at rest,
/// whatever they were doing when it was left.
#[test]
fn a_workspace_shown_again_brings_its_windows_in_their_places() {
    let mut f = fixture("");
    f.two_spaces();
    let w = f.open();
    f.settle();
    f.user(Command::Fill(w));
    f.step();
    f.step();
    f.user(Command::ShowWorkspace(1));
    f.step();
    f.user(Command::ShowWorkspace(0));
    let own = |f: &Fixture| changes::seen(&f.stage.tree, f.node(w)).unwrap();
    assert_eq!(own(&f), f.placed(w));
    f.settle();
}

/// A held tile lets what is behind it show through from the first frame until
/// the last, also while it still fades in.
#[test]
fn a_held_tile_is_a_little_transparent_at_once() {
    let mut f = fixture("");
    let w = f.open();
    for _ in 0..4 {
        f.step();
    }
    let before = f.seen(w).1;
    assert!(before > 0.1 && before < 0.95, "still opening: {before}");
    f.stage.hold(w, true);
    assert!((f.seen(w).1 - 0.9 * before).abs() < 1e-5);
    f.settle();
    assert!((f.seen(w).1 - 0.9).abs() < 1e-5);
    f.stage.let_go(w, None, None);
    assert_eq!(f.seen(w).1, 1.0);
    f.settle();
}

#[test]
fn more_changes_than_one_batch_takes_are_all_made() {
    let mut f = fixture("");
    let mut all = Vec::new();
    for _ in 0..16 {
        let client = f.desktop.connect(Launch::User).unwrap();
        for _ in 0..60 {
            let request = Request::OpenWindow {
                title: "w".into(),
                app_id: "test.w".into(),
                size: Size::new(600.0, 400.0),
            };
            let Ok(Reply::Opened(id)) = f.desktop.request(client, request) else {
                panic!("no window");
            };
            all.push(id);
        }
    }
    let changes = f.stage.tree.len() + all.len() * 6;
    assert!(changes > MAX_CHANGES, "{changes}");
    f.follow();
    f.settle();
}

#[test]
fn a_resize_given_up_settles_as_a_resize_without_a_bounce() {
    let spring = "{ response = 0.3, damping = 0.4 }";
    let mut f = fixture(&format!(
        "profile = \"springy\"\n[changes.move]\nspeed = 0\n[profiles.springy]\n\
         micro = {spring}\nstandard = {spring}\nlarge = {spring}\n"
    ));
    let w = f.open();
    f.settle();
    let home = f.placed(w);
    f.stage.hold(w, false);
    f.stage.drag(
        w,
        Rect::new(home.x, home.y, home.width + 200.0, home.height),
    );
    f.stage.let_go(w, None, None);
    let mut widths = Vec::new();
    while f.step() {
        widths.push(f.seen(w).0.width);
    }
    assert!(widths[0] > home.width + 1.0, "it does not jump: {widths:?}");
    assert!(widths.iter().all(|w| *w >= home.width - 0.01), "{widths:?}");
}

#[test]
fn a_window_moves_from_where_it_is_seen_and_only_on_the_shown_workspace() {
    let mut f = fixture("");
    f.two_spaces();
    let w = f.open();
    f.settle();
    let from = f.placed(w).x;
    f.user(Command::Fill(w));
    f.step();
    let x = x_of(&f, w);
    assert!(x < from && x > 0.0, "{x}");
    f.user(Command::Restore(w));
    assert_eq!(x_of(&f, w), x, "nothing jumps");
    f.settle();
    // On a workspace that is not shown it is placed.
    f.user(Command::ShowWorkspace(1));
    f.settle();
    f.user(Command::Fill(w));
    assert!(!f.stage.tree.is_animating());
}

/// The way left of `from` to `to` after each step, as the motion before the
/// scene had it (A58, A104): a spring that never overshoots, with the `large`
/// time of "snappy" as its response, `scale` of it for what leaves.
fn before(from: f32, speed: f32, scale: f32, step: usize) -> f32 {
    let omega = std::f32::consts::TAU / (0.24 * scale);
    #[allow(clippy::cast_precision_loss)]
    let t = STEP.as_secs_f32() * step as f32;
    livspeil_ui_theme::spring_step(from, speed, t, omega, 1.0).0
}

/// However soon a change follows another, it is as quick as it was before
/// windows were on the scene: also right after one that only looks finished
/// (A104, the owner's report on Eden 0.1.13).
#[test]
fn a_change_right_after_another_is_no_slower() {
    for wait in [1, 3, 8, 20, 40, 52] {
        let mut f = fixture("");
        let w = f.open();
        f.settle();
        let home = f.placed(w);
        f.user(Command::Fill(w));
        for _ in 0..wait {
            f.step();
        }
        let x = x_of(&f, w);
        let tree = &f.stage.tree;
        let speed = tree.velocity(f.node(w), PropKind::Frame).unwrap().0[0];
        f.user(Command::Restore(w));
        for step in 1..60 {
            f.step();
            let left = x_of(&f, w) - home.x;
            let was = before(x - home.x, speed, 1.0, step);
            // Turned round at its very start it swings out less than it did.
            assert!(
                left.abs() < was.abs() + 0.01 * home.x,
                "after {wait} steps, step {step}: {left} left, was {was}"
            );
        }
    }
}

/// A tile thrown goes home as quickly as one that is put down.
#[test]
fn a_thrown_window_goes_home_at_the_pace_it_had() {
    let mut f = fixture("");
    let w = f.open();
    f.settle();
    let home = f.placed(w);
    f.stage.hold(w, true);
    let at = Rect::new(home.x + 300.0, home.y, home.width, home.height);
    f.stage.drag(w, at);
    f.stage.let_go(w, Some(home), Some(Vec2::new(1000.0, 0.0)));
    for step in 1..60 {
        f.step();
        let left = x_of(&f, w) - home.x;
        let was = before(300.0, 1000.0, 1.0, step);
        assert!((left - was).abs() < 3.0, "step {step}: {left}, was {was}");
    }
}

/// A window opens and closes as it did: from and to 0.92 of its size, fading,
/// and closing in 0.85 of the time.
#[test]
fn a_window_opens_and_closes_as_it_did() {
    let mut f = fixture("");
    let w = f.open();
    let node = f.node(w);
    let scale = |f: &Fixture| match f.stage.tree.shown(node, PropKind::Scale) {
        Some(Prop::Scale(s)) => s.x,
        other => panic!("{other:?}"),
    };
    for step in 1..60 {
        f.step();
        let left = before(1.0, 0.0, 1.0, step);
        let (_, opacity) = f.on_screen(node);
        assert!((opacity - (1.0 - left)).abs() < 0.01, "open, {step}");
        assert!((scale(&f) - (1.0 - 0.08 * left)).abs() < 0.001, "{step}");
    }
    f.settle();
    f.close(w);
    for step in 1..30 {
        f.step();
        let left = before(1.0, 0.0, 0.85, step);
        let (_, opacity) = f.on_screen(node);
        assert!((opacity - left).abs() < 0.01, "close, {step}");
        let small = 1.0 - 0.08 * (1.0 - left);
        assert!((scale(&f) - small).abs() < 0.001, "{step}");
    }
}

/// What leaves a workspace, closed or sent, takes 0.85 of the time.
#[test]
fn a_window_sent_away_leaves_as_quickly_as_it_did() {
    let mut f = fixture("");
    f.two_spaces();
    let w = f.open();
    f.settle();
    let home = f.placed(w);
    f.user(Command::ToWorkspace {
        surface: w,
        index: 1,
    });
    let node = f.node(w);
    for step in 1..30 {
        f.step();
        let (at, opacity) = f.on_screen(node);
        let was = before(1.0, 0.0, 0.85, step);
        assert!((opacity - was).abs() < 0.01, "{step}: {opacity}, was {was}");
        let way = 48.0 * (1.0 - was);
        assert!((at.x - home.x - way).abs() < 0.5, "{step}: {at:?}, {way}");
    }
}

#[test]
fn a_held_window_follows_the_pointer_and_settles_with_its_speed() {
    let mut f = fixture("");
    let w = f.open();
    f.settle();
    let home = f.placed(w);
    assert_eq!(f.stage.hold(w, true), Some(home));
    let at = Rect::new(home.x + 200.0, home.y, home.width, home.height);
    f.stage.drag(w, at);
    assert_eq!(f.seen(w).0, at);
    // The desktop may change meanwhile; the pointer has it.
    f.follow();
    assert_eq!(f.seen(w).0, at);
    // Let go moving away from home: it goes on a little, then settles, and
    // does not pass its place.
    f.stage.let_go(w, Some(home), Some(Vec2::new(1500.0, 0.0)));
    f.step();
    assert!(x_of(&f, w) > at.x, "it keeps the speed of the hand");
    let mut least = f32::MAX;
    while f.step() {
        least = least.min(x_of(&f, w));
    }
    assert!(least >= home.x - 0.01, "no bounce: {least}");
    assert_eq!(f.seen(w), (home, 1.0));
}

#[test]
fn a_switch_slides_two_workspaces_side_by_side() {
    let mut f = fixture("");
    f.two_spaces();
    let a = f.open();
    f.user(Command::ShowWorkspace(1));
    let b = f.open();
    f.settle();
    f.user(Command::ShowWorkspace(0));
    f.step();
    let (xa, xb) = (x_of(&f, a), x_of(&f, b));
    assert!(xa < f.placed(a).x && xb > f.placed(b).x, "{xa} {xb}");
    assert!((xb - xa - W).abs() < 0.1 + (f.placed(b).x - f.placed(a).x).abs());
    f.settle();
}

fn mid_slide(motion: &str) -> (Fixture, SurfaceId, f32) {
    let mut f = fixture(motion);
    f.two_spaces();
    let w = f.open();
    f.settle();
    f.user(Command::ShowWorkspace(1));
    f.step();
    f.step();
    let x = x_of(&f, w);
    assert!(
        x < f.placed(w).x - 1.0 && x > f.placed(w).x - W + 1.0,
        "{x}"
    );
    f.user(Command::ShowWorkspace(0));
    (f, w, x)
}

#[test]
fn a_switch_reversed_mid_slide_follows_interrupt() {
    // Built in: the running slide lands, and the new one starts from there.
    let (mut f, w, _) = mid_slide("");
    assert_eq!(x_of(&f, w), f.placed(w).x - W);
    f.settle();
    // `continue` turns round where it is seen.
    let (mut f, w, x) = mid_slide("[changes.workspace]\ninterrupt = \"continue\"\n");
    assert_eq!(x_of(&f, w), x);
    f.settle();
}

#[test]
fn a_third_workspace_mid_slide_comes_in_beside_the_second() {
    for motion in ["", "interrupt = \"continue\""] {
        let mut f = fixture(motion);
        f.user(Command::AddWorkspace);
        let b = f.open();
        f.user(Command::AddWorkspace);
        let c = f.open();
        f.user(Command::ShowWorkspace(0));
        let a = f.open();
        f.settle();
        f.user(Command::ShowWorkspace(1));
        f.step();
        f.step();
        f.user(Command::ShowWorkspace(2));
        let apart = x_of(&f, c) - f.placed(c).x - (x_of(&f, b) - f.placed(b).x);
        assert!((apart - W).abs() < 0.1, "{motion}: {apart}");
        let first = f.seen(a).1;
        assert_eq!(first, if motion.is_empty() { 0.0 } else { 1.0 });
        f.settle();
    }
}

#[test]
fn a_removed_workspace_leaves_its_windows_where_they_are_seen() {
    let mut f = fixture("");
    let a = f.open();
    f.user(Command::AddWorkspace);
    let b = f.open();
    f.settle();
    let home = f.placed(b);
    f.user(Command::RemoveWorkspace);
    assert!(x_of(&f, a) < f.placed(a).x - W / 2.0, "from the left");
    let mut moving = true;
    while moving {
        assert!((x_of(&f, b) - home.x).abs() < 0.5, "{}", x_of(&f, b));
        moving = f.step();
    }
    assert_eq!(f.desktop.workspaces().len(), 1);
}

#[test]
fn a_workspace_removed_while_a_window_leaves_it_loses_nothing() {
    let mut f = fixture("");
    f.user(Command::AddWorkspace);
    let w = f.open();
    let x = f.open();
    f.settle();
    f.user(Command::ToWorkspace {
        surface: w,
        index: 0,
    });
    f.step();
    f.close(x);
    f.user(Command::RemoveWorkspace);
    f.settle();
    assert_eq!(f.seen(w), (f.placed(w), 1.0));
}

#[test]
fn a_window_held_while_its_workspace_is_removed_goes_to_its_place() {
    let mut f = fixture("");
    f.user(Command::AddWorkspace);
    let w = f.open();
    f.settle();
    f.stage.hold(w, true);
    f.stage.drag(w, Rect::new(10.0, 20.0, 600.0, 400.0));
    f.user(Command::RemoveWorkspace);
    f.settle();
    assert_eq!(f.seen(w), (f.placed(w), 1.0));
}

#[test]
fn a_nudge_goes_out_about_eight_pixels_and_comes_back() {
    let mut f = fixture("");
    let w = f.open();
    f.settle();
    let home = x_of(&f, w);
    f.stage.nudge(Vec2::new(-1.0, 0.0));
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    while f.step() {
        lo = lo.min(x_of(&f, w) - home);
        hi = hi.max(x_of(&f, w) - home);
    }
    assert!((-8.01..-7.0).contains(&lo) && hi < 0.01, "{lo} {hi}");
    assert_eq!(x_of(&f, w), home);
    // A switch in the middle of it still ends where it should.
    f.two_spaces();
    f.stage.nudge(Vec2::new(0.0, 1.0));
    f.step();
    f.user(Command::ShowWorkspace(1));
    f.stage.nudge(Vec2::new(0.0, 1.0));
    f.settle();
}

#[test]
fn reduce_motion_keeps_the_fades_and_moves_nothing() {
    let mut f = fixture("reduce_motion = true");
    f.two_spaces();
    let w = f.open();
    let still = |f: &Fixture, node| {
        assert_eq!(f.on_screen(node).0.x, f.on_screen(node).0.x.round());
        let scale = f.stage.tree.shown(node, PropKind::Scale);
        assert_eq!(scale, Some(Prop::Scale(Vec2::new(1.0, 1.0))));
    };
    let node = f.node(w);
    f.step();
    still(&f, node);
    assert!(f.seen(w).1 < 1.0);
    f.settle();
    // Sent away, and a switch: both fade in place.
    let home = f.placed(w);
    f.user(Command::ToWorkspace {
        surface: w,
        index: 1,
    });
    f.step();
    assert_eq!(f.seen(w).0, home);
    f.settle();
    f.user(Command::ShowWorkspace(1));
    f.step();
    let (at, opacity) = f.seen(w);
    assert_eq!(at, home);
    assert!(opacity > 0.0 && opacity < 1.0, "a crossfade: {opacity}");
    f.stage.nudge(Vec2::new(1.0, 0.0));
    f.settle();
    f.close(w);
    f.step();
    still(&f, node);
    f.settle();
}

#[test]
fn with_motion_off_everything_is_done_at_once() {
    let mut f = fixture("speed = 0");
    let w = f.open();
    let rest = |f: &Fixture| assert!(!f.stage.tree.is_animating());
    rest(&f);
    f.user(Command::AddWorkspace);
    rest(&f);
    f.user(Command::ShowWorkspace(0));
    f.user(Command::ToWorkspace {
        surface: w,
        index: 1,
    });
    rest(&f);
    f.user(Command::ShowWorkspace(1));
    f.user(Command::SetLayout(Layout::Dwindle));
    f.user(Command::RemoveWorkspace);
    f.close(w);
    rest(&f);
}

/// Any order of what a person and an app can do, stopped at any moment, ends
/// with the scene as the desktop has it (`check`), whatever the settings.
#[test]
fn hostile_orders_end_as_the_desktop_has_it() {
    let settings = [
        "",
        "interrupt = \"continue\"",
        "interrupt = \"finish\"",
        "reduce_motion = true",
        "speed = 0",
    ];
    for seed in 0..200_u64 {
        let mut random = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = |n: u64| {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            random % n
        };
        let mut f = fixture(settings[(seed % 5) as usize]);
        for _ in 0..60 {
            let ids: Vec<SurfaceId> = (0..f.desktop.workspaces().len())
                .flat_map(|i| f.desktop.stack_on(i).map(Surface::id))
                .collect();
            let some = (!ids.is_empty()).then(|| ids[next(ids.len() as u64) as usize]);
            let index = next(f.desktop.workspaces().len() as u64) as usize;
            let command = match (next(14), some) {
                (0 | 1, _) => {
                    f.open();
                    None
                }
                (2, Some(w)) => {
                    f.close(w);
                    None
                }
                (3, Some(w)) => {
                    f.stage.hold(w, next(2) == 0);
                    f.stage.drag(w, Rect::new(10.0, 20.0, 300.0, 200.0));
                    None
                }
                (4 | 5, Some(w)) => {
                    let at = f.placed(w);
                    f.stage.let_go(w, Some(at), Some(Vec2::new(-900.0, 400.0)));
                    None
                }
                (6, _) => {
                    f.stage.nudge(Vec2::new(1.0, 0.0));
                    None
                }
                (7, _) => {
                    let config = settings[next(5) as usize];
                    f.stage.set_motion(&MotionConfig::parse(config).unwrap());
                    None
                }
                (8, _) => Some(Command::AddWorkspace),
                (9, _) => Some(Command::RemoveWorkspace),
                (10 | 11, _) => Some(Command::ShowWorkspace(index)),
                (12, Some(w)) => Some(Command::Fill(w)),
                (_, Some(w)) => Some(Command::ToWorkspace { surface: w, index }),
                _ => None,
            };
            if let Some(command) = command {
                // The desktop may refuse; then nothing has changed.
                let _ = f.desktop.command(Actor::User, command);
                f.stage.follow(&Desk::of(&f.desktop, W));
            }
            for _ in 0..next(6) {
                f.now += STEP;
                f.stage.tick(f.now);
            }
        }
        for i in 0..f.desktop.workspaces().len() {
            let on: Vec<_> = f.desktop.stack_on(i).map(|s| (s.id(), s.rect())).collect();
            for (w, at) in on {
                f.stage.let_go(w, Some(at), None);
            }
        }
        for _ in 0..200 {
            f.now += STEP;
            f.stage.tick(f.now);
        }
        assert!(!f.stage.tree.is_animating(), "seed {seed}");
        f.check();
    }
}

/// How far ahead an app is asked before it has answered, and once it is known
/// to draw within a frame.
const UNKNOWN: Duration = Duration::from_millis(100);
const QUICK: Duration = Duration::from_millis(16);

impl Fixture {
    /// What the app of `id` is asked to draw for now, and how large its window
    /// is seen.
    fn ask(&self, id: SurfaceId, lead: Duration, said: Option<Size>) -> (Ask, Size) {
        let seen = self.stage.seen(self.node(id)).expect("seen");
        let now = Size::new(seen.frame.width, seen.frame.height);
        (self.stage.ask(id, &seen, lead, said), now)
    }

    /// What it is asked for in each step until rest, with the size it is seen
    /// at then. Its app is found to be quick after `unknown` steps; with
    /// `remember` the stage is told what it asked last, as it is in use.
    fn asks(&mut self, id: SurfaceId, unknown: usize, remember: bool) -> Vec<(Ask, Size)> {
        let mut said = None;
        let mut all = Vec::new();
        for step in 0..1000 {
            let lead = if step < unknown { UNKNOWN } else { QUICK };
            let (ask, now) = self.ask(id, lead, said.filter(|_| remember));
            said = Some(ask.size);
            all.push((ask, now));
            if !ask.moving {
                return all;
            }
            self.step();
        }
        panic!("it never comes to rest");
    }
}

fn size_of(rect: Rect) -> Size {
    Size::new(rect.width, rect.height)
}

fn grows(a: Size, b: Size) -> bool {
    a.width <= b.width && a.height <= b.height
}

/// A floating window, and the size it has when it fills the screen.
fn to_fill(f: &mut Fixture) -> (SurfaceId, Size) {
    let id = f.open();
    f.settle();
    f.user(Command::Fill(id));
    (id, size_of(f.placed(id)))
}

#[test]
fn a_window_that_grows_is_asked_for_sizes_that_cover_it_and_never_for_less() {
    let mut f = fixture("");
    let (id, to) = to_fill(&mut f);
    let all = f.asks(id, 4, true);
    let (last, way) = all.split_last().unwrap();
    assert_eq!(last.0, Ask::at_rest(to), "then where it is");
    assert!(way.len() > 10, "sizes on the way: {}", way.len());
    for (n, (ask, now)) in way.iter().enumerate() {
        assert!(ask.moving && ask.ahead, "step {n}: {ask:?}");
        assert!(
            grows(*now, ask.size),
            "step {n}: it covers, {ask:?} {now:?}"
        );
        assert!(grows(ask.size, to), "step {n}: no further, {ask:?}");
        assert!(is_whole(ask.size) || ask.size == to, "step {n}: {ask:?}");
    }
    assert!(is_there(last.1, to), "told where it is when it is there");
    assert!(
        way[0].0.size.width > way[0].1.width + 100.0,
        "ahead at first"
    );
    let sizes: Vec<Size> = way.iter().map(|(ask, _)| ask.size).collect();
    assert!(sizes.is_sorted_by(|a, b| grows(*a, *b)), "{sizes:?}");

    // Without what it asked last, the stage would ask for less in the step
    // its app is found to be quick: this is what that rule is for.
    let mut f = fixture("");
    let (id, _) = to_fill(&mut f);
    let sizes: Vec<Size> = f.asks(id, 4, false).iter().map(|a| a.0.size).collect();
    assert!(!sizes.is_sorted_by(|a, b| grows(*a, *b)), "{sizes:?}");
}

/// Whether a window seen at `now` is where it goes, as far as anyone sees.
fn is_there(now: Size, to: Size) -> bool {
    (now.width - to.width).abs() <= 0.01 && (now.height - to.height).abs() <= 0.01
}

/// Whether both lengths are whole pixels: a picture is.
fn is_whole(size: Size) -> bool {
    size.width.fract() == 0.0 && size.height.fract() == 0.0
}

#[test]
fn a_window_that_shrinks_is_asked_for_the_whole_size_that_covers_it() {
    let mut f = fixture("");
    let (id, _) = to_fill(&mut f);
    f.settle();
    f.user(Command::Restore(id));
    let to = size_of(f.placed(id));
    let all = f.asks(id, 4, true);
    let (last, way) = all.split_last().unwrap();
    assert_eq!(last.0, Ask::at_rest(to));
    assert!(is_there(last.1, to), "told where it is when it is there");
    assert!(way.len() > 10, "sizes on the way: {}", way.len());
    for (n, (ask, now)) in way.iter().enumerate() {
        assert!(ask.moving && ask.ahead, "step {n}: {ask:?}");
        assert!(
            grows(*now, ask.size),
            "step {n}: it covers, {ask:?} {now:?}"
        );
        assert!(is_whole(ask.size), "step {n}: {ask:?}");
        let over = (ask.size.width - now.width).max(ask.size.height - now.height);
        assert!(over < 1.0, "step {n}: no more than it has, {ask:?} {now:?}");
    }
}

#[test]
fn a_window_turned_round_is_asked_from_where_it_is_seen() {
    let mut f = fixture("");
    let (id, filled) = to_fill(&mut f);
    let mut said = None;
    for _ in 0..12 {
        said = Some(f.ask(id, QUICK, said).0.size);
        f.step();
    }
    let out = said.unwrap();
    f.user(Command::Restore(id));
    let (ask, now) = f.ask(id, QUICK, said);
    assert!(
        grows(now, ask.size) && grows(ask.size, out),
        "{ask:?} {now:?}"
    );
    assert!(ask.size.width < filled.width - 1.0, "{ask:?}");
    // And round again: it grows from there, asked no less than it has.
    f.step();
    f.user(Command::Fill(id));
    let all = f.asks(id, 0, true);
    let sizes: Vec<Size> = all.iter().map(|(ask, _)| ask.size).collect();
    assert!(sizes.is_sorted_by(|a, b| grows(*a, *b)), "{sizes:?}");
    assert!(all.iter().all(|(ask, now)| grows(*now, ask.size)));
    assert_eq!(all.last().unwrap().0, Ask::at_rest(filled));
}

#[test]
fn by_hand_and_in_the_hand_a_window_is_asked_for_the_size_it_has() {
    let mut f = fixture("");
    let id = f.open();
    f.settle();
    let home = f.placed(id);
    let wide = Rect::new(home.x, home.y, home.width + 200.0, home.height + 50.0);
    f.stage.size(id, wide);
    assert_eq!(f.ask(id, UNKNOWN, None).0, Ask::by_hand(size_of(wide)));
    // Let go where the desktop has it, it goes back, asked on the way.
    f.stage.let_go(id, None, None);
    f.step();
    let (ask, now) = f.ask(id, UNKNOWN, Some(size_of(wide)));
    let covering = Size::new(now.width.ceil(), now.height.ceil());
    assert_eq!(ask, Ask::on_the_way(covering));
    // Caught by its title bar on the way, it keeps the size it has.
    let held = size_of(f.stage.hold(id, false).unwrap());
    assert!(
        held.width > home.width + 1.0 && held.width < wide.width,
        "{held:?}"
    );
    f.stage
        .drag(id, Rect::new(300.0, 200.0, held.width, held.height));
    f.step();
    assert_eq!(f.ask(id, UNKNOWN, Some(now)).0, Ask::at_rest(held));
}

#[test]
fn placed_at_once_a_window_is_asked_for_its_place_only() {
    for motion in ["reduce_motion = true", "speed = 0"] {
        let mut f = fixture(motion);
        let (id, to) = to_fill(&mut f);
        assert_eq!(f.ask(id, UNKNOWN, None).0, Ask::at_rest(to), "{motion}");
    }
}
