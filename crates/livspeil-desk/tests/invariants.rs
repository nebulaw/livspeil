// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Random commands and requests, from the person and from clients, with
//! stale and foreign handles and hostile text mixed in; after every step
//! the desktop's guarantees hold (plan section Z).

mod common;

use std::collections::HashSet;

use common::AREA;
use livspeil_desk::{
    Actor, Arrangement, ClientId, Command, Desktop, Direction, Event, Launch, LayerKind, Layout,
    Point, Rect, Request, Size, SurfaceId, WindowState, WorkspaceId, limits,
};
use proptest::prelude::*;

#[derive(Clone, Debug)]
enum Op {
    Connect(bool),
    Disconnect(u8),
    Open(u8, f32, f32, String),
    Retitle(u8, u8, String),
    SetAppId(u8, u8, String),
    AskSize(u8, u8, f32, f32),
    Attention(u8, u8),
    Fullscreen(u8, u8, bool),
    Minimized(u8, u8, bool),
    Destroy(u8, u8),
    Cmd(CmdOp),
    Area(f32, f32),
}

#[derive(Clone, Debug)]
enum CmdOp {
    Focus(u8),
    Move(u8, f32, f32),
    Place(u8, f32, f32, f32, f32),
    Arrange(u8, u8),
    Nudge(u8, u8),
    Resize(u8, u8, f32),
    Toward(u8),
    Cycle(bool),
    Swap(u8, u8),
    Float(u8),
    Layout(bool),
    Add,
    Remove,
    Show(u8),
    Step(bool),
    Send(u8, u8),
    ToggleFill(u8),
    ToggleFullscreen(u8),
    Minimize(u8),
    Close(u8),
    ForceClose(u8),
}

fn coord() -> impl Strategy<Value = f32> {
    prop_oneof![
        8 => -2000.0f32..3000.0,
        1 => Just(f32::NAN),
        1 => Just(f32::INFINITY),
    ]
}

/// Text with line breaks, controls and characters that reorder text.
fn text() -> impl Strategy<Value = String> {
    let chars = prop::sample::select(vec![
        'a', 'b', ' ', 'ქ', '\n', '\r', '\t', '\0', '\u{7}', '\u{1b}', '\u{7f}', '\u{85}',
        '\u{9f}', '\u{2028}', '\u{2029}', '\u{202A}', '\u{202E}', '\u{2066}', '\u{2069}',
        '\u{200E}',
    ]);
    prop::collection::vec(chars, 0..24).prop_map(|c| c.into_iter().collect())
}

/// Whether `text` is as the desktop keeps text: nothing that breaks or
/// reorders a line, nothing to trim.
fn clean(text: &str) -> bool {
    let bad = |c: char| {
        c.is_control()
            || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
    };
    !text.chars().any(bad) && text.trim() == text
}

