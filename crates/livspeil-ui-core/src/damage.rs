// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Damage: what changed on screen between two frames, from their scenes,
//! so a host can draw only that (the seat's screen, spec slice T3).
//!
//! [`DamageTracker`] compares each scene with the one before, item by
//! item. An item is a drawing command (a quad, text, an icon, a picture,
//! a wire) with the transform, opacity and clip it is drawn under, and is
//! known again by its element and its place among that element's items.
//! Damage is where items appeared, went, changed, or changed their order
//! (a window raised over another: a longest increasing subsequence keeps
//! most items in place and the rest are damaged). A picture that changed
//! (a client drew) damages where it is shown. Bounds are conservative:
//! shadows and text are grown, and anything a backdrop blur reads joins
//! the damage when the damage touches the backdrop, so the blur never
//! samples stale pixels.
//!
//! [`DamageHistory`] adds frames up for a host that draws into one of
//! several buffers: a buffer drawn `age` frames ago needs the damage of
//! those frames.
//!
//! [`covering_surface`] finds a frame that is one picture and nothing
//! else, which a host may show as it is (direct scanout).

use std::collections::{HashMap, VecDeque};

use livspeil_ui_layout::{Rect, Size, Transform2D};

use crate::element::ElementId;
use crate::paint::{PaintCmd, Scene, SurfaceId};

/// The most rectangles a [`Damage`] has: past it the closest are merged.
pub const MAX_DAMAGE_RECTS: usize = 4;

/// What to draw, in logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Damage {
    /// Everything (the first frame, a new size, a buffer not drawn in a
    /// while).
    Full,
    /// These rectangles (none: nothing changed), at most
    /// [`MAX_DAMAGE_RECTS`], inside the viewport.
    Rects(Vec<Rect>),
}

impl Damage {
    /// Nothing changed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        matches!(self, Damage::Rects(r) if r.is_empty())
    }

    /// `self` and `other` together, within `viewport`.
    #[must_use]
    pub fn union(&self, other: &Damage, viewport: Size) -> Damage {
        match (self, other) {
            (Damage::Rects(a), Damage::Rects(b)) => {
                Damage::Rects(simplify(a.iter().chain(b).copied().collect(), viewport))
            }
            _ => Damage::Full,
        }
    }
}

/// An item of a scene, as damage sees it.
#[derive(Clone, Debug)]
struct Item {
    key: (ElementId, u8, u32),
    cmd: PaintCmd,
    transform: Transform2D,
    opacity: f32,
    clip: Option<Rect>,
    /// The largest corner radii of the clips it is under (`[tl, tr, br,
    /// bl]`, as given): a rounded clip cuts its corners.
    clip_radii: [f32; 4],
    /// Where it draws on screen; `None`: nowhere (clipped away, clear).
    bounds: Option<Rect>,
    /// What a backdrop blur reads and changes: when damage touches it,
    /// all of it is damaged.
    zone: Option<Rect>,
}

impl Item {
    fn same(&self, other: &Item) -> bool {
        self.cmd == other.cmd
            && self.transform == other.transform
            && self.opacity == other.opacity
            && self.clip == other.clip
            && self.clip_radii == other.clip_radii
    }

    fn surface(&self) -> Option<SurfaceId> {
        match &self.cmd {
            PaintCmd::Surface(s) => Some(s.surface),
            _ => None,
        }
    }
}

/// Compares each frame's scene with the last (see the module docs).
#[derive(Debug, Default)]
pub struct DamageTracker {
    items: Vec<Item>,
    viewport: Option<Size>,
}

impl DamageTracker {
    /// A tracker with no frame yet: the first is [`Damage::Full`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget the last frame: the next is [`Damage::Full`].
    pub fn reset(&mut self) {
        self.items.clear();
        self.viewport = None;
    }

