// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How windows and workspaces move (desk spec, section 6).
//!
//! A window whose place or size changes springs there through its layer's
//! frame: at each step it is laid out at the size it has then, so its title
//! bar and buttons keep their size and only the window's own subtree is
//! laid out. A window that opens zooms in and fades in; one that closes
//! zooms out and fades out, scaled evenly; one sent to another workspace
//! slides a little toward it and fades. No view renders and no client is
//! asked to draw while they move.
//!
//! Every change starts from where the window is seen, at its opacity and
//! with its speed, so a change during a motion never jumps. Changes made by
//! a key, a button or a menu settle without overshoot; only a window let go
//! after a pointer drag keeps the profile's damping, carried by the
//! pointer's speed. Under Reduce Motion windows are placed at once, and
//! opening, closing and sending fade.
//!
//! Workspaces are groups on the stage, one layer each: a switch slides the
//! two groups side by side (a crossfade under Reduce Motion) on the
//! `workspaces` motion scope.

use std::collections::HashMap;
use std::f32::consts::TAU;

use livspeil_desk::{Rect, SurfaceId};
use livspeil_ui_core::{App, EntityId, Layer};
use livspeil_ui_layout::{Transform2D, Vec2};
use livspeil_ui_theme::{MotionClass, MotionSpec, PropertyKind, SpringSpec, Style, spring_step};

/// The motion scope `motion.toml` overrides windows with.
pub(crate) const SCOPE: &str = "windows";
/// The motion scope of the workspace slide.
pub(crate) const WORKSPACES: &str = "workspaces";

/// How small a window is when it starts to open or ends closing.
const SHRUNK: f32 = 0.92;
/// The close spring's response, as a part of the open spring's.
const CLOSING: f32 = 0.85;
/// How far a window sent to another workspace slides toward it.
const SENT: f32 = 48.0;
/// Close enough to rest: a quarter pixel, moving slowly.
const REST_POSITION: f32 = 0.25;
const REST_SPEED: f32 = 2.0;
/// How far the shown workspace bumps toward a direction a key could not
/// take the focused window.
const BUMP: f32 = 8.0;
/// The bump's spring response, as a part of the workspace spring's: quick.
const BUMPING: f32 = 0.5;
/// The opacity of a tile while the pointer holds it.
const HELD_TILE: f32 = 0.9;
/// Close enough to rest for an opacity.
const REST_OPACITY: f32 = 0.004;
const REST_OPACITY_SPEED: f32 = 0.05;
/// Damping for the legacy adapter below. Command paths remove overshoot;
/// pointer release keeps it until the retained-scene driver owns the curve.
const LEGACY_CURVE_DAMPING: f32 = 0.82;

/// What started a change, which decides its spring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    /// A key, a button, a menu or a program: no overshoot.
    Command,
    /// The pointer let the window go: the profile's spring.
    Pointer,
}

/// How a window leaves its workspace.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Exit {
    /// It closed: it shrinks and fades.
    Close,
    /// It went to another workspace, on this side (-1 or 1): it slides a
    /// little that way and fades.
    Send(f32),
}

/// A spring's angular frequency and damping ratio.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spring {
    omega: f32,
    zeta: f32,
}

impl Spring {
    fn new(spec: SpringSpec, scale: f32) -> Self {
        Spring {
            omega: TAU / (spec.response * scale).max(1e-3),
            zeta: spec.damping.max(0.01),
        }
    }

    /// Advance one component by `dt`; returns whether it rests within
    /// `rest` (position) and `speed`.
    fn advance(self, x: &mut f32, v: &mut f32, dt: f32, rest: f32, speed: f32) -> bool {
        let (nx, nv) = spring_step(*x, *v, dt, self.omega, self.zeta);
        *x = nx;
        *v = nv;
        nx.abs() < rest && nv.abs() < speed
    }
}

/// The springs of a scope now: movement (place and size) and appearance
/// (opacity), each `None` when it changes at once.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Springs {
    movement: Option<SpringSpec>,
    appearance: Option<SpringSpec>,
}

impl Springs {
    /// The `large` springs of `scope`, from the app's motion settings.
    pub(crate) fn of(app: &App, scope: &str) -> Self {
        let get = |kind| legacy_spring(app.motion().resolve(Some(scope), MotionClass::Large, kind));
        Springs {
            movement: get(PropertyKind::Movement),
            appearance: get(PropertyKind::Appearance),
        }
    }