fn cmd() -> impl Strategy<Value = CmdOp> {
    prop_oneof![
        any::<u8>().prop_map(CmdOp::Focus),
        (any::<u8>(), coord(), coord()).prop_map(|(s, x, y)| CmdOp::Move(s, x, y)),
        (any::<u8>(), coord(), coord(), coord(), coord())
            .prop_map(|(s, x, y, w, h)| CmdOp::Place(s, x, y, w, h)),
        (any::<u8>(), any::<u8>()).prop_map(|(s, a)| CmdOp::Arrange(s, a)),
        (any::<u8>(), any::<u8>()).prop_map(|(s, a)| CmdOp::Nudge(s, a)),
        (any::<u8>(), any::<u8>(), coord()).prop_map(|(s, a, by)| CmdOp::Resize(s, a, by / 4.0)),
        any::<u8>().prop_map(CmdOp::Toward),
        any::<bool>().prop_map(CmdOp::Cycle),
        (any::<u8>(), any::<u8>()).prop_map(|(a, b)| CmdOp::Swap(a, b)),
        any::<u8>().prop_map(CmdOp::Float),
        any::<bool>().prop_map(CmdOp::Layout),
        Just(CmdOp::Add),
        Just(CmdOp::Remove),
        any::<u8>().prop_map(CmdOp::Show),
        any::<bool>().prop_map(CmdOp::Step),
        (any::<u8>(), any::<u8>()).prop_map(|(s, w)| CmdOp::Send(s, w)),
        any::<u8>().prop_map(CmdOp::ToggleFill),
        any::<u8>().prop_map(CmdOp::ToggleFullscreen),
        any::<u8>().prop_map(CmdOp::Minimize),
        any::<u8>().prop_map(CmdOp::Close),
        any::<u8>().prop_map(CmdOp::ForceClose),
    ]
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        2 => any::<bool>().prop_map(Op::Connect),
        1 => any::<u8>().prop_map(Op::Disconnect),
        4 => (any::<u8>(), coord(), coord(), text()).prop_map(|(c, w, h, t)| Op::Open(c, w, h, t)),
        1 => (any::<u8>(), any::<u8>(), text()).prop_map(|(c, s, t)| Op::Retitle(c, s, t)),
        1 => (any::<u8>(), any::<u8>(), text()).prop_map(|(c, s, t)| Op::SetAppId(c, s, t)),
        1 => (any::<u8>(), any::<u8>(), coord(), coord()).prop_map(|(c, s, w, h)| Op::AskSize(c, s, w, h)),
        1 => (any::<u8>(), any::<u8>()).prop_map(|(c, s)| Op::Attention(c, s)),
        1 => (any::<u8>(), any::<u8>(), any::<bool>()).prop_map(|(c, s, f)| Op::Fullscreen(c, s, f)),
        1 => (any::<u8>(), any::<u8>(), any::<bool>()).prop_map(|(c, s, m)| Op::Minimized(c, s, m)),
        1 => (any::<u8>(), any::<u8>()).prop_map(|(c, s)| Op::Destroy(c, s)),
        10 => cmd().prop_map(Op::Cmd),
        1 => (100.0f32..2500.0, 100.0f32..1600.0).prop_map(|(w, h)| Op::Area(w, h)),
    ]
}

/// Every client and surface ever made, so stale ones are named too.
#[derive(Default)]
struct Seen {
    clients: Vec<ClientId>,
    surfaces: Vec<SurfaceId>,
}

impl Seen {
    fn client(&self, i: u8) -> Option<ClientId> {
        (!self.clients.is_empty()).then(|| self.clients[usize::from(i) % self.clients.len()])
    }

    fn surface(&self, i: u8) -> Option<SurfaceId> {
        (!self.surfaces.is_empty()).then(|| self.surfaces[usize::from(i) % self.surfaces.len()])
    }
}

const ARRANGEMENTS: [Arrangement; 7] = [
    Arrangement::LeftHalf,
    Arrangement::RightHalf,
    Arrangement::TopLeft,
    Arrangement::TopRight,
    Arrangement::BottomLeft,
    Arrangement::BottomRight,
    Arrangement::Centre,
];
const DIRECTIONS: [Direction; 4] = [
    Direction::Left,
    Direction::Right,
    Direction::Up,
    Direction::Down,
];

fn to_command(seen: &Seen, c: &CmdOp) -> Option<Command> {
    let s = |i| seen.surface(i);
    Some(match *c {
        CmdOp::Focus(i) => Command::Focus(s(i)?),
        CmdOp::Move(i, x, y) => Command::Move {
            surface: s(i)?,
            to: Point::new(x, y),
        },
        CmdOp::Place(i, x, y, w, h) => Command::Place {
            surface: s(i)?,
            rect: Rect::new(x, y, w, h),
        },
        CmdOp::Arrange(i, a) => Command::Arrange {
            surface: s(i)?,
            to: ARRANGEMENTS[usize::from(a) % ARRANGEMENTS.len()],
        },
        CmdOp::Nudge(i, a) => Command::Nudge {
            surface: s(i)?,
            direction: DIRECTIONS[usize::from(a) % 4],
        },
        CmdOp::Resize(i, a, by) => Command::Resize {
            surface: s(i)?,
            side: DIRECTIONS[usize::from(a) % 4],
            by,
        },
        CmdOp::Toward(a) => Command::FocusToward(DIRECTIONS[usize::from(a) % 4]),
        CmdOp::Cycle(back) => Command::Cycle { back },
        CmdOp::Swap(a, b) => Command::Swap(s(a)?, s(b)?),
        CmdOp::Float(i) => Command::ToggleFloat(s(i)?),
        CmdOp::Layout(t) => Command::SetLayout(if t { Layout::Dwindle } else { Layout::Floating }),
        CmdOp::Add => Command::AddWorkspace,
        CmdOp::Remove => Command::RemoveWorkspace,
        CmdOp::Show(n) => Command::ShowWorkspace(usize::from(n % 40)),
        CmdOp::Step(back) => Command::StepWorkspace { back },
        CmdOp::Send(i, n) => Command::ToWorkspace {
            surface: s(i)?,
            index: usize::from(n % 40),
        },
        CmdOp::ToggleFill(i) => Command::ToggleFill(s(i)?),
        CmdOp::ToggleFullscreen(i) => Command::ToggleFullscreen(s(i)?),
        CmdOp::Minimize(i) => Command::Minimize(s(i)?),
        CmdOp::Close(i) => Command::Close(s(i)?),
        CmdOp::ForceClose(i) => Command::ForceClose(s(i)?),
    })
}

