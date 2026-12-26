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
                assert_eq!(f.stage.ask(w), Some(Ask::There(size)), "it keeps its size");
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

/// An app that draws for the size it heard of last, `takes` steps after it
/// began, and hears the next one when it has (as the Floor paces them).
struct Draws {
    takes: Option<usize>,
    heard: Option<Size>,
    drawing: Option<(usize, Size)>,
    drawn: Size,
}

impl Draws {
    /// One that takes `takes` steps for a picture, or never draws again.
    fn in_steps(takes: Option<usize>, drawn: Size) -> Self {
        Draws {
            takes,
            heard: None,
            drawing: None,
            drawn,
        }
    }
}

/// One step of a window on its way: where the clock has it, where it is seen,
/// and the size its app's picture is for.
#[derive(Clone, Copy, Debug)]
struct Step {
    clock: Size,
    seen: Size,
    picture: Size,
}

impl Fixture {
    fn clock(&self, id: SurfaceId) -> Size {
        size_of(changes::seen(&self.stage.tree, self.node(id)).expect("seen"))
    }

    /// One step as Live takes it: the app of `id` is asked, draws if it has
    /// had its time, and the clock goes on.
    fn step_with(&mut self, id: SurfaceId, app: &mut Draws, n: usize) -> Step {
        match self.stage.ask(id).expect("a window") {
            Ask::OnTheWay(rect) | Ask::Arriving(rect) => {
                // In these the content is all of the window.
                self.stage.asked(id, rect, size_of(rect));
                app.heard = Some(size_of(rect));
            }
            Ask::There(size) | Ask::ByHand(size) => app.heard = Some(size),
        }
        if let (Some(takes), Some((began, size))) = (app.takes, app.drawing)
            && n >= began + takes
        {
            (app.drawing, app.drawn) = (None, size);
            self.stage.drew(id, size);
        }
        if app.drawing.is_none()
            && let Some(heard) = app.heard.filter(|heard| *heard != app.drawn)
        {
            app.drawing = Some((n, heard));
        }
        let seen = self.stage.seen(self.node(id)).expect("seen").frame;
        let step = Step {
            clock: self.clock(id),
            seen: size_of(seen),
            picture: app.drawn,
        };
        self.step();
        step
    }