    /// Whether anything moves or fades.
    pub(crate) fn any(self) -> bool {
        self.movement.is_some() || self.appearance.is_some()
    }

    fn movement(self, origin: Origin, scale: f32) -> Option<Spring> {
        self.movement.map(|s| {
            let s = match origin {
                Origin::Command => s.without_overshoot(),
                Origin::Pointer => s,
            };
            Spring::new(s, scale)
        })
    }

    /// Opacity never overshoots: past 1 or 0 it would only stall.
    fn appearance(self, scale: f32) -> Option<Spring> {
        self.appearance
            .map(|s| Spring::new(s.without_overshoot(), scale))
    }
}

/// Adapt the new bounded curve profiles to the pre-retained-scene Live
/// driver. The driver still stores one spring per legacy view and cannot
/// sample a curve with the compositor's shared clock; mapping a finite curve
/// duration to a bounded legacy spring keeps the existing desktop animated
/// while Stage 1 is introduced. This bridge is deleted with
/// `livspeil-live::motion` in the compositor migration (S6).
fn legacy_spring(spec: MotionSpec) -> Option<SpringSpec> {
    match spec {
        MotionSpec::Run(Style::Spring(s)) if s.response > 0.0 => Some(s),
        MotionSpec::Run(Style::Curve { duration, .. })
            if duration.is_finite() && duration > 0.0 =>
        {
            Some(SpringSpec::new(duration, LEGACY_CURVE_DAMPING))
        }
        _ => None,
    }
}

/// A window's place and size on their way: the offset from where it is
/// laid out and how fast that offset changes (x, y, width, height).
#[derive(Clone, Copy, Debug)]
struct Pos {
    offset: [f32; 4],
    velocity: [f32; 4],
    spring: Spring,
    /// Shown by scaling the window evenly (opening and leaving), rather
    /// than by laying it out at each step.
    zoom: bool,
}

/// A window's opacity on its way: the offset from its resting opacity.
#[derive(Clone, Copy, Debug)]
struct Fade {
    offset: f32,
    velocity: f32,
    spring: Spring,
}

/// Where the pointer holds a window: taken where it was seen (`from`),
/// now laid out at `rect` and moved by `offset`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Held {
    from: Rect,
    rect: Rect,
    offset: Vec2,
    /// Shown a little transparent (a tile dragged onto others).
    dim: bool,
}

/// One window, or a still copy of one on its way out.
#[derive(Debug)]
struct Entry {
    layer: Layer,
    /// Where its element is laid out.
    laid: Rect,
    /// Its opacity at rest: 1 for a window, 0 for a copy leaving.
    base: f32,
    pos: Option<Pos>,
    fade: Option<Fade>,
    held: Option<Held>,
}

impl Entry {
    fn new(layer: Layer, laid: Rect, base: f32) -> Self {
        Entry {
            layer,
            laid,
            base,
            pos: None,
            fade: None,
            held: None,
        }
    }

    /// Where it is seen now.
    fn seen(&self) -> Rect {
        if let Some(h) = self.held {
            return Rect::new(
                h.rect.x + h.offset.x,
                h.rect.y + h.offset.y,
                h.rect.width,
                h.rect.height,
            );
        }
        match self.pos {
            Some(p) => {
                let [dx, dy, dw, dh] = p.offset;
                let t = self.laid;
                Rect::new(t.x + dx, t.y + dy, t.width + dw, t.height + dh)
            }
            None => self.laid,
        }
    }

    fn opacity(&self) -> f32 {
        let held = if self.held.is_some_and(|h| h.dim) {
            HELD_TILE
        } else {
            1.0
        };
        (self.base + self.fade.map_or(0.0, |f| f.offset)).clamp(0.0, 1.0) * held
    }

    /// The opacity and its speed.
    fn fading(&self) -> (f32, f32) {
        (self.opacity(), self.fade.map_or(0.0, |f| f.velocity))
    }

    fn velocity(&self) -> [f32; 4] {
        self.pos.map_or([0.0; 4], |p| p.velocity)
    }

    fn is_moving(&self) -> bool {
        self.pos.is_some() || self.fade.is_some()
    }