/// What another client may not change: each window's owner, title, app id,
/// place and state.
type Snapshot = Vec<(SurfaceId, ClientId, String, String, Rect, WindowState)>;

fn snapshot(d: &Desktop, seen: &Seen) -> Snapshot {
    seen.surfaces
        .iter()
        .filter_map(|&id| d.surface(id))
        .map(|s| {
            (
                s.id(),
                s.owner(),
                s.title().to_owned(),
                s.app_id().to_owned(),
                s.rect(),
                s.state(),
            )
        })
        .collect()
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

/// The workspaces with a tile smaller than the smallest window (filled
/// windows' tiles too).
fn cramped(d: &Desktop) -> HashSet<WorkspaceId> {
    let min = limits::MIN_WINDOW;
    (0..d.workspaces().len())
        .filter(|&i| {
            d.tiles_on(i)
                .iter()
                .any(|(_, r)| r.width < min.width - 0.01 || r.height < min.height - 0.01)
        })
        .map(|i| d.workspaces()[i].id())
        .collect()
}

/// The desktop's guarantees.
fn check(d: &Desktop, seen: &Seen, events: &[Event]) -> Result<(), String> {
    let area = d.area();
    let n = d.workspaces().len();
    if n == 0 || n > limits::WORKSPACES || d.shown_workspace() >= n {
        return Err(format!("{n} workspaces, showing {}", d.shown_workspace()));
    }
    let shown: Vec<SurfaceId> = d.stack().map(|s| s.id()).collect();
    match d.focus() {
        Some(f) if !shown.contains(&f) => return Err(format!("focus {f} is not shown")),
        None if !shown.is_empty() => return Err("shown windows and no focus".into()),
        _ => {}
    }
    // Every window in exactly one layer, a window layer.
    let mut placed = HashSet::new();
    for l in d.layers() {
        for &id in l.surfaces() {
            if !placed.insert(id) {
                return Err(format!("{id} in two layers"));
            }
            if l.kind() != LayerKind::Windows {
                return Err(format!("{id} in {}", l.name()));
            }
            if d.surface(id).is_none() {
                return Err(format!("{id} in a layer but gone"));
            }
        }
    }
    for &id in &seen.surfaces {
        let Some(s) = d.surface(id) else {
            continue;
        };
        if !placed.contains(&id) {
            return Err(format!("{id} in no layer"));
        }
        if !clean(s.title()) || !clean(s.app_id()) {
            return Err(format!("{id} keeps {:?} / {:?}", s.title(), s.app_id()));
        }
        let r = s.rect();
        if !r.is_valid() {
            return Err(format!("{id} at {r:?}"));
        }
        let layout = d
            .workspaces()
            .iter()
            .find(|w| w.id() == s.workspace())
            .map(|w| w.layout());
        // What is minimized is in no stack and has no tile.
        if s.is_minimized() {
            for i in 0..n {
                if d.stack_on(i).any(|s| s.id() == id) {
                    return Err(format!("{id} is minimized and shown"));
                }
                if d.tiles_on(i).iter().any(|&(t, _)| t == id) {
                    return Err(format!("{id} is minimized and has a tile"));
                }
            }
            if s.is_fullscreen() {
                return Err(format!("{id} is minimized and fullscreen"));
            }
            if s.state() == WindowState::Tiled && layout != Some(Layout::Dwindle) {
                return Err(format!("{id} waits for a tile on {layout:?}"));
            }
            continue;
        }
        match s.state() {
            WindowState::Filled { .. } => {
                if r != area {
                    return Err(format!("{id} filled at {r:?}"));
                }
            }
            WindowState::Fullscreen { .. } => {
                if r != d.output() {
                    return Err(format!("{id} fullscreen at {r:?}"));
                }
            }
            WindowState::Tiled => {
                if layout != Some(Layout::Dwindle) {
                    return Err(format!("{id} tiled on {layout:?}"));
                }
                let i = d
                    .workspaces()
                    .iter()
                    .position(|w| w.id() == s.workspace())
                    .unwrap_or(usize::MAX);
                if !d.tiles_on(i).iter().any(|&(t, tr)| t == id && tr == r) {
                    return Err(format!("{id} is not where its tile is"));
                }
                let inside = r.x >= area.x - 0.01
                    && r.y >= area.y - 0.01
                    && r.right() <= area.right() + 0.01
                    && r.bottom() <= area.bottom() + 0.01;
                if !inside {
                    return Err(format!("tile {id} at {r:?} outside {area:?}"));
                }
            }
            WindowState::Floating => {
                let keep = limits::KEEP_VISIBLE.min(r.width);
                let reachable = r.x <= area.right() - keep + 0.01
                    && r.right() >= area.x + keep - 0.01
                    && r.y >= area.y - 0.01
                    && r.y <= area.bottom() - limits::KEEP_TITLE + 0.01;
                if !reachable {
                    return Err(format!("{id} out of reach at {r:?} on {area:?}"));
                }
                if r.width > area.width + 0.01 || r.height > area.height + 0.01 {
                    return Err(format!("{id} larger than the area: {r:?}"));
                }
            }
        }
    }
    // One fullscreen window per workspace, in front of it; on the shown
    // workspace it has the focus.
    for i in 0..n {
        let stack: Vec<_> = d.stack_on(i).collect();
        let full: Vec<SurfaceId> = stack
            .iter()
            .filter(|s| s.is_fullscreen())
            .map(|s| s.id())
            .collect();
        if full.len() > 1 {
            return Err(format!(
                "workspace {i} has {} fullscreen windows",
                full.len()
            ));
        }
        if let Some(&f) = full.first() {
            if stack.last().map(|s| s.id()) != Some(f) {
                return Err(format!("fullscreen {f} is not in front"));
            }
            if i == d.shown_workspace() && d.focus() != Some(f) {
                return Err(format!("fullscreen {f} without the focus"));
            }
        }
    }
    if d.journal().count() > limits::JOURNAL {
        return Err("journal over its limit".into());
    }
    let mut changed = HashSet::new();
    for e in events {
        if let Event::Changed(id) = e
            && !changed.insert(*id)
        {
            return Err(format!("Changed({id}) twice in one batch"));
        }
    }
    Ok(())
}

fn run(ops: &[Op]) -> Result<(), TestCaseError> {
    let mut d = Desktop::new(AREA);
    let mut seen = Seen::default();
    // The largest area so far: while the area is that large, no tile is
    // below the smallest window.
    let mut peak = (AREA.width, AREA.height);
    for (step, op) in ops.iter().enumerate() {
        let before = snapshot(&d, &seen);
        let cramped_before = cramped(&d);
        let mut asking: Option<(ClientId, bool)> = None;
        match op {
            Op::Connect(user) => {
                let launch = if *user {
                    Launch::User
                } else {
                    Launch::Background
                };
                if let Ok(c) = d.connect(launch) {
                    seen.clients.push(c);
                }
            }
            Op::Disconnect(c) => {
                if let Some(c) = seen.client(*c) {
                    d.disconnect(c);
                }
            }
            Op::Open(c, w, h, t) => {
                if let Some(c) = seen.client(*c) {
                    let r = d.request(
                        c,
                        Request::OpenWindow {
                            title: format!("{t}w{step}"),
                            app_id: t.clone(),
                            size: Size::new(*w, *h),
                            style: livspeil_desk::WindowStyle::Framed,
                        },
                    );
                    if let Ok(livspeil_desk::Reply::Opened(id)) = r {
                        seen.surfaces.push(id);
                    }
                }
            }
            Op::Retitle(c, s, _)
            | Op::SetAppId(c, s, _)
            | Op::Attention(c, s)
            | Op::Fullscreen(c, s, _)
            | Op::Minimized(c, s, _)
            | Op::AskSize(c, s, _, _)
            | Op::Destroy(c, s) => {
                if let (Some(c), Some(s)) = (seen.client(*c), seen.surface(*s)) {
                    let (req, quiet) = match op {
                        Op::Retitle(_, _, t) => (
                            Request::SetTitle {
                                surface: s,
                                title: t.clone(),
                            },
                            true,
                        ),
                        Op::SetAppId(_, _, t) => (
                            Request::SetAppId {
                                surface: s,
                                app_id: t.clone(),
                            },
                            true,
                        ),
                        Op::Attention(..) => (Request::AskAttention(s), true),
                        // Only its own window goes fullscreen or back.
                        Op::Fullscreen(_, _, f) => (
                            Request::SetFullscreen {
                                surface: s,
                                fullscreen: *f,
                            },
                            true,
                        ),
                        // Its tile closes up, or it only asks for attention.
                        Op::Minimized(_, _, minimized) => (
                            Request::SetMinimized {
                                surface: s,
                                minimized: *minimized,
                            },
                            false,
                        ),
                        Op::AskSize(_, _, w, h) => (
                            Request::AskSize {
                                surface: s,
                                size: Size::new(*w, *h),
                            },
                            false,
                        ),
                        _ => (Request::Destroy(s), false),
                    };
                    let owned = d.surface(s).is_some_and(|x| x.owner() == c);
                    let result = d.request(c, req);
                    prop_assert!(owned || result.is_err(), "a foreign request was accepted");
                    asking = Some((c, quiet));
                }
            }
            Op::Cmd(c) => {
                if let Some(cmd) = to_command(&seen, c) {
                    let named_gone = match cmd {
                        Command::Focus(s) | Command::Close(s) | Command::ForceClose(s) => {
                            d.surface(s).is_none()
                        }
                        _ => false,
                    };
                    let r = d.command(Actor::User, cmd);
                    prop_assert!(!named_gone || r.is_err(), "a stale handle was accepted");
                }
            }
            Op::Area(w, h) => {
                d.set_area(Rect::new(0.0, 0.0, *w, *h)).unwrap();
                // The output is a strip taller than the area.
                d.set_output(Rect::new(0.0, -20.0, *w, *h + 20.0)).unwrap();
                peak = (peak.0.max(*w), peak.1.max(*h));
            }
        }
        // A client's request never touches another client's windows (and
        // when it does not open, close or resize, not even their places).
        if let Some((c, quiet)) = asking {
            let after = snapshot(&d, &seen);
            for b in before.iter().filter(|b| b.1 != c) {
                let Some(a) = after.iter().find(|a| a.0 == b.0) else {
                    return Err(TestCaseError::fail(format!("{} vanished", b.0)));
                };
                prop_assert_eq!((&a.2, &a.3), (&b.2, &b.3), "another client's text changed");
                if quiet {
                    prop_assert!(
                        near(a.4.x, b.4.x) && near(a.4.width, b.4.width) && a.5 == b.5,
                        "another client's window moved"
                    );
                }
            }
        }
        let events = d.take_events();
        check(&d, &seen, &events)
            .map_err(|e| TestCaseError::fail(format!("step {step} {op:?}: {e}")))?;
        // Tiles below the smallest window come only from a smaller area:
        // no other step makes one, and at the largest area there are none.
        let cramped_after = cramped(&d);
        if !matches!(op, Op::Area(..)) {
            let new: Vec<_> = cramped_after.difference(&cramped_before).collect();
            prop_assert!(new.is_empty(), "step {step} {op:?}: cramped {new:?}");
        }
        let area = d.area();
        if area.width >= peak.0 && area.height >= peak.1 {
            prop_assert!(
                cramped_after.is_empty(),
                "step {step} {op:?}: cramped {cramped_after:?} at the largest area"
            );
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn z01_guarantees_hold_after_any_sequence(ops in prop::collection::vec(op(), 1..80)) {
        run(&ops)?;
    }
}