    /// The steps of window `id` until it is at rest and seen there.
    fn way(&mut self, id: SurfaceId, app: &mut Draws) -> Vec<Step> {
        let mut steps = Vec::new();
        for n in 0..1000 {
            steps.push(self.step_with(id, app, n));
            if !self.stage.is_moving() {
                return steps;
            }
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

fn apart(a: Size, b: Size) -> f32 {
    (a.width - b.width).abs().max((a.height - b.height).abs())
}

/// A floating window, the size it has, and the one it has when it fills the
/// screen, which it is told to do.
fn to_fill(f: &mut Fixture) -> (SurfaceId, Size, Size) {
    let id = f.open();
    f.settle();
    let from = size_of(f.placed(id));
    f.user(Command::Fill(id));
    (id, from, size_of(f.placed(id)))
}

/// D118: a window on its way to another size is as large as the picture its
/// app has drawn, in every step, whether the app draws in one step or in three.
#[test]
fn a_window_on_its_way_is_as_large_as_its_apps_picture() {
    for takes in [1, 3] {
        let mut f = fixture("");
        let (id, from, to) = to_fill(&mut f);
        let mut app = Draws::in_steps(Some(takes), from);
        f.stage.drew(id, from);
        let way = f.way(id, &mut app);
        assert!(way.len() > 20, "takes {takes}: steps {}", way.len());
        for (n, step) in way.iter().enumerate() {
            assert_eq!(step.seen, step.picture, "takes {takes}, step {n}");
        }
        let sizes: Vec<Size> = way.iter().map(|step| step.seen).collect();
        assert!(sizes.is_sorted_by(|a, b| grows(*a, *b)), "{sizes:?}");
        let mut different = sizes.clone();
        different.dedup();
        assert!(different.len() > 8 / takes, "takes {takes}: {different:?}");
        assert_eq!(way.last().unwrap().seen, to);
        assert_eq!(f.stage.ask(id), Some(Ask::There(to)));

        // And back.
        f.user(Command::Restore(id));
        let back = f.way(id, &mut app);
        for (n, step) in back.iter().enumerate() {
            assert_eq!(step.seen, step.picture, "takes {takes}, back, step {n}");
        }
        assert_eq!(back.last().unwrap().seen, from);
    }
}

/// An app is asked as far ahead as it takes, so one that keeps its pace has
/// its window where the clock has it.
#[test]
fn a_window_whose_app_keeps_its_pace_is_on_the_clock() {
    let mut f = fixture("");
    let (id, from, _) = to_fill(&mut f);
    let mut app = Draws::in_steps(Some(2), from);
    f.stage.drew(id, from);
    // The first time its pace is not known.
    f.way(id, &mut app);
    f.user(Command::Restore(id));
    let way = f.way(id, &mut app);
    for (n, pair) in way.windows(2).enumerate() {
        // A picture every other step: on the clock, then a step behind.
        let nearer = apart(pair[1].seen, pair[1].clock).min(apart(pair[1].seen, pair[0].clock));
        assert!(nearer <= 0.5, "step {n}: {:?}", pair[1]);
    }
}

/// An app that does not answer holds its window back for as long as it is
/// waited for, once: the next time it is not waited for.
#[test]
fn a_window_does_not_wait_long_for_an_app_that_does_not_answer() {
    let mut f = fixture("");
    let (id, from, to) = to_fill(&mut f);
    let mut app = Draws::in_steps(None, from);
    f.stage.drew(id, from);
    let patience = usize::try_from(trail::PATIENCE.as_millis() / STEP.as_millis()).unwrap();
    let way = f.way(id, &mut app);
    assert_eq!(way[2].seen, from, "it waits");
    for (n, step) in way.iter().enumerate().skip(patience + 1) {
        // No further behind than the clock was that long ago.
        let then = way[n - patience - 1].clock;
        // But for the part of a pixel that a whole size takes off.
        let whole = Size::new(step.seen.width + 0.5, step.seen.height + 0.5);
        assert!(grows(then, whole), "step {n}: {step:?} after {then:?}");
    }
    let clock_there = way.iter().position(|step| step.clock == to).unwrap();
    assert!(
        way.len() <= clock_there + patience + 3,
        "{} steps",
        way.len()
    );
    assert_eq!(way.last().unwrap().seen, to);

    f.user(Command::Restore(id));
    let back = f.way(id, &mut app);
    for (n, step) in back.iter().enumerate() {
        assert!(
            apart(step.seen, step.clock) <= 0.5,
            "back, step {n}: {step:?}"
        );
    }
}

/// Turned round half way, a window goes back from where it is seen, as large
/// as its app's picture all along.
#[test]
fn a_window_turned_round_stays_as_large_as_its_apps_picture() {
    let mut f = fixture("");
    let (id, from, to) = to_fill(&mut f);
    let mut app = Draws::in_steps(Some(2), from);
    f.stage.drew(id, from);
    let out: Vec<Step> = (0..12).map(|n| f.step_with(id, &mut app, n)).collect();
    let turned = out.last().unwrap().seen;
    assert!(grows(from, turned) && grows(turned, to) && turned != to);
    f.user(Command::Restore(id));
    // The app goes on drawing what it had begun.
    app.drawing = app.drawing.map(|(_, size)| (0, size));
    let back = f.way(id, &mut app);
    for (n, step) in back.iter().enumerate() {
        assert_eq!(step.seen, step.picture, "step {n}");
        assert!(grows(step.seen, to), "step {n}: no further than it went");
    }
    assert_eq!(back.last().unwrap().seen, from);
}

#[test]
fn by_hand_and_in_the_hand_a_window_goes_by_the_clock() {
    let mut f = fixture("");
    let id = f.open();
    f.settle();
    let home = f.placed(id);
    let wide = Rect::new(home.x, home.y, home.width + 200.0, home.height + 50.0);
    f.stage.size(id, wide);
    assert_eq!(f.stage.ask(id), Some(Ask::ByHand(size_of(wide))));
    // Let go where the desktop has it, it goes back after its app.
    f.stage.let_go(id, None, None);
    let mut app = Draws::in_steps(Some(2), size_of(wide));
    f.stage.drew(id, size_of(wide));
    for n in 0..4 {
        f.step_with(id, &mut app, n);
    }
    assert!(f.stage.is_behind(id));
    let node = f.node(id);
    let seen = f.stage.seen(node).unwrap().frame;
    // Caught by its title bar on the way, it stays where it is seen, at that
    // size, and its app is asked for that and no other.
    let held = f.stage.hold(id, false).unwrap();
    assert_eq!(held, seen, "nothing jumps");
    assert!(!f.stage.is_behind(id));
    assert!(
        held.width > home.width + 1.0 && held.width < wide.width,
        "{held:?}"
    );
    f.step();
    assert_eq!(f.stage.ask(id), Some(Ask::There(size_of(held))));
    assert_eq!(size_of(f.stage.seen(node).unwrap().frame), size_of(held));
}

#[test]
fn placed_at_once_a_window_is_asked_for_its_place_only() {
    for motion in ["reduce_motion = true", "speed = 0"] {
        let mut f = fixture(motion);
        let (id, _, to) = to_fill(&mut f);
        assert_eq!(f.stage.ask(id), Some(Ask::There(to)), "{motion}");
        assert!(!f.stage.is_behind(id));
    }
}

/// A window whose content is no picture (it is laid out at any size) has
/// nothing to wait for: it goes by the clock from its first way.
#[test]
fn a_window_without_a_picture_goes_by_the_clock() {
    let mut f = fixture("");
    let (id, from, to) = to_fill(&mut f);
    // Asked, as every window is, and never heard of a picture.
    let mut app = Draws::in_steps(None, from);
    let way = f.way(id, &mut app);
    for (n, step) in way.iter().enumerate() {
        assert!(apart(step.seen, step.clock) <= SAME, "step {n}: {step:?}");
    }
    let node = f.node(id);
    assert_eq!(size_of(f.stage.seen(node).unwrap().frame), to);
    assert!(!f.stage.is_behind(id));
}

/// A window that is sent away or closes while it is shown after its app stays
/// where it is seen, at the size its picture is for.
#[test]
fn a_window_that_leaves_after_its_app_stays_where_it_is_seen() {
    for sent in [false, true] {
        let mut f = fixture("");
        f.two_spaces();
        let (id, from, _) = to_fill(&mut f);
        let node = f.node(id);
        let mut app = Draws::in_steps(Some(3), from);
        f.stage.drew(id, from);
        for n in 0..8 {
            f.step_with(id, &mut app, n);
        }
        assert!(f.stage.is_behind(id), "shown after its app");
        let seen = f.stage.seen(node).unwrap().frame;
        assert!(apart(size_of(seen), f.clock(id)) > 2.0, "{seen:?}");
        if sent {
            f.user(Command::ToWorkspace {
                surface: id,
                index: 1,
            });
        } else {
            f.close(id);
        }
        assert!(!f.stage.trails[&node].shown().is_some(), "by the clock now");
        for step in 0..6 {
            let Some(now) = f.stage.seen(node) else { break };
            if !now.inert {
                break;
            }
            assert_eq!(
                size_of(now.frame),
                size_of(seen),
                "sent {sent}, step {step}"
            );
            assert!(
                (now.frame.y - seen.y).abs() < 0.01,
                "sent {sent}, step {step}"
            );
            f.step();
        }
        f.settle();
    }
}

/// A length on the way is whole, and an edge that is where it goes stays.
#[test]
fn a_window_on_its_way_keeps_the_edge_that_does_not_move() {
    // Growing to the right: the left edge is the clock's.
    assert_eq!(whole_span(100.0, 250.4, 100.0, 400.0), (100.0, 250.0));
    // Growing to the left from 300 to 100, the right edge at 500 stays.
    assert_eq!(whole_span(249.6, 250.4, 100.0, 400.0), (250.0, 250.0));
    assert_eq!(whole_span(248.3, 251.7, 100.0, 400.0), (248.0, 252.0));
    // Both edges on their way: the near one is the clock's.
    assert_eq!(whole_span(120.2, 300.6, 0.0, 800.0), (120.2, 301.0));
    // The last pixel is the length it goes to, also where that is not whole.
    assert_eq!(whole_span(100.2, 400.1, 100.0, 400.5), (100.2, 400.5));
}