    /// Set the layer to show it as it is now.
    fn show(&self, app: &mut App) {
        let (frame, transform) = match (self.held, self.pos) {
            (Some(h), _) => (
                (h.rect != self.laid).then_some(h.rect),
                Transform2D::translate(h.offset),
            ),
            (None, Some(p)) if p.zoom => {
                let [dx, dy, dw, dh] = p.offset;
                let t = self.laid;
                let ratio = |size: f32, d: f32| if size > 0.0 { (size + d) / size } else { 1.0 };
                let scale = Transform2D::scale(ratio(t.width, dw), ratio(t.height, dh));
                (None, scale.then(Transform2D::translate(Vec2::new(dx, dy))))
            }
            (None, Some(_)) => (Some(self.seen()), Transform2D::IDENTITY),
            (None, None) => (None, Transform2D::IDENTITY),
        };
        self.layer.set_frame(app, frame.map(as_view));
        self.layer.set_transform(app, transform);
        self.layer.set_opacity(app, self.opacity());
    }

    /// Advance by `dt`; returns whether it still moves.
    fn step(&mut self, dt: f32) -> bool {
        if let Some(p) = &mut self.pos {
            let mut resting = true;
            for k in 0..4 {
                resting &= p.spring.advance(
                    &mut p.offset[k],
                    &mut p.velocity[k],
                    dt,
                    REST_POSITION,
                    REST_SPEED,
                );
            }
            if resting {
                self.pos = None;
            }
        }
        if let Some(f) = &mut self.fade
            && f.spring.advance(
                &mut f.offset,
                &mut f.velocity,
                dt,
                REST_OPACITY,
                REST_OPACITY_SPEED,
            )
        {
            self.fade = None;
        }
        self.is_moving()
    }
}

fn as_view(r: Rect) -> livspeil_ui_layout::Rect {
    livspeil_ui_layout::Rect::new(r.x, r.y, r.width, r.height)
}

/// `rect` scaled by [`SHRUNK`] about its centre.
fn shrunk(rect: Rect) -> Rect {
    let (w, h) = (rect.width * SHRUNK, rect.height * SHRUNK);
    Rect::new(
        rect.x + (rect.width - w) / 2.0,
        rect.y + (rect.height - h) / 2.0,
        w,
        h,
    )
}

/// What a motion is about: a window, or the still copy `n` of one leaving.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Window(SurfaceId),
    Copy(u64),
}

/// A window about to leave: where its still copy is laid out and how it
/// moves from where the window was seen.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Leaving {
    /// Where the copy is laid out.
    pub(crate) rect: Rect,
    pos: Option<Pos>,
    fade: Option<Fade>,
}

/// The windows on their way, and where every window is laid out.
#[derive(Debug, Default)]
pub(crate) struct Motion {
    entries: HashMap<Key, Entry>,
    /// Copies that finished leaving since the view last looked.
    left: Vec<u64>,
}

impl Motion {
    /// Window `id` appeared, laid out at `rect` on `layer`. With `open` it
    /// grows and fades in (or only fades, under Reduce Motion); otherwise
    /// it is placed at rest.
    pub(crate) fn open(
        &mut self,
        app: &mut App,
        id: SurfaceId,
        layer: Layer,
        rect: Rect,
        open: bool,
    ) {
        let mut e = Entry::new(layer, rect, 1.0);
        if open {
            let springs = Springs::of(app, SCOPE);
            if let Some(spring) = springs.movement(Origin::Command, 1.0) {
                let from = shrunk(rect);
                e.pos = Some(Pos {
                    offset: offset(from, rect),
                    velocity: [0.0; 4],
                    spring,
                    zoom: true,
                });
            }
            if let Some(spring) = springs.appearance(1.0) {
                e.fade = Some(Fade {
                    offset: -1.0,
                    velocity: 0.0,
                    spring,
                });
            }
        }
        e.show(app);
        self.entries.insert(Key::Window(id), e);
    }

    /// Window `id` is laid out at `rect` now. With `animate` it moves there
    /// from where it is seen, keeping its speed and its opacity; otherwise
    /// it is placed there at rest (a window on a workspace not shown).
    pub(crate) fn lay(
        &mut self,
        app: &mut App,
        id: SurfaceId,
        rect: Rect,
        animate: bool,
        origin: Origin,
    ) {
        let Some(e) = self.entries.get_mut(&Key::Window(id)) else {
            return;
        };
        if !animate {
            e.laid = rect;
            e.pos = None;
            e.fade = None;
            e.held = None;
            e.show(app);
            return;
        }
        if e.laid == rect {
            return;
        }
        let seen = e.seen();
        let velocity = e.velocity();
        e.laid = rect;
        if e.held.is_none() {
            e.pos = Springs::of(app, SCOPE)
                .movement(origin, 1.0)
                .map(|spring| Pos {
                    offset: offset(seen, rect),
                    velocity,
                    spring,
                    zoom: false,
                })
                .filter(|p| !resting(p));
        }
        e.show(app);
    }