    /// What `scene` changed against the last scene given, in a viewport
    /// of `viewport`; `changed` says which pictures are new since then.
    pub fn damage(
        &mut self,
        scene: &Scene,
        viewport: Size,
        changed: impl Fn(SurfaceId) -> bool,
    ) -> Damage {
        let items = items(scene);
        let first = self.viewport != Some(viewport);
        let old = std::mem::replace(&mut self.items, items);
        self.viewport = Some(viewport);
        if first {
            return Damage::Full;
        }
        let new = &self.items;
        let mut rects: Vec<Rect> = Vec::new();
        let mut add = |r: Option<Rect>| {
            if let Some(r) = r {
                rects.push(r);
            }
        };
        let by_key: HashMap<_, usize> = old.iter().enumerate().map(|(i, it)| (it.key, i)).collect();
        let mut matched = vec![false; old.len()];
        // Same items, in new order, with their old index.
        let mut kept: Vec<(usize, usize)> = Vec::new();
        for (n, item) in new.iter().enumerate() {
            match by_key.get(&item.key) {
                Some(&o) => {
                    matched[o] = true;
                    let before = &old[o];
                    if !item.same(before) {
                        add(before.bounds);
                        add(item.bounds);
                    } else {
                        if item.surface().is_some_and(&changed) {
                            add(item.bounds);
                        }
                        kept.push((n, o));
                    }
                }
                None => add(item.bounds),
            }
        }
        for (o, item) in old.iter().enumerate() {
            if !matched[o] {
                add(item.bounds);
            }
        }
        // Items whose order changed: those outside the longest run that
        // kept its order.
        let stay = longest_increasing(&kept.iter().map(|&(_, o)| o).collect::<Vec<_>>());
        for (k, &(n, o)) in kept.iter().enumerate() {
            if !stay[k] {
                add(old[o].bounds);
                add(new[n].bounds);
            }
        }
        // Backdrops: damage touching what one reads takes all of it.
        let zones: Vec<Rect> = new
            .iter()
            .chain(old.iter())
            .filter_map(|i| i.zone)
            .collect();
        let mut taken = vec![false; zones.len()];
        loop {
            let mut grew = false;
            for (z, zone) in zones.iter().enumerate() {
                if !taken[z] && rects.iter().any(|r| r.intersects(zone)) {
                    taken[z] = true;
                    rects.push(*zone);
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        Damage::Rects(simplify(rects, viewport))
    }
}

/// Damage of the last frames, for a host drawing into several buffers.
#[derive(Debug)]
pub struct DamageHistory {
    frames: VecDeque<Damage>,
    keep: usize,
}

impl DamageHistory {
    /// Keep the damage of the last `keep` frames.
    #[must_use]
    pub fn new(keep: usize) -> Self {
        DamageHistory {
            frames: VecDeque::with_capacity(keep),
            keep: keep.max(1),
        }
    }

    /// A frame's damage.
    pub fn push(&mut self, damage: Damage) {
        if self.frames.len() == self.keep {
            self.frames.pop_front();
        }
        self.frames.push_back(damage);
    }

    /// Forget everything: every buffer is drawn whole next.
    pub fn clear(&mut self) {
        self.frames.clear();
    }

    /// What a buffer last drawn `age` frames ago (1: the last frame)
    /// needs, the frame now included, within `viewport`. `None` (never
    /// drawn) or older than kept: [`Damage::Full`].
    #[must_use]
    pub fn since(&self, age: Option<usize>, viewport: Size) -> Damage {
        let Some(age) = age else {
            return Damage::Full;
        };
        if age == 0 || age > self.frames.len() {
            return Damage::Full;
        }
        self.frames
            .iter()
            .rev()
            .take(age)
            .fold(Damage::Rects(Vec::new()), |acc, d| acc.union(d, viewport))
    }
}

/// The scene's items, with their state and bounds.
/// The picture that is all `scene` shows within `viewport`, if one is:
/// drawn last of everything visible there, exactly over the viewport
/// (within a hundredth of a pixel), with no rounded corners, no
/// transform other than a move, fully opaque, and not clipped. Whatever
/// is drawn before it is hidden as long as the picture itself is opaque,
/// which the host knows. A host may then show the picture's buffer as it
/// is instead of drawing the frame (direct scanout).
#[must_use]
pub fn covering_surface(scene: &Scene, viewport: Size) -> Option<SurfaceId> {
    let view = Rect::new(0.0, 0.0, viewport.width, viewport.height);
    let items = items(scene);
    let last = items
        .iter()
        .rev()
        .find(|i| i.bounds.and_then(|b| b.intersection(&view)).is_some())?;
    let PaintCmd::Surface(s) = &last.cmd else {
        return None;
    };
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    let at = last.transform.apply_rect(&s.rect);
    let exact = near(at.x, 0.0)
        && near(at.y, 0.0)
        && near(at.width, viewport.width)
        && near(at.height, viewport.height)
        // A move only: the rectangle's size is kept.
        && near(s.rect.width, at.width)
        && near(s.rect.height, at.height);
    let round = [
        s.radii.top_left,
        s.radii.top_right,
        s.radii.bottom_right,
        s.radii.bottom_left,
    ]
    .iter()
    .any(|r| *r > 0.0);
    // Any clip that cuts it, or rounds its corners.
    let clipped = last.clip.is_some_and(|c| {
        !(c.x <= 0.0 && c.y <= 0.0 && c.right() >= viewport.width && c.bottom() >= viewport.height)
    }) || last.clip_radii.iter().any(|r| *r > 0.0);
    (exact && !round && !clipped && last.opacity >= 1.0).then_some(s.surface)
}

fn items(scene: &Scene) -> Vec<Item> {
    #[derive(Clone, Copy)]
    struct State {
        transform: Transform2D,
        opacity: f32,
        clip: Option<Rect>,
        clip_radii: [f32; 4],
    }
    let mut st = State {
        transform: Transform2D::IDENTITY,
        opacity: 1.0,
        clip: None,
        clip_radii: [0.0; 4],
    };
    let (mut transforms, mut opacities, mut clips) = (Vec::new(), Vec::new(), Vec::new());
    let mut counts: HashMap<(ElementId, u8), u32> = HashMap::new();
    let mut out = Vec::with_capacity(scene.commands.len());
    for cmd in &scene.commands {
        let (element, kind, local, zone) = match cmd {
            PaintCmd::PushTransform(t) => {
                transforms.push(st.transform);
                st.transform = t.then(st.transform);
                continue;
            }
            PaintCmd::PopTransform => {
                st.transform = transforms.pop().unwrap_or(Transform2D::IDENTITY);
                continue;
            }
            PaintCmd::PushOpacity(o) => {
                opacities.push(st.opacity);
                st.opacity *= o;
                continue;
            }
            PaintCmd::PopOpacity => {
                st.opacity = opacities.pop().unwrap_or(1.0);
                continue;
            }
            PaintCmd::PushClip { rect, radii } => {
                clips.push((st.clip, st.clip_radii));
                let corners = [
                    radii.top_left,
                    radii.top_right,
                    radii.bottom_right,
                    radii.bottom_left,
                ];
                for (r, c) in st.clip_radii.iter_mut().zip(corners) {
                    *r = r.max(c);
                }
                let r = st.transform.apply_rect(rect);
                st.clip = Some(match st.clip {
                    Some(c) => c.intersection(&r).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0)),
                    None => r,
                });
                continue;
            }
            PaintCmd::PopClip => {
                (st.clip, st.clip_radii) = clips.pop().unwrap_or((None, [0.0; 4]));
                continue;
            }
            PaintCmd::Quad(q) => {
                let mut r = q.rect;
                if let Some(shadow) = q.shadow.map(|s| s.layers) {
                    for layer in std::iter::once(shadow.key).chain(shadow.contact) {
                        let s = Rect::new(
                            q.rect.x + layer.x,
                            q.rect.y + layer.y,
                            q.rect.width,
                            q.rect.height,
                        )
                        .inflate(layer.spread.max(0.0) + layer.blur * 2.0);
                        r = r.union(&s);
                    }
                }
                let zone = q
                    .material
                    .filter(|(_, m)| m.blur > 0.0)
                    .map(|(_, m)| q.rect.inflate(m.blur * 4.0 + 4.0));
                (q.element, 0u8, r, zone)
            }
            PaintCmd::Text(t) => (
                t.element,
                1,
                t.rect.inflate((t.font.size * 0.5).max(2.0)),
                None,
            ),
            PaintCmd::Icon(i) => (i.element, 2, i.rect, None),
            PaintCmd::Surface(s) => (s.element, 3, s.rect, None),
            PaintCmd::Image(i) => (i.element, 5, i.rect, None),
            PaintCmd::Wire(w) => {
                let (x0, x1) = [w.from.x, w.c1.x, w.c2.x, w.to.x]
                    .iter()
                    .fold((f32::MAX, f32::MIN), |(a, b), &x| (a.min(x), b.max(x)));
                let (y0, y1) = [w.from.y, w.c1.y, w.c2.y, w.to.y]
                    .iter()
                    .fold((f32::MAX, f32::MIN), |(a, b), &y| (a.min(y), b.max(y)));
                let r = Rect::new(x0, y0, x1 - x0, y1 - y0).inflate(w.width * 0.5);
                (w.element, 4, r, None)
            }
        };
        let n = counts.entry((element, kind)).or_insert(0);
        let key = (element, kind, *n);
        *n += 1;
        // One pixel more for antialiasing.
        let screen = |r: Rect| st.transform.apply_rect(&r.inflate(1.0));
        let clipped = |r: Rect| match st.clip {
            Some(c) => c.intersection(&r),
            None => Some(r),
        };
        let visible = st.opacity > 0.0;
        let bounds = visible
            .then(|| clipped(screen(local)))
            .flatten()
            .filter(|r| r.width > 0.0 && r.height > 0.0);
        let zone = zone.filter(|_| visible).map(screen);
        out.push(Item {
            key,
            cmd: cmd.clone(),
            transform: st.transform,
            opacity: st.opacity,
            clip: st.clip,
            clip_radii: st.clip_radii,
            bounds,
            zone,
        });
    }
    out
}

/// Which entries of `seq` are in a longest strictly increasing
/// subsequence.
fn longest_increasing(seq: &[usize]) -> Vec<bool> {
    // Patience sorting with back links.
    let mut tails: Vec<usize> = Vec::new(); // index into seq of each tail
    let mut prev = vec![usize::MAX; seq.len()];
    for (i, &v) in seq.iter().enumerate() {
        let pos = tails.partition_point(|&t| seq[t] < v);
        if pos > 0 {
            prev[i] = tails[pos - 1];
        }
        if pos == tails.len() {
            tails.push(i);
        } else {
            tails[pos] = i;
        }
    }
    let mut keep = vec![false; seq.len()];
    let mut at = tails.last().copied();
    while let Some(i) = at {
        keep[i] = true;
        at = (prev[i] != usize::MAX).then_some(prev[i]);
    }
    keep
}

/// Merge rectangles with their neighbours until at most `limit` are left:
/// sorted in reading order by bands ([`BAND`] high, by their centres),
/// each pass joins consecutive pairs, so a pass halves them and joins
/// what is close on the screen. O(n log n); the result covers the input.
fn coarsen(mut rects: Vec<Rect>, limit: usize) -> Vec<Rect> {
    if rects.len() <= limit {
        return rects;
    }
    let key = |r: &Rect| {
        let (cx, cy) = (r.x + r.width / 2.0, r.y + r.height / 2.0);
        ((cy / BAND).floor(), cx)
    };
    rects.sort_by(|a, b| {
        let (a, b) = (key(a), key(b));
        a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
    });
    while rects.len() > limit.max(1) {
        rects = rects
            .chunks(2)
            .filter_map(|pair| pair.iter().copied().reduce(|a, b| a.union(&b)))
            .collect();
    }
    rects
}

/// The height of [`coarsen`]'s reading-order bands, in logical pixels.
const BAND: f32 = 64.0;

/// The most rectangles [`simplify`] merges pair by pair. Its search is
/// cubic in their number, so more are first merged with their neighbours
/// (see [`coarsen`]): a frame where hundreds of items change at once costs
/// about as much as it has items (A32).
const PAIRWISE: usize = 32;

/// Rects within `viewport`, empty ones dropped, overlapping ones joined,
/// then the pair whose union adds least merged until at most
/// [`MAX_DAMAGE_RECTS`] are left. Past [`PAIRWISE`] rectangles,
/// neighbours are merged first.
fn simplify(rects: Vec<Rect>, viewport: Size) -> Vec<Rect> {
    let screen = Rect::new(0.0, 0.0, viewport.width, viewport.height);
    let out: Vec<Rect> = rects
        .into_iter()
        .filter_map(|r| r.intersection(&screen))
        .filter(|r| r.width > 0.0 && r.height > 0.0)
        .collect();
    let mut out = coarsen(out, PAIRWISE);
    let area = |r: &Rect| r.width * r.height;
    loop {
        let mut best: Option<(usize, usize, f32)> = None;
        for i in 0..out.len() {
            for j in i + 1..out.len() {
                let (a, b) = (&out[i], &out[j]);
                let u = a.union(b);
                let cost = if a.intersects(b) {
                    -1.0
                } else {
                    area(&u) - area(a) - area(b)
                };
                if best.is_none_or(|(_, _, c)| cost < c) {
                    best = Some((i, j, cost));
                }
            }
        }
        match best {
            Some((i, j, cost)) if cost < 0.0 || out.len() > MAX_DAMAGE_RECTS => {
                let u = out[i].union(&out[j]);
                out.swap_remove(j);
                out[i] = u;
            }
            _ => break,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::{CornerShape, Fill, Quad, SurfaceRun};
    use livspeil_ui_layout::Corners;
    use livspeil_ui_theme::Color;

    const VIEW: Size = Size::new(1000.0, 800.0);

    fn quad(id: u64, rect: Rect, c: f32) -> PaintCmd {
        PaintCmd::Quad(Quad {
            element: ElementId(id),
            rect,
            radii: Corners::default(),
            corners: CornerShape::Continuous,
            fill: Some(Fill::Solid(Color::srgb(c, c, c, 1.0))),
            border: None,
            shadow: None,
            material: None,
        })
    }

    fn scene(cmds: Vec<PaintCmd>) -> Scene {
        Scene { commands: cmds }
    }

    fn rects(d: Damage) -> Vec<Rect> {
        match d {
            Damage::Rects(r) => r,
            Damage::Full => panic!("full"),
        }
    }

    #[test]
    fn the_first_frame_and_a_new_size_are_full_then_only_changes() {
        let mut t = DamageTracker::new();
        let a = scene(vec![
            quad(1, Rect::new(0.0, 0.0, 100.0, 100.0), 0.1),
            quad(2, Rect::new(500.0, 500.0, 50.0, 50.0), 0.2),
        ]);
        assert_eq!(t.damage(&a, VIEW, |_| false), Damage::Full);
        assert!(t.damage(&a, VIEW, |_| false).is_empty(), "nothing changed");
        // Quad 2 changes colour: its bounds (and a pixel), not quad 1.
        let b = scene(vec![
            quad(1, Rect::new(0.0, 0.0, 100.0, 100.0), 0.1),
            quad(2, Rect::new(500.0, 500.0, 50.0, 50.0), 0.9),
        ]);
        assert_eq!(
            rects(t.damage(&b, VIEW, |_| false)),
            vec![Rect::new(499.0, 499.0, 52.0, 52.0)]
        );
        assert_eq!(
            t.damage(&b, Size::new(900.0, 800.0), |_| false),
            Damage::Full
        );
    }

    #[test]
    fn a_move_damages_both_places_and_a_raise_the_raised_one() {
        let mut t = DamageTracker::new();
        let a = scene(vec![
            quad(1, Rect::new(0.0, 0.0, 100.0, 100.0), 0.1),
            quad(2, Rect::new(50.0, 50.0, 100.0, 100.0), 0.2),
            quad(3, Rect::new(700.0, 0.0, 10.0, 10.0), 0.3),
        ]);
        t.damage(&a, VIEW, |_| false);
        // Quad 1 raised over 2: quad 1's place, nothing else.
        let raised = scene(vec![
            quad(2, Rect::new(50.0, 50.0, 100.0, 100.0), 0.2),
            quad(3, Rect::new(700.0, 0.0, 10.0, 10.0), 0.3),
            quad(1, Rect::new(0.0, 0.0, 100.0, 100.0), 0.1),
        ]);
        assert_eq!(
            rects(t.damage(&raised, VIEW, |_| false)),
            vec![Rect::new(0.0, 0.0, 101.0, 101.0)]
        );
        // Quad 3 moves far: two rectangles, not their union.
        let moved = scene(vec![
            quad(2, Rect::new(50.0, 50.0, 100.0, 100.0), 0.2),
            quad(3, Rect::new(10.0, 700.0, 10.0, 10.0), 0.3),
            quad(1, Rect::new(0.0, 0.0, 100.0, 100.0), 0.1),
        ]);
        let r = rects(t.damage(&moved, VIEW, |_| false));
        assert_eq!(r.len(), 2);
        assert!(r.contains(&Rect::new(699.0, 0.0, 12.0, 11.0)));
        assert!(r.contains(&Rect::new(9.0, 699.0, 12.0, 12.0)));
    }

    #[test]
    fn a_picture_over_the_whole_viewport_and_nothing_on_it_covers() {
        let pic = |rect: Rect, radius: f32| {
            PaintCmd::Surface(SurfaceRun {
                element: ElementId(7),
                rect,
                radii: Corners::all(radius),
                surface: SurfaceId(9),
                placeholder: Color::srgb(0.0, 0.0, 0.0, 1.0),
            })
        };
        let full = Rect::new(0.0, 0.0, VIEW.width, VIEW.height);
        let under = quad(1, Rect::new(0.0, 0.0, 300.0, 300.0), 0.1);
        let covers = |cmds: Vec<PaintCmd>| covering_surface(&scene(cmds), VIEW);
        // Over a quad: it covers; a quad over it, or off the viewport
        // after it, changes that only when it shows.
        assert_eq!(
            covers(vec![under.clone(), pic(full, 0.0)]),
            Some(SurfaceId(9))
        );
        assert_eq!(covers(vec![pic(full, 0.0), under.clone()]), None);
        let off = quad(2, Rect::new(2000.0, 0.0, 10.0, 10.0), 0.2);
        assert_eq!(covers(vec![pic(full, 0.0), off]), Some(SurfaceId(9)));
        // Not the whole viewport, rounded, faded, scaled, clipped: no.
        assert_eq!(
            covers(vec![pic(Rect::new(0.0, 0.0, 999.0, 800.0), 0.0)]),
            None
        );
        assert_eq!(covers(vec![pic(full, 8.0)]), None);
        let wrapped = |push: PaintCmd, pop: PaintCmd| covers(vec![push, pic(full, 0.0), pop]);
        assert_eq!(
            wrapped(PaintCmd::PushOpacity(0.5), PaintCmd::PopOpacity),
            None
        );
        assert_eq!(
            wrapped(
                PaintCmd::PushTransform(Transform2D::scale(1.01, 1.01)),
                PaintCmd::PopTransform
            ),
            None
        );
        assert_eq!(
            wrapped(
                PaintCmd::PushClip {
                    rect: Rect::new(0.0, 0.0, 500.0, 800.0),
                    radii: Corners::default(),
                },
                PaintCmd::PopClip
            ),
            None
        );
        // A clip over all of it that rounds its corners: no; square: yes.
        let over_all = |radius: f32| PaintCmd::PushClip {
            rect: full,
            radii: Corners::all(radius),
        };
        assert_eq!(wrapped(over_all(12.0), PaintCmd::PopClip), None);
        assert_eq!(
            wrapped(over_all(0.0), PaintCmd::PopClip),
            Some(SurfaceId(9))
        );
        // Moved into place: it covers.
        assert_eq!(
            covers(vec![
                PaintCmd::PushTransform(Transform2D::translate(livspeil_ui_layout::Vec2::new(
                    -10.0, 0.0
                ))),
                pic(Rect::new(10.0, 0.0, VIEW.width, VIEW.height), 0.0),
                PaintCmd::PopTransform,
            ]),
            Some(SurfaceId(9))
        );
    }

    #[test]
    fn transforms_clips_opacity_and_pictures() {
        let mut t = DamageTracker::new();
        let pic = |x: f32| {
            vec![
                PaintCmd::PushTransform(Transform2D::translate(livspeil_ui_layout::Vec2::new(
                    x, 0.0,
                ))),
                PaintCmd::PushClip {
                    rect: Rect::new(0.0, 0.0, 50.0, 50.0),
                    radii: Corners::default(),
                },
                PaintCmd::Surface(SurfaceRun {
                    element: ElementId(7),
                    rect: Rect::new(0.0, 0.0, 200.0, 200.0),
                    radii: Corners::default(),
                    surface: SurfaceId(9),
                    placeholder: Color::srgb(0.0, 0.0, 0.0, 1.0),
                }),
                PaintCmd::PopClip,
                PaintCmd::PopTransform,
            ]
        };
        t.damage(&scene(pic(100.0)), VIEW, |_| false);
        // The client drew: where the picture shows, clipped.
        assert_eq!(
            rects(t.damage(&scene(pic(100.0)), VIEW, |s| s == SurfaceId(9))),
            vec![Rect::new(100.0, 0.0, 50.0, 50.0)]
        );
        // Moved by its transform: old and new places, which touch.
        assert_eq!(
            rects(t.damage(&scene(pic(130.0)), VIEW, |_| false)),
            vec![Rect::new(100.0, 0.0, 80.0, 50.0)]
        );
        // Faded out: where it was; invisible changes after that: nothing.
        let mut faded = vec![PaintCmd::PushOpacity(0.0)];
        faded.extend(pic(130.0));
        faded.push(PaintCmd::PopOpacity);
        assert_eq!(
            rects(t.damage(&scene(faded.clone()), VIEW, |_| false)),
            vec![Rect::new(130.0, 0.0, 50.0, 50.0)]
        );
        assert!(
            t.damage(&scene(faded), VIEW, |s| s == SurfaceId(9))
                .is_empty()
        );
    }

    /// A scene where hundreds of items change at once (a chart whose
    /// bars all move) costs about as much as it has items, not their
    /// cube (A32: 600 bars took 35 to 165 ms a frame), and the damage
    /// still covers every change.
    #[test]
    fn many_changes_at_once_cost_about_their_count() {
        let bars = |shift: f32| {
            scene(
                (0..600u64)
                    .map(|i| {
                        let h = 10.0 + ((i as f32 + shift) * 7.0) % 80.0;
                        quad(i + 1, Rect::new(i as f32 * 1.5, 700.0 - h, 1.0, h), 0.5)
                    })
                    .collect(),
            )
        };
        let mut t = DamageTracker::new();
        let _ = t.damage(&bars(0.0), VIEW, |_| false);
        let before = bars(0.0);
        let after = bars(1.0);
        let started = std::time::Instant::now();
        let d = t.damage(&after, VIEW, |_| false);
        let took = started.elapsed();
        assert!(
            took < std::time::Duration::from_millis(200),
            "took {took:?}"
        );
        let r = rects(d);
        assert!(!r.is_empty() && r.len() <= MAX_DAMAGE_RECTS, "{r:?}");
        for cmd in before.commands.iter().chain(&after.commands) {
            let PaintCmd::Quad(q) = cmd else { continue };
            let inside = r.iter().any(|d| {
                d.x <= q.rect.x
                    && d.y <= q.rect.y
                    && d.x + d.width >= q.rect.x + q.rect.width
                    && d.y + d.height >= q.rect.y + q.rect.height
            });
            assert!(inside, "{:?} not covered by {r:?}", q.rect);
        }
    }

    #[test]
    fn rects_are_kept_few_and_history_adds_frames_up() {
        let many: Vec<Rect> = (0..10)
            .map(|i| Rect::new(i as f32 * 90.0, 0.0, 10.0, 10.0))
            .collect();
        let r = simplify(many, VIEW);
        assert_eq!(r.len(), MAX_DAMAGE_RECTS);
        let mut h = DamageHistory::new(3);
        assert_eq!(h.since(Some(1), VIEW), Damage::Full, "nothing kept yet");
        h.push(Damage::Rects(vec![Rect::new(0.0, 0.0, 10.0, 10.0)]));
        h.push(Damage::Rects(vec![Rect::new(500.0, 0.0, 10.0, 10.0)]));
        assert_eq!(
            rects(h.since(Some(1), VIEW)),
            vec![Rect::new(500.0, 0.0, 10.0, 10.0)]
        );
        assert_eq!(rects(h.since(Some(2), VIEW)).len(), 2);
        assert_eq!(h.since(Some(3), VIEW), Damage::Full, "older than kept");
        assert_eq!(h.since(None, VIEW), Damage::Full, "never drawn");
        h.push(Damage::Full);
        assert_eq!(h.since(Some(1), VIEW), Damage::Full);
        assert_eq!(
            longest_increasing(&[0, 3, 1, 2]),
            vec![true, false, true, true]
        );
    }
}
