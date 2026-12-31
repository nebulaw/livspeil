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

/// Where the clock has `node`, with its translation: before the last pixel
/// of a change of size is taken.
fn clock(tree: &Tree, node: NodeId) -> Option<Rect> {
    let (Some(Prop::Frame(r)), Some(Prop::Translate(by))) = (
        tree.shown(node, PropKind::Frame),
        tree.shown(node, PropKind::Translate),
    ) else {
        return None;
    };
    Some(Rect::new(r.x + by.x, r.y + by.y, r.width, r.height))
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
            style: livspeil_desk::WindowStyle::Framed,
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
        let mut at = clock(tree, node).expect("seen");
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
        let away: Vec<SurfaceId> = self.desktop.minimized().map(Surface::id).collect();
        let all = windows.len() + away.len();
        assert_eq!(tree.len(), 2 + groups + all, "nothing is left");
        for id in away {
            assert_eq!(self.stage.space(id), None, "{id} is drawn");
            assert!(self.seen(id).1 == 0.0 && self.inert(self.node(id)), "{id}");
        }
        for (i, id) in windows {
            if self.stage.is_held(id) {
                continue;
            }
            let (at, opacity) = self.seen(id);
            let here = i == self.desktop.shown_workspace();
            assert_eq!(opacity, if here { 1.0 } else { 0.0 }, "{id}");
            assert_eq!(at, self.placed(id), "{id}");
            assert!(!self.inert(self.node(id)), "{id}");
            assert!(!self.stage.is_still(self.node(id)), "{id} is in its group");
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
fn a_minimized_window_goes_down_and_comes_back_from_there() {
    let mut f = fixture("");
    let w = f.open();
    f.settle();
    let home = f.placed(w);
    f.user(Command::Minimize(w));
    f.step();
    f.step();
    let (at, opacity) = f.seen(w);
    assert!(at.y > home.y && at.y < home.y + 48.5, "down: {at:?}");
    assert_eq!((at.x, at.width), (home.x, home.width), "it does not scale");
    assert!(opacity > 0.0 && opacity < 1.0 && f.inert(f.node(w)));
    assert_eq!(f.stage.space(w), Some(f.space(0)), "it is still seen");
    f.settle();
    assert_eq!((f.stage.space(w), f.seen(w).1), (None, 0.0), "nowhere");
    assert!(f.stage.take_arrived(), "and what draws it hears of that");
    f.user(Command::Focus(w));
    f.step();
    let (at, opacity) = f.seen(w);
    assert!(at.y > home.y && opacity < 1.0 && !f.inert(f.node(w)));
    assert_eq!(f.stage.space(w), Some(f.space(0)));
    f.settle();
    assert_eq!(f.seen(w), (home, 1.0));
}

#[test]
fn a_window_minimized_and_wanted_at_once_turns_round() {
    let mut f = fixture("");
    let w = f.open();
    f.settle();
    let home = f.placed(w);
    f.user(Command::Minimize(w));
    f.step();
    f.step();
    let seen = f.seen(w);
    f.user(Command::Focus(w));
    assert_eq!(f.seen(w), seen, "nothing jumps");
    assert!(!f.inert(f.node(w)));
    // And away again, before it was there.
    f.step();
    f.user(Command::Minimize(w));
    f.settle();
    assert_eq!(f.stage.space(w), None);
    f.user(Command::Focus(w));
    f.settle();
    assert_eq!(f.seen(w), (home, 1.0));
}

#[test]
fn a_minimized_window_of_another_workspace_comes_in_with_it() {
    let mut f = fixture("");
    f.two_spaces();
    let w = f.open();
    f.settle();
    f.user(Command::Minimize(w));
    f.user(Command::ShowWorkspace(1));
    f.settle();
    assert_eq!(f.stage.space(w), None);
    f.user(Command::Focus(w));
    f.step();
    assert_eq!(f.seen(w).1, 1.0, "one motion at a time");
    f.settle();
    assert_eq!(f.seen(w), (f.placed(w), 1.0));
    // Closed while it is away, there is nothing to see of it.
    f.user(Command::Minimize(w));
    f.settle();
    let node = f.node(w);
    f.close(w);
    assert!(f.stage.seen(node).is_none());
}

#[test]
fn under_reduce_motion_a_minimized_window_only_fades() {
    let mut f = fixture("reduce_motion = true");
    let w = f.open();
    f.settle();
    let home = f.placed(w);
    f.user(Command::Minimize(w));
    f.step();
    let (at, opacity) = f.seen(w);
    assert!(at == home && opacity < 1.0, "{at:?} {opacity}");
    f.settle();
    f.user(Command::Focus(w));
    f.step();
    assert_eq!(f.seen(w).0, home);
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
                // With no picture it is asked for the size it left with; with
                // one that covers it, for nothing else.
                assert_eq!(f.ask(w, None).0.size, size, "it keeps its size");
                let covering = Size::new(W, 800.0);
                assert_eq!(f.ask(w, Some(covering)).0.size, covering);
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
    let own = |f: &Fixture| clock(&f.stage.tree, f.node(w)).unwrap();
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
                style: livspeil_desk::WindowStyle::Framed,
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
    f.stage.nudge(Vec2::new(-1.0, 0.0), false);
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    while f.step() {
        lo = lo.min(x_of(&f, w) - home);
        hi = hi.max(x_of(&f, w) - home);
    }
    assert!((-8.01..-7.0).contains(&lo) && hi < 0.01, "{lo} {hi}");
    assert_eq!(x_of(&f, w), home);
    // A switch in the middle of it still ends where it should.
    f.two_spaces();
    f.stage.nudge(Vec2::new(0.0, 1.0), true);
    f.step();
    f.user(Command::ShowWorkspace(1));
    f.stage.nudge(Vec2::new(0.0, 1.0), true);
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
    f.stage.nudge(Vec2::new(1.0, 0.0), false);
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
                .chain(f.desktop.minimized().map(Surface::id))
                .collect();
            let some = (!ids.is_empty()).then(|| ids[next(ids.len() as u64) as usize]);
            let index = next(f.desktop.workspaces().len() as u64) as usize;
            let command = match (next(17), some) {
                (0 | 1, _) => {
                    f.open();
                    None
                }
                (2, Some(w)) => {
                    f.close(w);
                    None
                }
                (3, Some(w)) if next(2) == 0 => {
                    f.stage.hold_edge(w);
                    if next(2) == 0 {
                        f.stage.size(w, Rect::new(10.0, 20.0, 300.0, 200.0));
                    }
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
                    f.stage.nudge(Vec2::new(1.0, 0.0), next(2) == 0);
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
                (13 | 14, Some(w)) => Some(Command::Minimize(w)),
                (15, Some(w)) => Some(Command::Focus(w)),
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

impl Fixture {
    /// What the app of `id` is asked to draw for now, having been asked for
    /// `said` last, and how large its window is seen.
    fn ask(&self, id: SurfaceId, said: Option<Size>) -> (Ask, Size) {
        let seen = self.stage.seen(self.node(id)).expect("seen");
        let now = Size::new(seen.frame.width, seen.frame.height);
        (self.stage.ask(id, &seen, said), now)
    }

    /// What it is asked for in each step until it is there, with the size it
    /// is seen at then; the stage is told what it asked last, as it is in use.
    fn asks(&mut self, id: SurfaceId, mut said: Size) -> Vec<(Size, Size)> {
        let mut all = Vec::new();
        for _ in 0..1000 {
            let (ask, now) = self.ask(id, Some(said));
            assert!(!ask.by_hand);
            said = ask.size;
            all.push((ask.size, now));
            if !self.step() {
                all.push((self.ask(id, Some(said)).0.size, now));
                return all;
            }
        }
        panic!("it never comes to rest");
    }
}

fn size_of(rect: Rect) -> Size {
    Size::new(rect.width, rect.height)
}

/// Whether a picture of size `picture` covers a window of size `window`.
fn covers(picture: Size, window: Size) -> bool {
    picture.width >= window.width && picture.height >= window.height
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

/// D119: a window that grows has its app draw for its place at once, and no
/// other size on the way.
#[test]
fn a_window_that_grows_has_its_app_draw_for_its_place_at_once() {
    let mut f = fixture("");
    let (id, from, to) = to_fill(&mut f);
    let all = f.asks(id, from);
    assert!(all.len() > 20, "steps: {}", all.len());
    for (n, (asked, now)) in all.iter().enumerate() {
        assert_eq!(*asked, to, "step {n}");
        assert!(covers(to, *now), "step {n}: {now:?}");
    }
}

/// One that shrinks keeps its picture, which covers it all the way, and its
/// app draws for its place when it is there: nothing of it is ever bare.
#[test]
fn a_window_that_shrinks_keeps_its_picture_until_it_is_there() {
    let mut f = fixture("");
    let (id, from, to) = to_fill(&mut f);
    f.settle();
    f.user(Command::Restore(id));
    let all = f.asks(id, to);
    let there = all.iter().position(|(asked, _)| *asked == from).unwrap();
    assert!(there > 10, "kept on the way: {there} of {}", all.len());
    for (n, (asked, now)) in all.iter().enumerate() {
        assert!(*asked == to || *asked == from, "step {n}: {asked:?}");
        assert!(covers(*asked, *now), "step {n}: {asked:?} {now:?}");
        // Asked for its place, it is seen at exactly that size.
        assert!(n < there || *now == from, "step {n}: {now:?}");
    }
    // It is there within a pixel of the clock, long before the clock rests.
    assert!(there + 10 < all.len(), "{there} of {}", all.len());
}

/// Wider and less high: one size that covers both ends, then its place.
#[test]
fn a_window_that_grows_one_way_and_shrinks_the_other_is_asked_twice() {
    let mut f = fixture("");
    let id = f.open();
    f.settle();
    let from = f.placed(id);
    let to = Rect::new(from.x, from.y, from.width + 300.0, from.height - 150.0);
    f.user(Command::Place {
        surface: id,
        rect: to,
    });
    let covering = Size::new(to.width, from.height);
    let all = f.asks(id, size_of(from));
    let mut asked: Vec<Size> = all.iter().map(|(asked, _)| *asked).collect();
    asked.dedup();
    assert_eq!(asked, [covering, size_of(to)]);
    assert!(all.iter().all(|(asked, now)| covers(*asked, *now)));
}

/// Turned round half way, a window keeps the picture it has: its app draws
/// again when it is where it goes now.
#[test]
fn a_window_turned_round_keeps_its_picture() {
    let mut f = fixture("");
    let (id, from, to) = to_fill(&mut f);
    let mut said = from;
    for _ in 0..12 {
        said = f.ask(id, Some(said)).0.size;
        f.step();
    }
    assert_eq!(said, to);
    f.user(Command::Restore(id));
    let all = f.asks(id, said);
    let mut asked: Vec<Size> = all.iter().map(|(asked, _)| *asked).collect();
    asked.dedup();
    assert_eq!(asked, [to, from]);
    assert!(all.iter().all(|(asked, now)| covers(*asked, *now)));
    // And round again before it is there: its picture still covers.
    f.user(Command::Fill(id));
    for _ in 0..6 {
        f.step();
    }
    f.user(Command::Restore(id));
    let all = f.asks(id, to);
    assert!(all.iter().all(|(asked, now)| covers(*asked, *now)));
    assert_eq!(all.last().unwrap().0, from);
}

#[test]
fn by_hand_and_in_the_hand_a_window_is_asked_for_the_size_it_has() {
    let mut f = fixture("");
    let id = f.open();
    f.settle();
    let home = f.placed(id);
    let wide = Rect::new(home.x, home.y, home.width + 200.0, home.height + 50.0);
    f.stage.size(id, wide);
    let by_hand = Ask {
        size: size_of(wide),
        by_hand: true,
    };
    assert_eq!(f.ask(id, None).0, by_hand);
    // Let go where the desktop has it, it goes back with the picture it has.
    f.stage.let_go(id, None, None);
    f.step();
    let (ask, now) = f.ask(id, Some(size_of(wide)));
    assert_eq!(ask.size, size_of(wide));
    assert!(!ask.by_hand && covers(ask.size, now));
    // Caught by its title bar on the way, it keeps the size it has, and its
    // app draws for that.
    let held = size_of(f.stage.hold(id, false).unwrap());
    assert!(
        held.width > home.width + 1.0 && held.width < wide.width,
        "{held:?}"
    );
    f.stage
        .drag(id, Rect::new(300.0, 200.0, held.width, held.height));
    f.step();
    assert_eq!(f.ask(id, Some(size_of(wide))).0.size, held);
}

#[test]
fn placed_at_once_a_window_is_asked_for_its_place_only() {
    for motion in ["reduce_motion = true", "speed = 0"] {
        let mut f = fixture(motion);
        let (id, from, to) = to_fill(&mut f);
        assert_eq!(f.ask(id, Some(from)).0.size, to, "{motion}");
    }
}

/// The last pixel of a change of size is taken at once, and the edge that is
/// where it goes stays there.
#[test]
fn the_last_pixel_of_a_way_is_taken_at_once() {
    // More than a pixel to go: as the clock has it.
    assert_eq!(
        changes::last_pixel(100.0, 250.0, 100.0, 400.0),
        (100.0, 250.0, false)
    );
    // Growing to the right, within the last pixel.
    assert_eq!(
        changes::last_pixel(100.0, 399.4, 100.0, 400.0),
        (100.0, 400.0, true)
    );
    // Growing to the left: the right edge at 500 stays.
    assert_eq!(
        changes::last_pixel(100.5, 399.5, 100.0, 400.0),
        (100.0, 400.0, true)
    );
    // Still far from its place, at nearly its size: it goes on moving, the
    // edge that is nearer to where it goes where the clock has it.
    assert_eq!(
        changes::last_pixel(300.0, 400.25, 100.0, 400.0),
        (300.0, 400.0, true)
    );
    assert_eq!(
        changes::last_pixel(300.0, 399.75, 100.0, 400.0),
        (299.75, 400.0, true)
    );
    // A length that does not change is there.
    assert_eq!(
        changes::last_pixel(40.0, 400.0, 100.0, 400.0),
        (40.0, 400.0, true)
    );
}

/// A window that only moves is seen where the clock has it, in every step.
#[test]
fn a_window_that_only_moves_is_seen_where_the_clock_has_it() {
    let mut f = fixture("");
    let id = f.open();
    f.settle();
    let home = f.placed(id);
    let node = f.node(id);
    for to in [(home.x + 437.0, home.y + 91.0), (3.0, 7.0), (511.3, 5.7)] {
        let rect = Rect::new(to.0, to.1, home.width, home.height);
        f.user(Command::Place { surface: id, rect });
        let mut steps = 0;
        while f.step() {
            let clock = clock(&f.stage.tree, node).unwrap();
            assert_eq!(f.stage.seen(node).unwrap().frame, clock, "step {steps}");
            steps += 1;
        }
        assert!(steps > 10, "{steps}");
    }
}

/// A tile that moves far and changes its size a little is not seen where it
/// goes before it is there: within the last pixel of its size its place is
/// still the clock's, to a pixel.
#[test]
fn a_window_that_moves_far_and_changes_size_a_little_stays_on_its_way() {
    let mut f = fixture("");
    let id = f.open();
    f.settle();
    let home = f.placed(id);
    let node = f.node(id);
    for wider in [-6.0, 6.0] {
        let from = f.placed(id);
        let far = if from.x > 300.0 { 20.0 } else { 520.0 };
        let rect = Rect::new(far, home.y, from.width + wider, home.height);
        f.user(Command::Place { surface: id, rect });
        while f.step() {
            let clock = clock(&f.stage.tree, node).unwrap();
            let seen = f.stage.seen(node).unwrap().frame;
            assert!((seen.x - clock.x).abs() <= 1.0, "{seen:?} for {clock:?}");
            assert!(
                (seen.width - clock.width).abs() <= 1.0,
                "{seen:?} for {clock:?}"
            );
        }
    }
}

/// Taken by its title bar in the last pixel of its way, a window stays where
/// it is seen, at the size its app drew for.
#[test]
fn a_window_taken_in_the_last_pixel_of_its_way_stays_as_it_is_seen() {
    let mut f = fixture("");
    let (id, from, to) = to_fill(&mut f);
    f.settle();
    f.user(Command::Restore(id));
    let node = f.node(id);
    while f.step() {
        let clock = size_of(clock(&f.stage.tree, node).unwrap());
        if clock != from && (clock.width - from.width).abs() < 0.9 {
            break;
        }
    }
    let seen = f.stage.seen(node).unwrap().frame;
    assert_eq!(size_of(seen), from, "within the last pixel");
    assert_ne!(size_of(clock(&f.stage.tree, node).unwrap()), from);
    assert_eq!(f.stage.hold(id, false), Some(seen), "nothing jumps");
    f.step();
    assert_eq!(
        f.ask(id, Some(to)).0.size,
        from,
        "its app is asked for no other size"
    );
}

/// Whether two places are the same but for the rounding of sums.
fn same(a: Rect, b: Rect) -> bool {
    (a.x - b.x).abs() < 0.01 && (a.y - b.y).abs() < 0.01 && size_of(a) == size_of(b)
}

impl Fixture {
    /// Where window `id` is seen on the screen.
    fn at(&self, id: SurfaceId) -> Rect {
        self.seen(id).0
    }
}

/// Three workspaces with a window each; the middle one, which is shown, is
/// removed and `steps` later its window is on its way over to a neighbour.
/// Returns the neighbour's window, the carried one, and the one on the
/// workspace that is still hidden.
fn mid_carry(motion: &str, steps: usize) -> (Fixture, SurfaceId, SurfaceId, SurfaceId) {
    let mut f = fixture(motion);
    let first = f.open();
    f.user(Command::AddWorkspace);
    let middle = f.open();
    f.user(Command::AddWorkspace);
    let last = f.open();
    f.user(Command::ShowWorkspace(1));
    f.settle();
    f.user(Command::RemoveWorkspace);
    for _ in 0..steps {
        f.step();
    }
    let (here, hidden) = if f.desktop.shown_workspace() == 0 {
        (first, last)
    } else {
        (last, first)
    };
    (f, here, middle, hidden)
}

const RULES: [&str; 2] = ["", "interrupt = \"continue\""];

/// The windows of a removed workspace stand still while the one they go to
/// slides in under them, whatever `interrupt` says.
#[test]
fn a_carried_window_stands_still() {
    for motion in RULES {
        let (mut f, here, carried, _) = mid_carry(motion, 1);
        let home = f.placed(carried);
        let mut slid = 0.0_f32;
        loop {
            assert_eq!(f.at(carried), home, "{motion}");
            slid = slid.max((f.at(here).x - f.placed(here).x).abs());
            if !f.step() {
                break;
            }
        }
        assert!(slid > W / 2.0, "the other one slid: {slid}");
        assert_eq!(f.at(here), f.placed(here));
    }
}

/// A second switch takes the carried windows along with their new workspace,
/// from where they are seen: they do not jump.
#[test]
fn a_carried_window_goes_along_with_a_second_switch() {
    for motion in RULES {
        let (mut f, here, carried, _) = mid_carry(motion, 3);
        let home = f.placed(carried);
        let other = 1 - f.desktop.shown_workspace();
        f.user(Command::ShowWorkspace(other));
        assert!(same(f.at(carried), home), "{motion}: no jump");
        let apart = |f: &Fixture| {
            let off = |id| f.at(id).x - f.placed(id).x;
            (off(carried) - off(here)).abs()
        };
        let (mut last, mut x) = (apart(&f), home.x);
        loop {
            f.step();
            let (seen, opacity) = f.seen(carried);
            if opacity == 0.0 {
                break; // Gone with its workspace, which is hidden now.
            }
            assert!(
                (seen.x - x).abs() < W / 4.0,
                "{motion}: {} after {x}",
                seen.x
            );
            // It comes to its place in the workspace that leaves.
            let now = apart(&f);
            assert!(now <= last + 0.01, "{motion}: {now} after {last}");
            (last, x) = (now, seen.x);
        }
        assert!(last < W / 100.0, "{motion}: it came to its place, {last}");
    }
}

/// The pointer takes a window while workspaces slide, a carried one or one
/// that comes in: it stays under the pointer, and goes to its place from there.
#[test]
fn a_window_taken_while_workspaces_slide_stays_under_the_pointer() {
    for motion in RULES {
        for take_carried in [true, false] {
            let what = format!("{motion}, carried: {take_carried}");
            let (mut f, here, carried, _) = mid_carry(motion, 3);
            let w = if take_carried { carried } else { here };
            let seen = f.at(w);
            let taken = f.stage.hold(w, false).unwrap();
            assert!(same(taken, seen), "{what}: {taken:?} at {seen:?}");
            assert!(same(f.at(w), seen), "{what}: it stops where it is seen");
            let to = Rect::new(seen.x + 40.0, seen.y + 25.0, seen.width, seen.height);
            f.stage.drag(w, to);
            for step in 0..200 {
                f.step();
                assert_eq!(f.at(w), to, "{what}, step {step}");
            }
            let home = f.placed(w);
            f.stage.let_go(w, Some(home), None);
            assert_eq!(f.at(w), to, "{what}: let go, it starts there");
            f.settle();
            assert_eq!(f.at(w), home, "{what}");
            assert_eq!(f.at(carried), f.placed(carried), "{what}");
        }
    }
}

/// A slide is as it was before workspaces were on the scene.
#[test]
fn a_switch_slides_as_it_did() {
    let mut f = fixture("");
    f.two_spaces();
    let w = f.open();
    f.settle();
    let home = f.placed(w).x;
    f.user(Command::ShowWorkspace(1));
    let mut step = 0;
    while f.step() {
        step += 1;
        let gone = f.at(w).x - home;
        let was = before(W, 0.0, 1.0, step) - W;
        assert!(
            (gone - was).abs() < 0.01 * W,
            "step {step}: {gone}, was {was}"
        );
    }
    assert!(step > 30, "{step}");
}

/// The nudge of a refused key goes about 8 px and takes the time of a move,
/// three times as far for a window with no gaps around it to show it; it
/// follows the settings of workspaces, not of windows.
#[test]
fn a_nudge_is_seen_and_follows_the_workspaces() {
    let nudged = |motion: &str, far: bool| {
        let mut f = fixture(motion);
        let w = f.open();
        f.settle();
        let home = f.at(w).x;
        f.stage.nudge(Vec2::new(1.0, 0.0), far);
        let mut out = Vec::new();
        for _ in 0..80 {
            f.step();
            out.push(f.at(w).x - home);
        }
        out
    };
    let most = |out: Vec<f32>| out.into_iter().fold(0.0_f32, f32::max);
    // Seen: more than a third of the way out for a tenth of a second.
    let steps = |far: bool, px: f32| nudged("", far).iter().filter(|x| **x > px).count();
    let tenth = usize::try_from(100 / STEP.as_millis()).unwrap();
    assert!(steps(false, 2.7) >= tenth, "{}", steps(false, 2.7));
    assert!(steps(true, 8.0) >= tenth, "{}", steps(true, 8.0));
    assert!((23.0..24.1).contains(&most(nudged("", true))));
    let most = |motion: &str| most(nudged(motion, false));
    assert!((7.7..8.1).contains(&most("")));
    assert!(most("[overrides.windows]\nspeed = 0\n") > 7.0);
    assert_eq!(most("[overrides.workspaces]\nspeed = 0\n"), 0.0);
    assert_eq!(most("[changes.nudge]\nspeed = 0\n"), 0.0);
    assert!(
        most("[changes.workspace]\nspeed = 0\n") > 7.0,
        "its own kind"
    );
    // Whatever the style, it goes as far.
    let spring = "{ response = 0.3, damping = 0.5 }";
    let custom = |window: &str| {
        format!(
            "profile = \"mine\"\n[profiles.mine]\nmicro = {spring}\nstandard = {spring}\n\
             large = {spring}\nwindow = {window}\n"
        )
    };
    for window in [spring, "{ response = 0.3, damping = 4.0 }"] {
        let most = most(&custom(window));
        assert!((7.0..8.1).contains(&most), "{window}: {most}");
    }
}

/// The screen does not go dark while one workspace fades into another, and it
/// is over soon (the owner, Eden 0.1.15 candidate 1: flickery and slow).
#[test]
fn a_crossfade_does_not_go_dark_and_is_short() {
    let (mut f, [a, b, _]) = three_spaces("reduce_motion = true");
    f.user(Command::ShowWorkspace(0));
    let mut steps = 0;
    while f.step() {
        steps += 1;
        let (to, from) = (f.seen(a).1, f.seen(b).1);
        let covered = 1.0 - (1.0 - to) * (1.0 - from);
        assert!(covered > 0.95, "step {steps}: {to} over {from}");
    }
    let took = STEP * steps;
    assert!(took < Duration::from_millis(400), "{took:?}");
    assert_eq!((f.seen(a).1, f.seen(b).1), (1.0, 0.0));
}

/// Shown again half way, a workspace goes on from how it is seen: nothing
/// flashes, whatever `interrupt` says.
#[test]
fn a_crossfade_turned_round_goes_on_from_what_is_seen() {
    for rule in ["", "interrupt = \"finish\"\n", "interrupt = \"continue\"\n"] {
        let (mut f, spaces) = three_spaces(&format!("reduce_motion = true\n{rule}"));
        let seen = |f: &Fixture| spaces.map(|w| f.seen(w).1);
        f.user(Command::ShowWorkspace(2));
        for next in [1, 0, 2, 1] {
            for _ in 0..9 {
                f.step();
            }
            let before = seen(&f);
            f.user(Command::ShowWorkspace(next));
            assert_eq!(seen(&f), before, "{rule}to {next}");
        }
        f.settle();
        assert_eq!(seen(&f), [0.0, 1.0, 0.0]);
    }
}

/// With the slide turned off the windows of a removed workspace still move to
/// the places they get in the other one.
#[test]
fn without_a_slide_carried_windows_still_move_to_their_places() {
    let mut f = fixture("[changes.workspace]\nspeed = 0\n");
    f.open();
    f.user(Command::SetLayout(Layout::Dwindle));
    f.user(Command::AddWorkspace);
    f.user(Command::SetLayout(Layout::Dwindle));
    let w = f.open();
    f.settle();
    let from = f.at(w);
    f.user(Command::RemoveWorkspace);
    assert_ne!(f.placed(w), from, "it shares the room now");
    assert_eq!(f.at(w), from, "it starts where it was");
    f.step();
    let on_its_way = f.at(w);
    assert!(on_its_way != from && on_its_way != f.placed(w));
    f.settle();
    assert_eq!(f.at(w), f.placed(w));
}

/// Three workspaces with a window each, the second one shown.
fn three_spaces(motion: &str) -> (Fixture, [SurfaceId; 3]) {
    let mut f = fixture(motion);
    let a = f.open();
    f.user(Command::AddWorkspace);
    let b = f.open();
    f.user(Command::AddWorkspace);
    let c = f.open();
    f.user(Command::ShowWorkspace(1));
    f.settle();
    (f, [a, b, c])
}

/// With `continue` a third workspace never takes the place of one that is
/// still seen: it comes in from beyond.
#[test]
fn a_third_workspace_does_not_replace_one_that_is_seen() {
    let (mut f, [a, b, c]) = three_spaces("interrupt = \"continue\"");
    f.user(Command::ShowWorkspace(2));
    for _ in 0..3 {
        f.step();
    }
    let off = |f: &Fixture, id| f.at(id).x - f.placed(id).x;
    let (was_b, was_c) = (f.at(b), f.at(c));
    f.user(Command::ShowWorkspace(0));
    assert!(
        same(f.at(b), was_b) && same(f.at(c), was_c),
        "nothing jumps"
    );
    assert_eq!(
        (f.seen(b).1, f.seen(c).1),
        (1.0, 1.0),
        "nothing goes at once"
    );
    assert!(
        (off(&f, a) - (off(&f, b) - W)).abs() < 0.1,
        "from beyond it"
    );
    f.settle();
    assert_eq!(f.at(a), f.placed(a));
}

/// Reduce Motion is turned on during a slide and another workspace shown: the
/// one that left already does not come back to fade.
#[test]
fn a_crossfade_during_a_slide_is_of_two_workspaces() {
    for back in [false, true] {
        let (mut f, [a, b, c]) = three_spaces("");
        f.user(Command::ShowWorkspace(2));
        for _ in 0..3 {
            f.step();
        }
        let config = MotionConfig::parse("reduce_motion = true").unwrap();
        f.stage.set_motion(&config);
        f.user(Command::ShowWorkspace(if back { 1 } else { 0 }));
        let (to, other) = if back { (b, a) } else { (a, b) };
        assert_eq!(f.seen(other).1, 0.0, "back {back}: gone");
        assert!(f.seen(c).1 > 0.9, "back {back}: it starts to fade");
        // It fades once the other one is over it.
        for _ in 0..12 {
            f.step();
        }
        let fading = f.seen(c).1;
        assert!(fading > 0.1 && fading < 1.0, "back {back}: {fading}");
        f.settle();
        assert_eq!((f.seen(to).1, f.seen(c).1), (1.0, 0.0));
    }
}

/// Between two looks at the desktop the workspace that is fading away is shown
/// again and removed, and the one before is shown. The switch still ends.
#[test]
fn a_crossfade_ends_when_the_workspace_that_leaves_is_removed() {
    let (mut f, [_, _, c]) = three_spaces("reduce_motion = true");
    f.user(Command::ShowWorkspace(2));
    f.step();
    let back = [
        Command::ShowWorkspace(1),
        Command::RemoveWorkspace,
        Command::ShowWorkspace(1),
    ];
    for command in back {
        f.desktop.command(Actor::User, command).unwrap();
    }
    f.follow();
    f.settle();
    assert!(!f.stage.book.is_turning(), "it is over");
    f.stage.hold(c, false);
    f.step();
    assert!(!f.stage.is_still(f.node(c)), "nothing slides: in its group");
}

/// An edge is taken of a carried window that is still coming to its place:
/// the pointer has it where the desktop has it.
#[test]
fn an_edge_of_a_carried_window_is_taken_where_the_desktop_has_it() {
    let (mut f, [a, b, _]) = three_spaces("interrupt = \"continue\"");
    f.user(Command::ShowWorkspace(0));
    for _ in 0..3 {
        f.step();
    }
    // Half way in, the first one is removed: its window goes to the second.
    f.user(Command::RemoveWorkspace);
    f.step();
    assert_eq!(f.desktop.shown_workspace(), 0);
    assert!((f.at(a).x - f.placed(a).x).abs() > 1.0, "still on its way");
    assert_eq!(f.stage.hold_edge(a), Some(f.placed(a)));
    f.stage.let_go(a, None, None);
    f.settle();
    assert_eq!((f.at(a), f.at(b)), (f.placed(a), f.placed(b)));
}

/// The shown workspace is removed under Reduce Motion: there is nothing left
/// to fade away over the one that comes, so that is there at once, and the
/// windows it takes over never go.
#[test]
fn a_removed_workspace_does_not_go_dark_without_motion() {
    let (mut f, [a, b, c]) = three_spaces("reduce_motion = true");
    f.user(Command::RemoveWorkspace);
    loop {
        assert_eq!(f.seen(b).1, 1.0, "the window that was looked at");
        assert_eq!(f.seen(a).1.max(f.seen(c).1), 1.0, "and what it joins");
        if !f.step() {
            break;
        }
    }
}

/// Two switches before anything is drawn: the one that was only to come in is
/// not seen, and cannot end the fade of the one that comes now.
#[test]
fn two_switches_at_once_still_fade() {
    let (mut f, [a, b, _]) = three_spaces("reduce_motion = true");
    f.user(Command::ShowWorkspace(2));
    f.user(Command::ShowWorkspace(0));
    let mut on_the_way = 0;
    while f.step() {
        let seen = f.seen(a).1;
        on_the_way += usize::from(seen > 0.05 && seen < 0.95);
        assert!(1.0 - (1.0 - seen) * (1.0 - f.seen(b).1) > 0.95, "no dark");
    }
    assert!(on_the_way > 3, "it fades: {on_the_way}");
}

/// An edge is held while windows of a removed workspace stand still: the
/// slide does not wait, as it is what brings the rest beside them.
#[test]
fn a_slide_under_carried_windows_does_not_wait() {
    for take_carried in [true, false] {
        let (mut f, here, carried, _) = mid_carry("", 3);
        let held = if take_carried { carried } else { here };
        f.stage.hold_edge(held);
        for _ in 0..100 {
            f.step();
        }
        assert_eq!(f.at(here).x, f.placed(here).x, "it is there");
        assert_eq!(f.at(carried).x, f.placed(carried).x);
        f.stage.let_go(held, None, None);
        f.settle();
    }
}