    /// Window `id` is shown `dx` px to the right of where its motion has it
    /// now, and moves on from there: it rides along with a workspace that
    /// slides in while staying where it was seen. Nothing when windows do
    /// not move, or while the pointer holds it.
    pub(crate) fn carry(&mut self, app: &mut App, id: SurfaceId, dx: f32) {
        let Some(spring) = Springs::of(app, SCOPE).movement(Origin::Command, 1.0) else {
            return;
        };
        let Some(e) = self.entries.get_mut(&Key::Window(id)) else {
            return;
        };
        if e.held.is_some() {
            return;
        }
        match &mut e.pos {
            Some(p) => p.offset[0] += dx,
            None => {
                e.pos = Some(Pos {
                    offset: [dx, 0.0, 0.0, 0.0],
                    velocity: [0.0; 4],
                    spring,
                    zoom: false,
                });
            }
        }
        e.show(app);
    }

    /// Show window `id` where it is laid out at once, at full opacity.
    pub(crate) fn rest(&mut self, app: &mut App, id: SurfaceId) {
        if let Some(e) = self.entries.get_mut(&Key::Window(id)) {
            e.pos = None;
            e.fade = None;
            e.held = None;
            e.show(app);
        }
    }

    /// The pointer takes window `id`: it stops where it is seen and stays
    /// there (still fading, if it was) until it is moved or let go.
    /// Returns where that is.
    /// A tile (`dim`) is shown a little transparent while held, so the
    /// tile it would trade places with shows through.
    pub(crate) fn grab(&mut self, app: &mut App, id: SurfaceId, dim: bool) -> Option<Rect> {
        let e = self.entries.get_mut(&Key::Window(id))?;
        let seen = e.seen();
        e.pos = None;
        e.held = Some(Held {
            from: seen,
            rect: seen,
            offset: Vec2::ZERO,
            dim,
        });
        e.show(app);
        Some(seen)
    }

    /// Where the pointer took window `id`, while it holds it.
    pub(crate) fn taken_at(&self, id: SurfaceId) -> Option<Rect> {
        self.entries
            .get(&Key::Window(id))
            .and_then(|e| e.held)
            .map(|h| h.from)
    }

    /// The pointer moves window `id` by `offset` from where it took it.
    pub(crate) fn drag(&mut self, app: &mut App, id: SurfaceId, offset: Vec2) {
        if let Some(e) = self.entries.get_mut(&Key::Window(id))
            && let Some(h) = &mut e.held
        {
            h.offset = offset;
            e.show(app);
        }
    }

    /// A resize shows window `id` at `rect` (it, or a tile that follows),
    /// until it is let go.
    pub(crate) fn place(&mut self, app: &mut App, id: SurfaceId, rect: Rect) {
        if let Some(e) = self.entries.get_mut(&Key::Window(id)) {
            let from = e.held.map_or_else(|| e.seen(), |h| h.from);
            e.pos = None;
            e.held = Some(Held {
                from,
                rect,
                offset: Vec2::ZERO,
                dim: false,
            });
            e.show(app);
        }
    }

    /// The pointer lets window `id` go at `velocity` (pixels per second):
    /// it moves to where it is laid out from where it was seen, on the
    /// spring `origin` gives.
    pub(crate) fn release(&mut self, app: &mut App, id: SurfaceId, velocity: Vec2, origin: Origin) {
        let springs = Springs::of(app, SCOPE);
        if let Some(e) = self.entries.get_mut(&Key::Window(id)) {
            release(app, e, springs, velocity, origin);
        }
    }

    /// The pointer lets window `id` go at `velocity` (pixels per second)
    /// after the desktop placed it at `rect`. It moves from where it was
    /// seen straight to `rect` on the spring `origin` gives; a window let
    /// go where it lands does not move at all. Call it after the command,
    /// never before: springing towards where it was laid out before the
    /// command makes it dip back first.
    pub(crate) fn settle(
        &mut self,
        app: &mut App,
        id: SurfaceId,
        rect: Rect,
        velocity: Vec2,
        origin: Origin,
    ) {
        let springs = Springs::of(app, SCOPE);
        if let Some(e) = self.entries.get_mut(&Key::Window(id)) {
            settle(app, e, springs, rect, velocity, origin);
        }
    }

    /// [`Motion::settle`] for every held window, each at the rect `placed`
    /// gives it, without speed (a resize ends).
    pub(crate) fn settle_all(&mut self, app: &mut App, placed: impl Fn(SurfaceId) -> Option<Rect>) {
        let springs = Springs::of(app, SCOPE);
        for (key, e) in &mut self.entries {
            if let Key::Window(id) = *key
                && e.held.is_some()
            {
                let rect = placed(id).unwrap_or(e.laid);
                settle(app, e, springs, rect, Vec2::ZERO, Origin::Command);
            }
        }
    }

    /// Let every held window go, without speed or overshoot (a resize
    /// ends or is cancelled).
    pub(crate) fn release_all(&mut self, app: &mut App) {
        let springs = Springs::of(app, SCOPE);
        for e in self.entries.values_mut() {
            release(app, e, springs, Vec2::ZERO, Origin::Command);
        }
    }

    /// Window `id` leaves its shown workspace as `exit` says: its window is
    /// forgotten, and the returned plan starts a still copy from where it
    /// was seen, at its opacity and speed. `None` when nothing moves or
    /// fades, and then no copy is drawn.
    pub(crate) fn leave(&mut self, app: &App, id: SurfaceId, exit: Exit) -> Option<Leaving> {
        let e = self.entries.remove(&Key::Window(id))?;
        let springs = Springs::of(app, SCOPE);
        if !springs.any() {
            return None;
        }
        let seen = e.seen();
        let (opacity, fading) = e.fading();
        let movement = springs.movement(Origin::Command, CLOSING);
        let rect = match (exit, movement) {
            (_, None) => seen,
            (Exit::Close, Some(_)) => shrunk(seen),
            (Exit::Send(side), Some(_)) => {
                Rect::new(seen.x + side * SENT, seen.y, seen.width, seen.height)
            }
        };
        let pos = movement.map(|spring| Pos {
            offset: offset(seen, rect),
            velocity: e.velocity(),
            spring,
            zoom: true,
        });
        let fade = springs.appearance(CLOSING).map(|spring| Fade {
            offset: opacity,
            velocity: fading,
            spring,
        });
        Some(Leaving { rect, pos, fade })
    }

    /// Start the copy `n`, drawn on `layer`, as `leaving` planned.
    pub(crate) fn start_copy(&mut self, app: &mut App, n: u64, layer: Layer, leaving: Leaving) {
        let mut e = Entry::new(layer, leaving.rect, 0.0);
        e.pos = leaving.pos;
        e.fade = leaving.fade;
        e.show(app);
        self.entries.insert(Key::Copy(n), e);
    }

    /// Forget window `id` (it closed on a workspace not shown).
    pub(crate) fn forget(&mut self, id: SurfaceId) {
        self.entries.remove(&Key::Window(id));
    }

    /// Whether a copy finished leaving since [`Motion::take_left`].
    pub(crate) fn has_left(&self) -> bool {
        !self.left.is_empty()
    }

    /// Stop the copy `n` (its view goes).
    pub(crate) fn drop_copy(&mut self, n: u64) {
        self.entries.remove(&Key::Copy(n));
    }

    /// Copies that finished leaving since the last call.
    pub(crate) fn take_left(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.left)
    }

    /// Whether anything moves.
    pub(crate) fn is_moving(&self) -> bool {
        self.entries.values().any(Entry::is_moving)
    }

    /// Advance every moving window by `dt` seconds. Returns whether any is
    /// still moving.
    pub(crate) fn step(&mut self, app: &mut App, dt: f32) -> bool {
        let mut moving = false;
        let mut gone = Vec::new();
        for (&key, e) in &mut self.entries {
            if !e.is_moving() {
                continue;
            }
            let still = e.step(dt);
            match key {
                Key::Copy(n) if !still => gone.push(n),
                _ => e.show(app),
            }
            moving |= still;
        }
        for n in gone {
            if let Some(e) = self.entries.remove(&Key::Copy(n)) {
                e.layer.set_opacity(app, 0.0);
            }
            self.left.push(n);
        }
        moving
    }
}

/// Let `e` go, if it is held: it moves from where it is seen to where it is
/// laid out.
fn release(app: &mut App, e: &mut Entry, springs: Springs, velocity: Vec2, origin: Origin) {
    if e.held.is_none() {
        return;
    }
    let seen = e.seen();
    e.held = None;
    e.pos = springs
        .movement(origin, 1.0)
        .map(|spring| Pos {
            offset: offset(seen, e.laid),
            velocity: [velocity.x, velocity.y, 0.0, 0.0],
            spring,
            zoom: false,
        })
        .filter(|p| !resting(p));
    e.show(app);
}

/// Let `e` go to `rect`, where the desktop has placed it.
fn settle(
    app: &mut App,
    e: &mut Entry,
    springs: Springs,
    rect: Rect,
    velocity: Vec2,
    origin: Origin,
) {
    let seen = e.seen();
    e.held = None;
    e.laid = rect;
    e.pos = springs
        .movement(origin, 1.0)
        .map(|spring| Pos {
            offset: offset(seen, rect),
            velocity: [velocity.x, velocity.y, 0.0, 0.0],
            spring,
            zoom: false,
        })
        .filter(|p| !resting(p));
    e.show(app);
}

/// The offset from `to` to `from`.
fn offset(from: Rect, to: Rect) -> [f32; 4] {
    [
        from.x - to.x,
        from.y - to.y,
        from.width - to.width,
        from.height - to.height,
    ]
}

/// Whether a motion has nowhere to go.
fn resting(p: &Pos) -> bool {
    p.offset.iter().all(|o| o.abs() < 1e-3) && p.velocity.iter().all(|v| v.abs() < REST_SPEED)
}

/// A workspace switch: the group of the workspace shown before and the
/// group of the one shown now.
#[derive(Debug)]
pub(crate) struct Switch {
    /// The group leaving.
    pub(crate) from: Layer,
    /// The group arriving.
    pub(crate) to: Layer,
    /// Where the leaving group sits beside the arriving one: one width
    /// before or after.
    side: f32,
    /// The stage offset (sliding) or the arriving group's opacity minus 1
    /// (crossfading), springing to 0.
    x: f32,
    v: f32,
    spring: Spring,
    crossfade: bool,
}

impl Switch {
    /// A switch from the group `from` to `to`, the leaving one at `side`.
    /// It slides, crossfades under Reduce Motion, or is done at once
    /// (`None`), as the `workspaces` scope says.
    pub(crate) fn new(app: &App, from: Layer, to: Layer, side: f32) -> Option<Self> {
        let springs = Springs::of(app, WORKSPACES);
        let (spring, crossfade, x) = match (springs.movement, springs.appearance) {
            (Some(s), _) => (Spring::new(s.without_overshoot(), 1.0), false, -side),
            (None, Some(s)) => (Spring::new(s.without_overshoot(), 1.0), true, -1.0),
            (None, None) => return None,
        };
        Some(Switch {
            from,
            to,
            side,
            x,
            v: 0.0,
            spring,
            crossfade,
        })
    }

    /// Set both groups as they are now.
    pub(crate) fn show(&self, app: &mut App) {
        if self.crossfade {
            self.from.set_transform(app, Transform2D::IDENTITY);
            self.to.set_transform(app, Transform2D::IDENTITY);
            self.from.set_opacity(app, (-self.x).clamp(0.0, 1.0));
            self.to.set_opacity(app, (1.0 + self.x).clamp(0.0, 1.0));
        } else {
            let at = |x: f32| Transform2D::translate(Vec2::new(x, 0.0));
            self.from.set_transform(app, at(self.x + self.side));
            self.to.set_transform(app, at(self.x));
            self.from.set_opacity(app, 1.0);
            self.to.set_opacity(app, 1.0);
        }
    }

    /// Both groups at rest: the leaving one hidden, the arriving one shown.
    pub(crate) fn finish(&self, app: &mut App) {
        self.from.set_transform(app, Transform2D::IDENTITY);
        self.from.set_opacity(app, 0.0);
        self.to.set_transform(app, Transform2D::IDENTITY);
        self.to.set_opacity(app, 1.0);
    }

    /// Advance by `dt`; returns whether it still moves.
    pub(crate) fn step(&mut self, dt: f32) -> bool {
        let (rest, speed) = if self.crossfade {
            (REST_OPACITY, REST_OPACITY_SPEED)
        } else {
            (REST_POSITION, REST_SPEED)
        };
        !self
            .spring
            .advance(&mut self.x, &mut self.v, dt, rest, speed)
    }
}

/// The shown workspace's group bumping about [`BUMP`] px toward where a
/// key could not go, and springing back without overshoot.
#[derive(Debug)]
pub(crate) struct Bump {
    /// The group that bumps.
    pub(crate) layer: Layer,
    x: [f32; 2],
    v: [f32; 2],
    spring: Spring,
}

impl Bump {
    /// Push the group on `layer` `toward` (a unit vector), from where a
    /// bump still running (`running`) has it. `None` when the workspaces
    /// scope moves nothing (Reduce Motion, or motion off).
    pub(crate) fn new(
        app: &App,
        layer: Layer,
        toward: Vec2,
        running: Option<Bump>,
    ) -> Option<Self> {
        let spring = Springs::of(app, WORKSPACES).movement(Origin::Command, BUMPING)?;
        // From rest, a critically damped spring pushed at speed v goes
        // v / (omega e) before it turns.
        let push = BUMP * spring.omega * std::f32::consts::E;
        let (x, v) = match running.filter(|b| b.layer == layer) {
            Some(b) => (b.x, b.v),
            None => ([0.0; 2], [0.0; 2]),
        };
        Some(Bump {
            layer,
            x,
            v: [v[0] + toward.x * push, v[1] + toward.y * push],
            spring,
        })
    }

    /// Set the group where the bump has it now.
    pub(crate) fn show(&self, app: &mut App) {
        self.layer
            .set_transform(app, Transform2D::translate(Vec2::new(self.x[0], self.x[1])));
    }

    /// The group back in place.
    pub(crate) fn finish(&self, app: &mut App) {
        self.layer.set_transform(app, Transform2D::IDENTITY);
    }

    /// Advance by `dt`; returns whether it still moves.
    fn step(&mut self, dt: f32) -> bool {
        let mut rest = true;
        for k in 0..2 {
            rest &= self.spring.advance(
                &mut self.x[k],
                &mut self.v[k],
                dt,
                REST_POSITION,
                REST_SPEED,
            );
        }
        !rest
    }
}

/// Everything that moves on the stage.
#[derive(Debug, Default)]
pub(crate) struct Stage {
    pub(crate) motion: Motion,
    pub(crate) switch: Option<Switch>,
    pub(crate) bump: Option<Bump>,
}

impl Stage {
    /// Advance everything by `dt`; returns whether anything still moves.
    pub(crate) fn step(&mut self, app: &mut App, dt: f32) -> bool {
        let moving = self.motion.step(app, dt);
        let switching = match self.switch.as_mut().map(|s| s.step(dt)) {
            Some(true) => {
                if let Some(s) = &self.switch {
                    s.show(app);
                }
                true
            }
            Some(false) => {
                if let Some(s) = self.switch.take() {
                    s.finish(app);
                }
                false
            }
            None => false,
        };
        let bumping = match self.bump.as_mut().map(|b| b.step(dt)) {
            Some(true) => {
                if let Some(b) = &self.bump {
                    b.show(app);
                }
                true
            }
            Some(false) => {
                if let Some(b) = self.bump.take() {
                    b.finish(app);
                }
                false
            }
            None => false,
        };
        moving || switching || bumping
    }
}

/// Fade `layer` (of the view `owner`) to `opacity` on the appearance
/// spring of `class`, without overshoot, from the opacity it has; at once
/// when motion is off. `key` names the task, so a later fade of the same
/// layer replaces this one.
pub(crate) fn fade(
    app: &mut App,
    owner: EntityId,
    key: &'static str,
    layer: Layer,
    opacity: f32,
    class: MotionClass,
) {
    let spring = match legacy_spring(app.motion().resolve(None, class, PropertyKind::Appearance)) {
        Some(s) => Spring::new(s.without_overshoot(), 1.0),
        None => {
            app.stop_animation(owner, key);
            layer.set_opacity(app, opacity);
            return;
        }
    };
    let mut x = layer.opacity(app).unwrap_or(opacity) - opacity;
    let mut v = 0.0;
    if x.abs() < REST_OPACITY {
        app.stop_animation(owner, key);
        layer.set_opacity(app, opacity);
        return;
    }
    app.animate(owner, key, move |app, dt| {
        let rest = spring.advance(&mut x, &mut v, dt, REST_OPACITY, REST_OPACITY_SPEED);
        layer.set_opacity(app, if rest { opacity } else { opacity + x });
        !rest
    });
}
