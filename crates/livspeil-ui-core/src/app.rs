// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The [`App`]: entities, observation, the retained tree, input routing,
//! focus, animations and the frame pipeline.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fmt;
use std::ops::{Deref, DerefMut};
use std::rc::Rc;
use std::time::Duration;

use livspeil_ui_layout::{Point, Rect, Size, Transform2D, Vec2};
use livspeil_ui_theme::{ConfigError, ConfigEvent, MotionConfig, Theme};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::element::{ClickHandler, Element, ElementId, ElementKind, Phase, PointerFilter, div};
use crate::entity::{AnyView, EntityId, Model, Render, View};
use crate::grab::{GrabEvent, PointerGrab};
use crate::input::{
    ClickEvent, DragEvent, DragPhase, ImeEvent, Key, KeyEvent, KeyLabels, Modifiers, MouseButton,
    NamedKey, PointerEvent, PointerKind, VelocityTracker,
};
use crate::keymap::{Keymap, actions};
use crate::layer::{Layers, Task};
use crate::paint::{PaintInput, PaintStats, Scene, paint};
use crate::timer::Timer;
use crate::tree::{Started, Targets, Tree, dump, hit_path, reconcile};

/// Pointer travel (px) before a press becomes a drag.
pub const DRAG_THRESHOLD: f32 = 3.0;

/// A subscription made with [`App::observe`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Subscription {
    entity: EntityId,
    id: u64,
}

type Callback = Rc<dyn Fn(&mut App)>;

/// Work run once a frame's elements are built ([`App::after_layout`]).
type AfterLayout = Box<dyn FnOnce(&mut App)>;

#[derive(Debug, Clone, Copy)]
struct DragState {
    target: ElementId,
    start: Point,
    last: Point,
    active: bool,
    /// The pointer went past the drag threshold.
    moved: bool,
}

struct Dragging {
    bounds: Rect,
    handler: crate::element::DragHandler,
}

impl fmt::Debug for Dragging {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Dragging({:?})", self.bounds)
    }
}

#[derive(Debug, Default)]
struct InputState {
    pointer: Option<Point>,
    hovered: Vec<ElementId>,
    pressed: Vec<ElementId>,
    capture: Option<Vec<ElementId>>,
    drag: Option<DragState>,
    /// Who hears of the active drag, kept with it: the drag ends for them
    /// even when their element is gone or no longer takes drags.
    dragging: Option<Dragging>,
    /// The button whose press holds `capture`.
    button: Option<MouseButton>,
    /// Another button was pressed during a drag, which gave it up: the
    /// buttons down since. Until all are up, presses and releases do nothing.
    given_up: Vec<MouseButton>,
    /// A drag was cancelled: the release that follows clicks nothing.
    cancelled: bool,
    tracker: VelocityTracker,
    modifiers: Modifiers,
}

/// Animation bookkeeping: the list of animating nodes (capacity reserved
/// up front and reused) and the two large-animation slots.
#[derive(Debug)]
struct AnimationDriver {
    active: Vec<ElementId>,
    large: [Option<(ElementId, u64)>; 2],
    seq: u64,
    evicted: usize,
}

impl Default for AnimationDriver {
    fn default() -> Self {
        AnimationDriver {
            active: Vec::with_capacity(64),
            large: [None; 2],
            seq: 0,
            evicted: 0,
        }
    }
}

/// Animation counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnimationStats {
    /// Nodes with a moving property.
    pub active: usize,
    /// Capacity of the active list (stable once warmed up: no allocation).
    pub capacity: usize,
    /// Large animations running (at most two).
    pub large: usize,
    /// Large animations finished early to respect the budget.
    pub large_evicted: usize,
}

/// Counters for one frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// Views whose `render` ran.
    pub views_rendered: usize,
    /// Whether any layout algorithm ran (moving a box runs none).
    pub layout: bool,
    /// Nodes in the tree.
    pub nodes: usize,
    /// Elements built by renders and diffed into the tree this frame (not
    /// the untouched subtrees of views that did not render).
    pub reconciled: usize,
    /// Animating nodes after this frame.
    pub animating: usize,
    /// Paint counters.
    pub paint: PaintStats,
}

/// The output of [`App::draw_frame`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    /// The display list.
    pub scene: Scene,
    /// Whether another frame is needed (something is still moving).
    pub needs_next_frame: bool,
    /// Counters.
    pub stats: FrameStats,
}

/// Notified for what [`App::observe_pointer`] tells. Entities count from 1.
pub(crate) const POINTER: EntityId = EntityId(0);

/// Notified for what [`App::observe_focus`] tells. No entity counts so far.
const FOCUS: EntityId = EntityId(u64::MAX);

/// The application context.
pub struct App {
    next_id: u64,
    entities: HashMap<EntityId, Option<Box<dyn Any>>>,
    views: HashMap<EntityId, AnyView>,
    deps: HashMap<EntityId, Vec<EntityId>>,
    observers: HashMap<EntityId, BTreeSet<EntityId>>,
    subscriptions: HashMap<EntityId, Vec<(u64, Callback)>>,
    /// Entities released with their owner, by owner, and each one's owner.
    children: HashMap<EntityId, BTreeSet<EntityId>>,
    owner_of: HashMap<EntityId, EntityId>,
    /// Subscriptions cancelled when the view that made them is released.
    owned: HashMap<EntityId, Vec<Subscription>>,
    next_sub: u64,
    tracking: RefCell<Option<Vec<EntityId>>>,
    pending: Vec<EntityId>,
    depth: u32,
    flushing: bool,
    pub(crate) dirty_views: BTreeSet<EntityId>,
    pub(crate) view_slots: HashMap<EntityId, ElementId>,
    /// Views that read their own layout bounds, with the bounds they saw.
    layout_watch: HashMap<EntityId, Option<Rect>>,
    /// Views that read the viewport while rendering.
    viewport_watch: HashSet<EntityId>,
    render_counts: HashMap<EntityId, usize>,
    renders_this_frame: usize,
    /// Elements reconciled since the last frame.
    pub(crate) reconciled: usize,
    root_view: Option<AnyView>,
    root_mounted: bool,
    pub(crate) tree: Tree,
    pub(crate) layers: Layers,
    pub(crate) tasks: Vec<Task>,
    pub(crate) task_seq: u64,
    pub(crate) timers: Vec<Timer>,
    /// Work for when this frame's elements are built ([`App::after_layout`]).
    after_layout: Vec<AfterLayout>,
    /// How many timers were ever set.
    pub(crate) timers_set: u64,
    /// A layer property changed since the last frame.
    pub(crate) positions_changed: bool,
    /// Counter behind the two revisions below.
    revision: u64,
    /// Revision of the last reconcile (anything may have changed).
    content_revision: u64,
    /// Elements that moved (with their subtrees), and at which revision.
    moved: HashMap<ElementId, u64>,
    theme: Theme,
    motion: MotionConfig,
    keymap: Keymap,
    input: InputState,
    focus: Option<ElementId>,
    focus_visible: bool,
    /// The focused element's ancestors, nearest first, as of the last frame:
    /// where focus goes if the element is removed.
    focus_ancestors: (Option<ElementId>, Vec<ElementId>),
    /// The focused element was removed since the last frame.
    focus_removed: bool,
    /// The last key press moved focus, so the text it produces belongs to
    /// the element that had focus before.
    stale_text: bool,
    element_state: HashMap<ElementId, HashMap<TypeId, Box<dyn Any>>>,
    driver: AnimationDriver,
    viewport: Size,
    pub(crate) paint_dirty: bool,
    frame_requested: bool,
    /// An external surface changed and needs the retained scene presented.
    /// This is separate from `frame_requested`, which invalidates the UI.
    picture_frame_requested: bool,
    frame_dt: f32,
    frame_count: u64,
    pub(crate) text_measurer: crate::text_measure::MeasurerSlot,
    /// Device pixels per logical pixel (set by the host).
    scale_factor: f32,
    /// How shortcuts are written (set by the host).
    key_labels: KeyLabels,
    /// Actions that auto-repeated key presses do not fire.
    non_repeating: HashSet<Rc<str>>,
}

impl fmt::Debug for App {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("App")
            .field("entities", &self.entities.len())
            .field("nodes", &self.tree.nodes.len())
            .field("viewport", &self.viewport)
            .field("frames", &self.frame_count)
            .finish_non_exhaustive()
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    /// An app with the default theme, motion and keymap, and an 800×600 viewport.
    #[must_use]
    pub fn new() -> Self {
        App {
            next_id: 1,
            entities: HashMap::default(),
            views: HashMap::default(),
            deps: HashMap::default(),
            observers: HashMap::default(),
            subscriptions: HashMap::default(),
            owned: HashMap::default(),
            children: HashMap::default(),
            owner_of: HashMap::default(),
            next_sub: 1,
            tracking: RefCell::new(None),
            pending: Vec::new(),
            depth: 0,
            flushing: false,
            dirty_views: BTreeSet::new(),
            view_slots: HashMap::default(),
            layout_watch: HashMap::default(),
            viewport_watch: HashSet::default(),
            render_counts: HashMap::default(),
            renders_this_frame: 0,
            reconciled: 0,
            root_view: None,
            root_mounted: false,
            tree: Tree::default(),
            layers: Layers::default(),
            tasks: Vec::new(),
            task_seq: 0,
            timers: Vec::new(),
            after_layout: Vec::new(),
            timers_set: 0,
            positions_changed: false,
            revision: 0,
            content_revision: 0,
            moved: HashMap::default(),
            theme: Theme::default(),
            motion: MotionConfig::default(),
            keymap: Keymap::defaults(),
            input: InputState::default(),
            focus: None,
            focus_visible: false,
            focus_ancestors: (None, Vec::new()),
            focus_removed: false,
            stale_text: false,
            element_state: HashMap::default(),
            driver: AnimationDriver::default(),
            viewport: Size::new(800.0, 600.0),
            paint_dirty: false,
            frame_requested: false,
            picture_frame_requested: false,
            frame_dt: 0.0,
            frame_count: 0,
            text_measurer: crate::text_measure::MeasurerSlot::default(),
            scale_factor: 1.0,
            key_labels: KeyLabels::Words,
            non_repeating: HashSet::default(),
        }
    }

    // ---- entities ----------------------------------------------------

    fn alloc(&mut self, value: Box<dyn Any>) -> EntityId {
        let id = EntityId(self.next_id);
        self.next_id += 1;
        self.entities.insert(id, Some(value));
        id
    }

    /// Create a model.
    pub fn new_model<T: 'static>(&mut self, value: T) -> Model<T> {
        Model::from_id(self.alloc(Box::new(value)))
    }

    /// Create a view.
    pub fn new_view<V: Render>(&mut self, value: V) -> View<V> {
        let id = self.alloc(Box::new(value));
        let view = View::from_id(id);
        self.views.insert(id, view.into_any());
        self.dirty_views.insert(id);
        view
    }

    /// Release `child` when `owner` is released. For the views and models an
    /// entity creates for itself. An entity has one owner: a second call
    /// moves it. If `owner` is already gone, `child` is released now.
    pub fn own(&mut self, owner: EntityId, child: EntityId) {
        if owner == child {
            return;
        }
        if !self.exists(owner) {
            self.release(child);
            return;
        }
        self.disown(child);
        self.children.entry(owner).or_default().insert(child);
        self.owner_of.insert(child, owner);
    }

    fn disown(&mut self, child: EntityId) {
        if let Some(owner) = self.owner_of.remove(&child)
            && let Some(set) = self.children.get_mut(&owner)
        {
            set.remove(&child);
            if set.is_empty() {
                self.children.remove(&owner);
            }
        }
    }

    /// Drop an entity and everything it [owns](App::own). Handles to them
    /// become invalid.
    pub fn release(&mut self, id: EntityId) {
        self.disown(id);
        for child in self.children.remove(&id).unwrap_or_default() {
            self.owner_of.remove(&child);
            self.release(child);
        }
        self.entities.remove(&id);
        self.views.remove(&id);
        self.dirty_views.remove(&id);
        self.layout_watch.remove(&id);
        self.viewport_watch.remove(&id);
        for layer in self.layers.release(id) {
            // By index: noting a move borrows the whole app.
            for i in 0..self.tree.layered(layer).len() {
                let element = self.tree.layered(layer)[i];
                self.note_moved(element);
                self.positions_changed = true;
                self.paint_dirty = true;
            }
        }
        self.tasks.retain(|t| t.owner != id);
        self.timers.retain(|t| t.owner != id);
        self.subscriptions.remove(&id);
        for sub in self.owned.remove(&id).unwrap_or_default() {
            self.unsubscribe(sub);
        }
        if let Some(observed) = self.deps.remove(&id) {
            for m in observed {
                if let Some(set) = self.observers.get_mut(&m) {
                    set.remove(&id);
                }
            }
        }
        self.observers.remove(&id);
    }

    pub(crate) fn exists(&self, id: EntityId) -> bool {
        self.entities.contains_key(&id)
    }

    /// Run `f` without recording its reads: a view that reads a model this
    /// way in `render` is not rendered again when the model changes. For
    /// views that keep their own copy and apply changes themselves (see
    /// [`ViewContext::watch`](crate::ViewContext::watch)).
    pub fn untracked<R>(&self, f: impl FnOnce(&App) -> R) -> R {
        let reads = self.tracking.replace(None);
        let out = f(self);
        self.tracking.replace(reads);
        out
    }

    /// [`App::untracked`] for work that also changes things: a view that lets
    /// others do something while it renders does not depend on what they read.
    pub fn untracked_mut<R>(&mut self, f: impl FnOnce(&mut App) -> R) -> R {
        let reads = self.tracking.replace(None);
        let out = f(self);
        self.tracking.replace(reads);
        out
    }

    /// [`App::observe`] on behalf of `owner`: cancelled when it is released.
    pub(crate) fn observe_for(
        &mut self,
        owner: EntityId,
        entity: EntityId,
        f: impl Fn(&mut App) + 'static,
    ) {
        let sub = self.observe(entity, move |app| {
            // The owner may have been released by an earlier callback.
            if app.exists(owner) {
                f(app);
            }
        });
        self.owned.entry(owner).or_default().push(sub);
    }

    pub(crate) fn read_entity<T: 'static>(&self, id: EntityId) -> Option<&T> {
        if let Some(reads) = self.tracking.borrow_mut().as_mut() {
            reads.push(id);
        }
        self.entities.get(&id)?.as_ref()?.downcast_ref::<T>()
    }

    /// Take an entity out, run `f`, put it back. `None` if missing or leased.
    pub(crate) fn lease_entity<T: 'static, R>(
        &mut self,
        id: EntityId,
        f: impl FnOnce(&mut T, &mut App) -> R,
    ) -> Option<R> {
        let mut boxed = self.entities.get_mut(&id)?.take()?;
        let result = boxed.downcast_mut::<T>().map(|v| f(v, self));
        if let Some(slot) = self.entities.get_mut(&id) {
            *slot = Some(boxed);
        }
        result
    }

    pub(crate) fn update_entity<T: 'static, R>(
        &mut self,
        id: EntityId,
        f: impl FnOnce(&mut T, &mut App) -> R,
    ) -> R {
        self.depth += 1;
        let result = self.lease_entity(id, f);
        self.depth -= 1;
        if self.depth == 0 {
            self.flush_effects();
        }
        match result {
            Some(r) => r,
            None => panic!("entity {} is being updated or was released", id.0),
        }
    }

    /// Mark `id` changed: views that read it (and the view itself) re-render
    /// on the next frame, and observers run once the outermost update ends.
    pub fn notify(&mut self, id: EntityId) {
        self.pending.push(id);
        if self.depth == 0 {
            self.flush_effects();
        }
    }

    pub(crate) fn flush_effects(&mut self) {
        if self.flushing {
            return;
        }
        self.flushing = true;
        while !self.pending.is_empty() {
            let batch = std::mem::take(&mut self.pending);
            for id in batch {
                if self.views.contains_key(&id) {
                    self.dirty_views.insert(id);
                }
                if let Some(obs) = self.observers.get(&id) {
                    self.dirty_views.extend(obs.iter().copied());
                }
                let callbacks: Vec<Callback> = self
                    .subscriptions
                    .get(&id)
                    .map(|s| s.iter().map(|(_, c)| c.clone()).collect())
                    .unwrap_or_default();
                for cb in callbacks {
                    self.depth += 1;
                    cb(self);
                    self.depth -= 1;
                }
            }
        }
        self.flushing = false;
    }

    /// Run `f` whenever `entity` is notified.
    pub fn observe(&mut self, entity: EntityId, f: impl Fn(&mut App) + 'static) -> Subscription {
        let id = self.next_sub;
        self.next_sub += 1;
        self.subscriptions
            .entry(entity)
            .or_default()
            .push((id, Rc::new(f)));
        Subscription { entity, id }
    }

    /// Cancel a subscription.
    pub fn unsubscribe(&mut self, sub: Subscription) {
        if let Some(list) = self.subscriptions.get_mut(&sub.entity) {
            list.retain(|(id, _)| *id != sub.id);
        }
    }

    /// How many times a view has rendered.
    #[must_use]
    pub fn render_count(&self, view: EntityId) -> usize {
        self.render_counts.get(&view).copied().unwrap_or(0)
    }

    pub(crate) fn render_any(&mut self, view: AnyView) -> Option<Element> {
        let previous = self.tracking.replace(Some(Vec::new()));
        let element = (view.render)(self, view.id);
        let reads = self.tracking.replace(previous).unwrap_or_default();
        if let Some(old) = self.deps.remove(&view.id) {
            for m in old {
                if let Some(set) = self.observers.get_mut(&m) {
                    set.remove(&view.id);
                }
            }
        }
        for m in &reads {
            if *m != view.id {
                self.observers.entry(*m).or_default().insert(view.id);
            }
        }
        self.deps.insert(view.id, reads);
        *self.render_counts.entry(view.id).or_default() += 1;
        self.renders_this_frame += 1;
        element
    }

    // ---- configuration -----------------------------------------------

    /// The root view, filling the viewport.
    pub fn set_root<V: Render>(&mut self, view: View<V>) {
        self.root_view = Some(view.into_any());
        self.root_mounted = false;
    }

    /// The viewport size in logical pixels.
    #[must_use]
    pub fn viewport(&self) -> Size {
        self.viewport
    }

    /// Resize the viewport. Views that read it while rendering (through
    /// [`ViewContext::viewport`](crate::ViewContext::viewport)) render
    /// again in the same frame.
    pub fn set_viewport(&mut self, size: Size) {
        if size != self.viewport {
            self.viewport = size;
            self.root_mounted = false;
            self.dirty_views.extend(self.viewport_watch.iter().copied());
        }
    }

    pub(crate) fn watch_viewport(&mut self, view: EntityId) -> Size {
        self.viewport_watch.insert(view);
        self.viewport
    }

    /// The theme.
    #[must_use]
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// The motion configuration.
    #[must_use]
    pub fn motion(&self) -> &MotionConfig {
        &self.motion
    }

    /// The keymap.
    #[must_use]
    pub fn keymap(&self) -> &Keymap {
        &self.keymap
    }

    /// Replace the theme; every view re-renders.
    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        self.invalidate_all();
    }

    /// Replace the motion configuration. Running animations keep going;
    /// every retarget from now on uses the new springs and speed.
    pub fn set_motion(&mut self, motion: MotionConfig) {
        self.motion = motion;
        self.paint_dirty = true;
    }

    /// Replace the keymap.
    pub fn set_keymap(&mut self, keymap: Keymap) {
        self.keymap = keymap;
    }

    /// Whether a held key's auto-repeats fire `action` again. Every action
    /// repeats unless [`App::set_action_repeats`] turned it off, so text
    /// editing and arrow navigation keep repeating.
    #[must_use]
    pub fn action_repeats(&self, action: &str) -> bool {
        !self.non_repeating.contains(action)
    }

    /// Set whether auto-repeated key presses fire `action` (on by
    /// default). A repeat bound to an action that does not repeat is
    /// consumed: it fires nothing and goes no further. Key handlers
    /// ([`Element::on_key`]) still see every repeat, with
    /// [`KeyEvent::repeat`](crate::KeyEvent::repeat) set. The setting
    /// belongs to the action, so it survives keymap reloads.
    pub fn set_action_repeats(&mut self, action: &str, repeats: bool) {
        if repeats {
            self.non_repeating.remove(action);
        } else {
            self.non_repeating.insert(action.into());
        }
    }

    /// Device pixels per logical pixel (1 until the host sets it).
    #[must_use]
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Set the device pixels per logical pixel. Layout and layer frames
    /// snap to device pixels, so on a 2x screen edges land on half logical
    /// pixels and slow motion steps one device pixel at a time. Hosts call
    /// it when the window opens and when its scale changes. A render may
    /// read the scale, as it reads the theme, so another scale renders every
    /// view again. Non-finite or non-positive values count as 1.
    pub fn set_scale_factor(&mut self, scale: f32) {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        if scale != self.scale_factor {
            self.scale_factor = scale;
            self.tree.layout.set_pixel_scale(scale);
            self.invalidate_all();
        }
    }

    /// Snap a logical coordinate to the device pixel grid.
    #[must_use]
    pub fn snap_to_pixels(&self, v: f32) -> f32 {
        (v * self.scale_factor + 0.5).floor() / self.scale_factor
    }

    /// How shortcuts are written for this platform ([`KeyLabels::Words`]
    /// until the host sets it).
    #[must_use]
    pub fn key_labels(&self) -> KeyLabels {
        self.key_labels
    }

    /// Set how shortcuts are written (hosts set [`KeyLabels::native`]).
    pub fn set_key_labels(&mut self, labels: KeyLabels) {
        if labels != self.key_labels {
            self.key_labels = labels;
            self.invalidate_all();
        }
    }

    /// Apply a hot-reload event. A `keymap` raw file replaces the default
    /// keymap extended by the file; removal restores the defaults.
    ///
    /// # Errors
    /// The event's error, or a keymap parse error (nothing is changed).
    pub fn apply_config_event(&mut self, event: ConfigEvent) -> Result<(), ConfigError> {
        match event {
            ConfigEvent::Motion(m) => self.set_motion(m),
            ConfigEvent::Theme(t) => self.set_theme(*t),
            ConfigEvent::Raw {
                tag: "keymap",
                contents,
            } => {
                let mut keymap = Keymap::defaults();
                if let Some(text) = contents {
                    keymap.extend(&Keymap::parse(&text)?);
                }
                self.keymap = keymap;
            }
            ConfigEvent::Raw { .. } => {}
            ConfigEvent::Error { error, .. } => return Err(error),
        }
        Ok(())
    }

    fn invalidate_all(&mut self) {
        let mounted: Vec<EntityId> = self.view_slots.keys().copied().collect();
        self.dirty_views.extend(mounted);
        let ids: Vec<ElementId> = self.tree.nodes.keys().copied().collect();
        self.tree.visual_dirty.extend(ids);
        self.paint_dirty = true;
    }

    // ---- frames --------------------------------------------------------

    /// Ask for a frame even if nothing is dirty (custom animations).
    pub fn request_frame(&mut self) {
        self.frame_requested = true;
    }

    /// Ask a host to present a changed external surface using its retained
    /// scene. The host falls back to a normal UI frame when there is no
    /// retained scene or the UI is invalidated at the same time.
    pub fn request_picture_frame(&mut self) {
        self.picture_frame_requested = true;
    }

    /// Whether the UI tree itself needs a new display list.
    ///
    /// This deliberately mirrors [`Self::needs_frame`] without the external
    /// surface wake, so layout, focus, input, animation and configuration
    /// invalidations cannot reuse a stale scene.
    #[must_use]
    pub fn needs_ui_frame(&self) -> bool {
        (self.root_view.is_some() && !self.root_mounted)
            || !self.dirty_views.is_empty()
            || !self.pending.is_empty()
            || !self.tree.visual_dirty.is_empty()
            || !self.driver.active.is_empty()
            || !self.tasks.is_empty()
            || self.paint_dirty
            || self.frame_requested
            || self
                .tree
                .root
                .and_then(|r| self.tree.nodes.get(&r))
                .is_some_and(|n| self.tree.layout.needs_compute(n.layout))
    }

    /// Whether an external surface asked for a presentation wake.
    #[must_use]
    pub fn picture_frame_requested(&self) -> bool {
        self.picture_frame_requested
    }

    /// Consume an external-surface wake after selecting a retained-scene
    /// output. A normal [`Self::draw_frame`] also consumes it.
    pub fn take_picture_frame_request(&mut self) -> bool {
        std::mem::take(&mut self.picture_frame_requested)
    }

    /// Seconds since the previous frame (as given to [`App::draw_frame`]).
    #[must_use]
    pub fn frame_delta(&self) -> f32 {
        self.frame_dt
    }

    /// Frames drawn so far.
    #[must_use]
    pub fn frame_count(&self) -> u64 {
        self.frame_count
    }

    /// Whether a frame should be drawn: something is dirty or moving.
    /// When this is false the host draws nothing (idle = zero frames).
    #[must_use]
    pub fn needs_frame(&self) -> bool {
        self.needs_ui_frame() || self.picture_frame_requested
    }

    /// Run `then` once the elements of the frame being drawn are built and
    /// laid out, before it is painted: for work that needs the elements (to
    /// focus one a view just made), which a view's render cannot see. What
    /// it changes in views is drawn in the next frame.
    pub fn after_layout(&mut self, then: impl FnOnce(&mut App) + 'static) {
        self.after_layout.push(Box::new(then));
        self.frame_requested = true;
    }

    fn run_after_layout(&mut self) {
        for then in std::mem::take(&mut self.after_layout) {
            self.depth += 1;
            then(self);
            self.depth -= 1;
        }
        self.flush_effects();
    }

    /// Run one frame: run the animation tasks ([`App::animate`]), re-render
    /// dirty views and diff them into the retained tree, lay out what
    /// changed, retarget animations, advance them by `dt` seconds and
    /// paint.
    pub fn draw_frame(&mut self, dt: f32) -> Frame {
        self.flush_effects();
        self.frame_dt = dt;
        self.frame_requested = false;
        self.picture_frame_requested = false;
        self.renders_this_frame = 0;
        self.frame_count += 1;
        self.run_tasks(dt);

        let mut tree = std::mem::take(&mut self.tree);
        let before = self.reconciled;
        if !self.root_mounted
            && let Some(root) = self.root_view
        {
            let window = div()
                .name("window")
                .size(self.viewport.width, self.viewport.height)
                .child(Element::from_any(root));
            reconcile(&mut tree, self, ElementId::ROOT, None, window, root.id);
            self.root_mounted = true;
        }
        self.render_dirty_views(&mut tree);
        if self.reconciled != before || self.renders_this_frame > 0 {
            self.revision += 1;
            self.content_revision = self.revision;
        }

        let (layout, changed) = self.update_layout(&mut tree);
        if !changed.is_empty() {
            self.notify_layout_watchers(&tree);
        }
        self.tree = tree;
        self.settle_focus();
        self.run_after_layout();
        let moved = !changed.is_empty();
        for id in changed {
            self.note_moved(id);
        }
        if std::mem::take(&mut self.positions_changed) || moved {
            self.refresh_hover();
        }

        self.resolve_visuals();
        self.tick_animations(dt);

        let (scene, paint_stats) = paint(&PaintInput {
            tree: &self.tree,
            layers: &self.layers,
            viewport: self.viewport_rect(),
            theme: &self.theme,
            focus: self.focus,
            focus_visible: self.focus_visible,
        });
        self.paint_dirty = false;
        self.end_lost_drag();
        Frame {
            scene,
            needs_next_frame: self.needs_frame(),
            stats: FrameStats {
                views_rendered: self.renders_this_frame,
                layout,
                nodes: self.tree.nodes.len(),
                reconciled: std::mem::take(&mut self.reconciled),
                animating: self.driver.active.len(),
                paint: paint_stats,
            },
        }
    }

    /// Lay out what changed and bring the absolute bounds up to date.
    /// Returns whether a layout ran and the roots of the subtrees whose
    /// bounds may have changed.
    fn update_layout(&mut self, tree: &mut Tree) -> (bool, Vec<ElementId>) {
        let mut ran = false;
        let mut changed = Vec::new();
        if let Some(node) = tree.root.and_then(|r| tree.nodes.get(&r)).map(|n| n.layout)
            && tree.layout.needs_compute(node)
            && let Ok(out) = tree.layout.compute(node, self.viewport)
        {
            ran = out.ran;
            changed.extend(out.changed.iter().filter_map(|n| tree.element_of(*n)));
        }
        // The subtree of the root covers every other one.
        if changed.first() == tree.root.as_ref() {
            changed.truncate(1);
        }
        for &id in &changed {
            tree.update_bounds_from(&self.layers, id);
        }
        // Layer changes made while the tree was being reconciled, and
        // elements that got or lost a layer.
        for layer in std::mem::take(&mut self.layers.reframed) {
            tree.relayered
                .extend_from_slice(tree.layered(layer).to_vec().as_slice());
        }
        for id in std::mem::take(&mut tree.relayered) {
            tree.update_bounds_from(&self.layers, id);
        }
        (ran, changed)
    }

    pub(crate) fn viewport_rect(&self) -> Rect {
        Rect::from_origin_size(Point::ZERO, self.viewport)
    }

    /// `id` and its subtree are somewhere else now.
    pub(crate) fn note_moved(&mut self, id: ElementId) {
        self.revision += 1;
        self.moved.insert(id, self.revision);
    }

    /// Changes whenever [`App::content_revision`] changes or something
    /// moves.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The [`App::revision`] of the last reconcile: until it changes again,
    /// the elements, their semantics and their text are as they were, and
    /// only positions can differ (see [`App::moved_since`]).
    #[must_use]
    pub fn content_revision(&self) -> u64 {
        self.content_revision
    }

    /// Call `f` with the [`App::visual_bounds`] of every element that may
    /// have moved since `revision` (by a layer, a translation, a scale or
    /// layout). Elements under two moved subtrees are visited twice.
    pub fn moved_since(&self, revision: u64, mut f: impl FnMut(ElementId, Rect)) {
        for (&root, &at) in &self.moved {
            if at <= revision {
                continue;
            }
            let Some(to_window) = self.to_window(root) else {
                continue;
            };
            let mut stack = vec![(root, to_window)];
            while let Some((id, outer)) = stack.pop() {
                let Some(node) = self.tree.nodes.get(&id) else {
                    continue;
                };
                let own = node.layer_transform(&self.layers).then(outer);
                f(id, own.apply_rect(&node.bounds));
                let inner = node.transform(&self.layers).then(outer);
                stack.extend(node.children.iter().map(|c| (*c, inner)));
            }
        }
    }

    /// The transform from the space `id` is placed in (its parent's layout
    /// space) to the window. Composed from the root down, in the order
    /// [`App::moved_since`] composes, so the two agree to the bit.
    fn to_window(&self, id: ElementId) -> Option<Transform2D> {
        let parent = self.tree.nodes.get(&id)?.parent;
        Some(
            match parent.and_then(|p| Some((p, self.tree.nodes.get(&p)?))) {
                Some((p, node)) => node.transform(&self.layers).then(self.to_window(p)?),
                None => Transform2D::IDENTITY,
            },
        )
    }

    /// The bounds of `view`'s root element as of the last layout, and
    /// re-render the view whenever they change (see
    /// [`ViewContext::layout_bounds`](crate::ViewContext::layout_bounds)).
    pub(crate) fn watch_layout(&mut self, view: EntityId) -> Option<Rect> {
        *self.layout_watch.entry(view).or_insert(None)
    }

    /// After a layout: mark the watching views whose root bounds changed
    /// dirty, so they render once more with their real size.
    fn notify_layout_watchers(&mut self, tree: &Tree) {
        for (vid, seen) in &mut self.layout_watch {
            let Some(node) = self
                .view_slots
                .get(vid)
                .and_then(|slot| tree.nodes.get(slot))
                .filter(|n| n.view == Some(*vid))
            else {
                continue;
            };
            if *seen != Some(node.bounds) {
                *seen = Some(node.bounds);
                self.dirty_views.insert(*vid);
            }
        }
    }

    fn render_dirty_views(&mut self, tree: &mut Tree) {
        let depth_of = |tree: &Tree, mut id: ElementId| {
            let mut d = 0usize;
            while let Some(p) = tree.nodes.get(&id).and_then(|n| n.parent) {
                d += 1;
                id = p;
            }
            d
        };
        let mut order: Vec<(usize, EntityId, ElementId)> = Vec::new();
        for vid in std::mem::take(&mut self.dirty_views) {
            match self.view_slots.get(&vid) {
                Some(slot) if tree.nodes.get(slot).is_some_and(|n| n.view == Some(vid)) => {
                    order.push((depth_of(tree, *slot), vid, *slot));
                }
                _ => {}
            }
        }
        order.sort_unstable();
        self.dirty_views = order.iter().map(|(_, v, _)| *v).collect();
        for (_, vid, slot) in order {
            if !self.dirty_views.contains(&vid) {
                continue; // rendered while reconciling an ancestor
            }
            let Some(any) = self.views.get(&vid).copied() else {
                self.dirty_views.remove(&vid);
                continue;
            };
            let (parent, owner) = match tree.nodes.get(&slot) {
                Some(n) => (n.parent, n.owner),
                None => continue,
            };
            reconcile(tree, self, slot, parent, Element::from_any(any), owner);
        }
        // Views rendered during this frame that were notified again stay
        // dirty for the next frame; unmounted views are dropped.
        let mounted: BTreeSet<EntityId> = self
            .dirty_views
            .iter()
            .copied()
            .filter(|v| self.view_slots.contains_key(v))
            .collect();
        self.dirty_views = mounted;
    }

    pub(crate) fn forget_element(&mut self, id: ElementId, view: Option<EntityId>) {
        self.element_state.remove(&id);
        self.moved.remove(&id);
        if self.focus == Some(id) {
            self.focus = None;
            self.focus_removed = true;
        }
        self.input.hovered.retain(|e| *e != id);
        self.input.pressed.retain(|e| *e != id);
        // An active one ends once the frame has its elements
        // (`end_lost_drag`).
        if self.input.drag.is_some_and(|d| d.target == id && !d.active) {
            self.input.drag = None;
        }
        self.driver.active.retain(|e| *e != id);
        for slot in &mut self.driver.large {
            if slot.is_some_and(|(e, _)| e == id) {
                *slot = None;
            }
        }
        if let Some(v) = view
            && self.view_slots.get(&v) == Some(&id)
        {
            self.view_slots.remove(&v);
        }
    }

    fn resolve_visuals(&mut self) {
        let dirty = std::mem::take(&mut self.tree.visual_dirty);
        for id in dirty {
            let focus_visible = self.focus == Some(id) && self.focus_visible;
            let Some(node) = self.tree.nodes.get_mut(&id) else {
                continue;
            };
            let targets = Targets::resolve(&node.visual, node.hovered, node.pressed, focus_visible);
            let before = node.anims.placement();
            let started: Started = node.anims.apply(targets, &node.visual, &self.motion);
            let moved = node.anims.placement() != before;
            if moved {
                self.note_moved(id);
            }
            if started.any {
                self.activate(id, started.large);
            }
        }
    }

    fn activate(&mut self, id: ElementId, large: bool) {
        if !self.driver.active.contains(&id) {
            self.driver.active.push(id);
        }
        if !large || self.driver.large.iter().flatten().any(|(e, _)| *e == id) {
            return;
        }
        self.driver.seq += 1;
        let seq = self.driver.seq;
        if let Some(free) = self.driver.large.iter_mut().find(|s| s.is_none()) {
            *free = Some((id, seq));
            return;
        }
        // Budget: at most two large animations. Finish the oldest.
        let oldest = usize::from(
            self.driver.large[1].map_or(0, |(_, s)| s) < self.driver.large[0].map_or(0, |(_, s)| s),
        );
        if let Some((old, _)) = self.driver.large[oldest] {
            if let Some(n) = self.tree.nodes.get_mut(&old) {
                n.anims.finish();
            }
            self.driver.evicted += 1;
        }
        self.driver.large[oldest] = Some((id, seq));
    }

    fn tick_animations(&mut self, dt: f32) {
        // Field by field, so stepping allocates nothing.
        let nodes = &mut self.tree.nodes;
        let (revision, moved) = (&mut self.revision, &mut self.moved);
        self.driver.active.retain(|id| {
            nodes.get_mut(id).is_some_and(|n| {
                let before = n.anims.placement();
                let moving = n.anims.step(dt);
                if n.anims.placement() != before {
                    *revision += 1;
                    moved.insert(*id, *revision);
                }
                moving
            })
        });
        for slot in &mut self.driver.large {
            if let Some((id, _)) = *slot
                && !self.driver.active.contains(&id)
            {
                *slot = None;
            }
        }
    }

    /// Animation counters.
    #[must_use]
    pub fn animation_stats(&self) -> AnimationStats {
        AnimationStats {
            active: self.driver.active.len(),
            capacity: self.driver.active.capacity(),
            large: self.driver.large.iter().flatten().count(),
            large_evicted: self.driver.evicted,
        }
    }

    // ---- queries -------------------------------------------------------

    /// Absolute layout bounds of an element (before transforms).
    #[must_use]
    pub fn bounds(&self, id: ElementId) -> Option<Rect> {
        self.tree.nodes.get(&id).map(|n| n.bounds)
    }

    /// Where an element sits on screen: its layout bounds mapped through
    /// its layer and its ancestors' transforms (layers: scrolling, canvas
    /// pan and zoom; translation and scale), not its own translation or
    /// scale (press feedback). Anchor popups with this.
    #[must_use]
    pub fn visual_bounds(&self, id: ElementId) -> Option<Rect> {
        let node = self.tree.nodes.get(&id)?;
        let t = node.layer_transform(&self.layers).then(self.to_window(id)?);
        Some(t.apply_rect(&node.bounds))
    }

    /// A window point in the layout space of element `id` (the space of
    /// [`App::bounds`]): the inverse of [`App::visual_bounds`]. `None` if
    /// the element is unknown or scaled to nothing.
    #[must_use]
    pub fn to_layout(&self, id: ElementId, point: Point) -> Option<Point> {
        let node = self.tree.nodes.get(&id)?;
        let t = node.layer_transform(&self.layers).then(self.to_window(id)?);
        Some(t.inverse()?.apply(point))
    }

    /// The box of `id` in the layout space of its ancestor `ancestor`
    /// (through the transforms in between). `None` if it is not one.
    #[must_use]
    pub fn bounds_within(&self, id: ElementId, ancestor: ElementId) -> Option<Rect> {
        let node = self.tree.nodes.get(&id)?;
        let mut t = node.layer_transform(&self.layers);
        let mut cur = node.parent;
        loop {
            let p = cur?;
            if p == ancestor {
                return Some(t.apply_rect(&node.bounds));
            }
            let n = self.tree.nodes.get(&p)?;
            t = t.then(n.transform(&self.layers));
            cur = n.parent;
        }
    }

    /// The root element of `view`, while it is mounted.
    #[must_use]
    pub fn view_element(&self, view: EntityId) -> Option<ElementId> {
        let slot = *self.view_slots.get(&view)?;
        self.tree
            .nodes
            .get(&slot)
            .is_some_and(|n| n.view == Some(view))
            .then_some(slot)
    }

    /// The first element (depth-first) whose name or key is `name`.
    #[must_use]
    pub fn find(&self, name: &str) -> Option<ElementId> {
        let mut stack: Vec<ElementId> = self.tree.root.into_iter().collect();
        while let Some(id) = stack.pop() {
            let node = self.tree.nodes.get(&id)?;
            if &*node.label == name || node.key.as_deref() == Some(name) {
                return Some(id);
            }
            stack.extend(node.children.iter().rev());
        }
        None
    }

    /// Children of an element.
    #[must_use]
    pub fn children_of(&self, id: ElementId) -> Vec<ElementId> {
        self.tree
            .nodes
            .get(&id)
            .map(|n| n.children.clone())
            .unwrap_or_default()
    }

    /// The debug label (name, key or kind) of an element.
    #[must_use]
    pub fn label(&self, id: ElementId) -> Option<String> {
        self.tree.nodes.get(&id).map(|n| n.label.to_string())
    }

    /// Current (animated) translation of an element.
    #[must_use]
    pub fn translation(&self, id: ElementId) -> Option<Vec2> {
        self.tree.nodes.get(&id).map(|n| n.anims.translate.value())
    }

    /// Current (animated) scale of an element.
    #[must_use]
    pub fn scale_of(&self, id: ElementId) -> Option<f32> {
        self.tree.nodes.get(&id).map(|n| n.anims.scale.value())
    }

    /// Current opacity of an element (animated, times its layer's).
    #[must_use]
    pub fn opacity_of(&self, id: ElementId) -> Option<f32> {
        self.tree.nodes.get(&id).map(|n| n.opacity(&self.layers))
    }

    /// Current (animated) background of an element.
    #[must_use]
    pub fn background(&self, id: ElementId) -> Option<livspeil_ui_theme::Color> {
        self.tree.nodes.get(&id).map(|n| n.anims.bg.value())
    }

    /// The topmost element under `point`.
    #[must_use]
    pub fn hit_test(&self, point: Point) -> Option<ElementId> {
        self.hit_path(point).last().copied()
    }

    fn hit_path(&self, point: Point) -> Vec<ElementId> {
        hit_path(&self.tree, &self.layers, self.viewport_rect(), point)
    }

    /// Whether the pointer is over the element (or a descendant).
    #[must_use]
    pub fn is_hovered(&self, id: ElementId) -> bool {
        self.tree.nodes.get(&id).is_some_and(|n| n.hovered)
    }

    /// Whether the element is pressed.
    #[must_use]
    pub fn is_pressed(&self, id: ElementId) -> bool {
        self.tree.nodes.get(&id).is_some_and(|n| n.pressed)
    }

    /// The focused element.
    #[must_use]
    pub fn focused(&self) -> Option<ElementId> {
        self.focus
    }

    /// Whether the focus ring is shown (focus came from the keyboard).
    #[must_use]
    pub fn focus_visible(&self) -> bool {
        self.focus_visible
    }

    /// Text dump of the retained tree with absolute bounds.
    #[must_use]
    pub fn dump_tree(&self) -> String {
        dump(&self.tree, &self.layers)
    }

    /// Dump a scene with element labels.
    #[must_use]
    pub fn dump_scene(&self, scene: &Scene) -> String {
        scene.dump(|id| self.label(id).unwrap_or_else(|| format!("{id:?}")))
    }

    /// Layout counters.
    #[must_use]
    pub fn layout_stats(&self) -> livspeil_ui_layout::LayoutStats {
        self.tree.layout.stats()
    }

    // ---- element state -------------------------------------------------

    /// State of type `S` stored for element `id` (dropped when the element
    /// leaves the tree).
    #[must_use]
    pub fn element_state<S: 'static>(&self, id: ElementId) -> Option<&S> {
        self.element_state
            .get(&id)?
            .get(&TypeId::of::<S>())?
            .downcast_ref()
    }

    /// State of type `S` for element `id`, created with `Default` if absent.
    pub fn element_state_mut<S: Default + 'static>(&mut self, id: ElementId) -> &mut S {
        let slot = self
            .element_state
            .entry(id)
            .or_default()
            .entry(TypeId::of::<S>())
            .or_insert_with(|| Box::new(S::default()));
        if !slot.is::<S>() {
            *slot = Box::new(S::default());
        }
        match slot.downcast_mut::<S>() {
            Some(s) => s,
            None => unreachable!("slot type checked above"),
        }
    }

    // ---- focus ---------------------------------------------------------

    /// Focus an element (no focus ring, as from a pointer).
    pub fn focus(&mut self, id: ElementId) {
        self.set_focus(Some(id), false);
    }

    /// After the tree changed: if the focused element went away, focus its
    /// nearest focusable ancestor that is left, so keys keep reaching the
    /// handlers around it. Then remember where the focused element is.
    fn settle_focus(&mut self) {
        if std::mem::take(&mut self.focus_removed) && self.focus.is_none() {
            self.notify(FOCUS);
            let heir = self.focus_ancestors.1.iter().copied().find(|id| {
                self.tree
                    .nodes
                    .get(id)
                    .is_some_and(|n| n.tab_index.is_some())
            });
            self.set_focus(heir, false);
        }
        let mut ancestors = Vec::new();
        let mut cur = self.focus.and_then(|f| self.tree.nodes.get(&f)?.parent);
        while let Some(id) = cur {
            ancestors.push(id);
            cur = self.tree.nodes.get(&id).and_then(|n| n.parent);
        }
        // An element focused before it is mounted keeps nothing yet.
        self.focus_ancestors = (self.focus, ancestors);
    }

    /// Clear focus.
    pub fn blur(&mut self) {
        self.set_focus(None, false);
    }

    pub(crate) fn set_focus(&mut self, id: Option<ElementId>, visible: bool) {
        if self.focus == id && self.focus_visible == visible {
            return;
        }
        for e in self.focus.into_iter().chain(id) {
            self.tree.visual_dirty.push(e);
        }
        self.focus = id;
        self.focus_removed = false;
        self.focus_visible = visible && id.is_some();
        self.paint_dirty = true;
        self.notify(FOCUS);
    }

    /// Run `f` whenever something else has the focus, or nothing, until
    /// `owner` is released: before a press that moved it is told to anyone.
    /// Where keys go then: [`App::keys_reach`].
    pub fn observe_focus(&mut self, owner: EntityId, f: impl Fn(&mut App) + 'static) {
        self.observe_for(owner, FOCUS, f);
    }

    /// Whether `element` hears the keys pressed now, unless one it is in takes
    /// them: it has the focus, or is around what has it, or around the
    /// window's home for keys when they start there.
    #[must_use]
    pub fn keys_reach(&self, element: ElementId) -> bool {
        self.focus_path().contains(&element)
    }

    /// Whether the keys pressed now are claimed ([`Element::claims_keys`]):
    /// what has the focus, or something around it, takes every key, so a
    /// handler above that takes keys for itself lets them through.
    #[must_use]
    pub fn keys_claimed(&self) -> bool {
        self.focus_path()
            .iter()
            .any(|id| self.tree.nodes.get(id).is_some_and(|n| n.claims_keys))
    }

    /// [`App::keys_reach`], if `focused` had the focus, or nothing had.
    #[must_use]
    pub fn keys_would_reach(&self, element: ElementId, focused: Option<ElementId>) -> bool {
        self.path_of_keys(focused).contains(&element)
    }

    /// Tab order of the active focus scope: positive tab indices ascending,
    /// then index 0 in tree order. If focus is inside a focus scope,
    /// traversal stays in it.
    #[must_use]
    pub fn tab_order(&self) -> Vec<ElementId> {
        let mut scope = self.tree.root;
        let mut cur = self.focus;
        while let Some(id) = cur {
            let Some(n) = self.tree.nodes.get(&id) else {
                break;
            };
            if n.focus_scope {
                scope = Some(id);
                break;
            }
            cur = n.parent;
        }
        let mut order: Vec<(i32, usize, ElementId)> = Vec::new();
        let mut stack: Vec<ElementId> = scope.into_iter().collect();
        let mut seq = 0usize;
        while let Some(id) = stack.pop() {
            let Some(n) = self.tree.nodes.get(&id) else {
                continue;
            };
            if let Some(ti) = n.tab_index.filter(|t| *t >= 0) {
                order.push((if ti == 0 { i32::MAX } else { ti }, seq, id));
                seq += 1;
            }
            stack.extend(n.children.iter().rev());
        }
        order.sort_unstable();
        order.into_iter().map(|(_, _, id)| id).collect()
    }

    /// Move focus forward in tab order (shows the focus ring).
    pub fn focus_next(&mut self) {
        self.traverse(1);
    }

    /// Move focus backward in tab order (shows the focus ring).
    pub fn focus_prev(&mut self) {
        self.traverse(-1);
    }

    fn traverse(&mut self, dir: isize) {
        let order = self.tab_order();
        if order.is_empty() {
            return;
        }
        let len = order.len().cast_signed();
        let next = match self.focus.and_then(|f| order.iter().position(|e| *e == f)) {
            Some(i) => (i.cast_signed() + dir).rem_euclid(len),
            None if dir > 0 => 0,
            None => len - 1,
        };
        self.set_focus(Some(order[next.cast_unsigned()]), true);
    }

    /// The elements keys pass, from the window's root down to where they
    /// start: what has the focus, or the window's home for keys when that is
    /// inside it (as it is in the window, when nothing has the focus). One
    /// focused before it is on screen has only the root view above it.
    fn focus_path(&self) -> Vec<ElementId> {
        self.path_of_keys(self.focus)
    }

    fn path_of_keys(&self, focused: Option<ElementId>) -> Vec<ElementId> {
        let mut path = Vec::new();
        let focused = focused.or(self.tree.root);
        let mut cur = focused.and_then(|id| self.focus_home(id)).or(focused);
        while let Some(id) = cur {
            path.push(id);
            cur = match self.tree.nodes.get(&id) {
                Some(node) => node.parent,
                None => self.root_element().filter(|root| *root != id),
            };
        }
        path.reverse();
        path
    }

    /// The root view's element: the only one the window itself holds.
    fn root_element(&self) -> Option<ElementId> {
        let window = self.tree.nodes.get(&self.tree.root?)?;
        window.children.first().copied()
    }

    /// The window's home for keys (`Element::focus_home`) in `within`: the
    /// first in tree order.
    fn focus_home(&self, within: ElementId) -> Option<ElementId> {
        let mut stack = vec![within];
        while let Some(id) = stack.pop() {
            let Some(node) = self.tree.nodes.get(&id) else {
                continue;
            };
            if node.focus_home {
                return Some(id);
            }
            stack.extend(node.children.iter().rev().copied());
        }
        None
    }

    // ---- input ---------------------------------------------------------

    /// The children of `ids` that show a press on their parent.
    fn pressed_with(&self, ids: &[ElementId]) -> Vec<ElementId> {
        let nodes = &self.tree.nodes;
        ids.iter()
            .filter_map(|id| nodes.get(id))
            .flat_map(|n| n.children.iter().copied())
            .filter(|c| nodes.get(c).is_some_and(|n| n.visual.press_with_parent))
            .collect()
    }

    fn set_flag(&mut self, ids: &[ElementId], on: bool, hover: bool) {
        let with = if hover {
            Vec::new()
        } else {
            self.pressed_with(ids)
        };
        for id in ids.iter().chain(&with) {
            if let Some(n) = self.tree.nodes.get_mut(id) {
                let refinement = if hover {
                    n.hovered = on;
                    n.visual.hover.is_some()
                } else {
                    n.pressed = on;
                    n.visual.active.is_some()
                };
                if refinement {
                    self.tree.visual_dirty.push(*id);
                    self.paint_dirty = true;
                }
            }
        }
    }

    fn set_hovered(&mut self, path: Vec<ElementId>) {
        let old = std::mem::take(&mut self.input.hovered);
        let gone: Vec<ElementId> = old.iter().copied().filter(|e| !path.contains(e)).collect();
        let new: Vec<ElementId> = path.iter().copied().filter(|e| !old.contains(e)).collect();
        self.set_flag(&gone, false, true);
        self.set_flag(&new, true, true);
        self.input.hovered = path;
    }

    fn refresh_hover(&mut self) {
        if let Some(p) = self.input.pointer {
            let path = self.hit_path(p);
            self.set_hovered(path);
        }
    }

    /// Route an input event.
    ///
    /// A key press that moves focus takes the text it produces with it: a
    /// shortcut that opens a text field does not type its letter into it.
    pub fn dispatch(&mut self, event: InputEvent) {
        let stale = std::mem::take(&mut self.stale_text);
        match event {
            InputEvent::Pointer(e) => self.dispatch_pointer(e),
            InputEvent::PointerLeft => {
                self.input.pointer = None;
                self.notify(POINTER);
                self.set_hovered(Vec::new());
            }
            InputEvent::Key(e)
                if e.pressed
                    && e.key == Key::Named(NamedKey::Escape)
                    && self.input.drag.is_some_and(|d| d.active) =>
            {
                self.cancel_drag();
            }
            InputEvent::Key(e) => {
                let (before, pressed) = (self.focus, e.pressed);
                self.dispatch_key(e);
                self.flush_effects();
                self.stale_text = pressed && self.focus != before;
            }
            InputEvent::Text(t) if !stale => self.dispatch_text(&t),
            InputEvent::Text(_) => {}
            InputEvent::Ime(e) => self.dispatch_ime(&e),
            InputEvent::Grab(e) => {
                if e == GrabEvent::Ended {
                    self.grab_pointer(PointerGrab::Free);
                }
                self.dispatch_grab(&e);
            }
        }
        self.flush_effects();
    }

    /// Move the focus to what the press on `path` is on.
    fn focus_pressed(&mut self, path: &[ElementId]) {
        for id in path.iter().rev() {
            match self.tree.nodes.get(id) {
                Some(n) if n.keeps_focus => return,
                Some(n) if n.tab_index.is_some() => return self.set_focus(Some(*id), false),
                _ => {}
            }
        }
        self.set_focus(None, false);
    }

    /// Run `f` whenever the pointer moves, over whatever it is, or leaves the
    /// window, or the app takes or frees it ([`App::grab_pointer`]), until
    /// `owner` is released. Where it is then: [`App::pointer_position`].
    pub fn observe_pointer(&mut self, owner: EntityId, f: impl Fn(&mut App) + 'static) {
        self.observe_for(owner, POINTER, f);
    }

    fn dispatch_pointer(&mut self, ev: PointerEvent) {
        let pos = ev.position;
        self.input.pointer = Some(pos);
        self.input.modifiers = ev.modifiers;
        self.notify(POINTER);
        match ev.kind {
            PointerKind::Move => {
                let hit = self.hit_path(pos);
                self.set_hovered(hit.clone());
                if let Some(mut d) = self.input.drag {
                    self.input.tracker.push(ev.time, pos);
                    let far = (pos - d.start).length() >= DRAG_THRESHOLD;
                    d.moved |= far;
                    let phase = if d.active {
                        Some(DragPhase::Move)
                    } else if far {
                        d.active = true;
                        Some(DragPhase::Start)
                    } else {
                        None
                    };
                    let delta = pos - d.last;
                    d.last = pos;
                    self.input.drag = Some(d);
                    if let Some(phase) = phase {
                        self.fire_drag(d, phase, pos, delta);
                    }
                }
                let path = self.input.capture.clone().unwrap_or(hit);
                self.dispatch_pointer_path(&path, PointerFilter::Move, &ev);
            }
            PointerKind::Down(button) if self.gives_up(button) => {}
            PointerKind::Down(button) => {
                self.input.button = Some(button);
                let path = self.hit_path(pos);
                self.focus_pressed(&path);
                self.input.cancelled = false;
                self.press(&path, pos);
                self.input.tracker.reset();
                self.input.tracker.push(ev.time, pos);
                // A press stopped on its way down belongs to the element
                // that stopped it: nothing below it is pressed, dragged or
                // clicked by it (an inspector's picker, an input lock).
                if let Some(claimed) = self.dispatch_pointer_path(&path, PointerFilter::Down, &ev)
                    && let Some(at) = path.iter().position(|id| *id == claimed)
                {
                    self.set_flag(&path[at + 1..], false, false);
                    self.press(&path[..=at], pos);
                }
                self.catch(pos);
            }
            PointerKind::Up(button) if self.input.given_up.contains(&button) => {
                self.input.given_up.retain(|b| *b != button);
                // Who heard of the drag's press hears of its release.
                if self.input.button == Some(button)
                    && let Some(path) = self.input.capture.take()
                {
                    self.dispatch_pointer_path(&path, PointerFilter::Up, &ev);
                    let pressed = std::mem::take(&mut self.input.pressed);
                    self.set_flag(&pressed, false, false);
                }
                let hit = self.hit_path(pos);
                self.set_hovered(hit);
            }
            PointerKind::Up(button) => {
                let path = self
                    .input
                    .capture
                    .take()
                    .unwrap_or_else(|| self.hit_path(pos));
                self.dispatch_pointer_path(&path, PointerFilter::Up, &ev);
                let drag = self.input.drag.take();
                if let Some(d) = drag.filter(|d| d.active && !d.moved) {
                    // Caught by the press and let go: no drag, maybe a click.
                    self.fire_drag(d, DragPhase::Cancel, pos, Vec2::ZERO);
                }
                if let Some(d) = drag.filter(|d| d.active && d.moved) {
                    self.input.tracker.push(ev.time, pos);
                    let delta = pos - d.last;
                    self.fire_drag(d, DragPhase::End, pos, delta);
                } else if std::mem::take(&mut self.input.cancelled) {
                    // The press belonged to a cancelled drag.
                } else if button == MouseButton::Left {
                    let now = self.hit_path(pos);
                    let target = path.iter().rev().find(|id| {
                        now.contains(id)
                            && self
                                .tree
                                .nodes
                                .get(id)
                                .and_then(|n| n.handlers.as_ref())
                                .is_some_and(|h| h.click.is_some())
                    });
                    if let Some(&target) = target {
                        self.fire_click(target, pos, ev.modifiers, false);
                    }
                }
                let pressed = std::mem::take(&mut self.input.pressed);
                self.set_flag(&pressed, false, false);
                let hit = self.hit_path(pos);
                self.set_hovered(hit);
            }
            PointerKind::Scroll(_) => {
                let path = self.hit_path(pos);
                self.dispatch_pointer_path(&path, PointerFilter::Scroll, &ev);
            }
        }
    }

    pub(crate) fn node_handlers(
        &self,
        id: ElementId,
    ) -> Option<(Rect, Rc<crate::element::Handlers>)> {
        let n = self.tree.nodes.get(&id)?;
        Some((n.bounds, n.handlers.clone()?))
    }

    /// `path` is pressed at `pos`: it gets the press's flags, moves and
    /// release, and its deepest drag handler the drag. A window's own drag
    /// ([`crate::Element::on_window_request`]) is never taken by a press on
    /// its content: only a handle in it hands it the press
    /// ([`EventCx::drag_press`]).
    fn press(&mut self, path: &[ElementId], pos: Point) {
        self.set_flag(path, true, false);
        self.input.pressed = path.to_vec();
        self.input.capture = Some(path.to_vec());
        self.input.drag = path
            .iter()
            .rev()
            .find(|id| {
                self.tree
                    .nodes
                    .get(id)
                    .and_then(|n| n.handlers.as_ref())
                    .is_some_and(|h| h.drag.is_some() && h.window.is_none())
            })
            .map(|&target| DragState {
                target,
                start: pos,
                last: pos,
                active: false,
                moved: false,
            });
    }

    /// The press being dispatched becomes the drag of `target` (its
    /// [`crate::Element::on_drag`]), from where it went down, unless its drag
    /// already started.
    fn drag_press(&mut self, target: ElementId) {
        if self.input.capture.is_none() || self.input.drag.is_some_and(|d| d.active) {
            return;
        }
        let Some(start) = self.input.pointer else {
            return;
        };
        self.input.drag = Some(DragState {
            target,
            start,
            last: start,
            active: false,
            moved: false,
        });
    }

    /// The press at `pos` starts the drag itself where the element says so
    /// ([`crate::Element::drag_at_press`]).
    fn catch(&mut self, pos: Point) {
        let Some(mut d) = self.input.drag.filter(|d| !d.active) else {
            return;
        };
        let when = self.node_handlers(d.target);
        let when = when.and_then(|(_, h)| h.drag_at_press.clone());
        if when.is_some_and(|when| when(self)) {
            d.active = true;
            self.input.drag = Some(d);
            self.fire_drag(d, DragPhase::Start, pos, Vec2::ZERO);
        }
    }

    /// Run the pointer handlers of `path`, capture then bubble, until one
    /// stops the event; returns the element that stopped it in the capture
    /// phase, if one did.
    fn dispatch_pointer_path(
        &mut self,
        path: &[ElementId],
        filter: PointerFilter,
        ev: &PointerEvent,
    ) -> Option<ElementId> {
        let &target = path.last()?;
        let mut calls = Vec::new();
        for phase in [Phase::Capture, Phase::Bubble] {
            let ids: Vec<ElementId> = if phase == Phase::Capture {
                path.to_vec()
            } else {
                path.iter().rev().copied().collect()
            };
            for id in ids {
                if let Some((bounds, h)) = self.node_handlers(id) {
                    for (f, p, handler) in &h.pointer {
                        if *f == filter && *p == phase {
                            calls.push((id, bounds, phase, handler.clone()));
                        }
                    }
                }
            }
        }
        for (id, bounds, phase, handler) in calls {
            let mut cx = EventCx::new(self, target, id, bounds, phase);
            handler(ev, &mut cx);
            if cx.stopped {
                return (phase == Phase::Capture).then_some(id);
            }
        }
        None
    }

    /// Whether the press of `button` only gives up the drag under way, or
    /// comes while the buttons of one given up are still down.
    fn gives_up(&mut self, button: MouseButton) -> bool {
        let held = &mut self.input.given_up;
        if held.contains(&button) {
            // Its release was lost: this is a new press.
            held.clear();
        } else if !held.is_empty() {
            held.push(button);
            return true;
        }
        if !self.input.drag.is_some_and(|d| d.active) {
            return false;
        }
        self.cancel_drag();
        match self.input.button {
            Some(first) if first != button => {
                self.input.given_up = vec![first, button];
                true
            }
            _ => false,
        }
    }

    /// An active drag whose element this frame removed, or left without a
    /// drag handler, is cancelled.
    fn end_lost_drag(&mut self) {
        let lost = self.input.drag.is_some_and(|d| {
            d.active
                && self
                    .node_handlers(d.target)
                    .is_none_or(|(_, h)| h.drag.is_none())
        });
        if lost {
            self.cancel_drag();
            self.flush_effects();
        }
    }

    /// The active drag gets [`DragPhase::Cancel`] and ends (Escape, whose
    /// key goes no further, another button, or its element is lost).
    fn cancel_drag(&mut self) {
        let Some(d) = self.input.drag.take() else {
            return;
        };
        self.input.cancelled = true;
        let pos = self.input.pointer.unwrap_or(d.last);
        self.fire_drag(d, DragPhase::Cancel, pos, Vec2::ZERO);
    }

    fn fire_drag(&mut self, d: DragState, phase: DragPhase, pos: Point, delta: Vec2) {
        let known = self.input.dragging.take();
        let now = self.node_handlers(d.target).and_then(|(bounds, h)| {
            let handler = h.drag.clone()?;
            Some(Dragging { bounds, handler })
        });
        let Some(Dragging { bounds, handler }) = now.or(known) else {
            return;
        };
        if matches!(phase, DragPhase::Start | DragPhase::Move) {
            let handler = handler.clone();
            self.input.dragging = Some(Dragging { bounds, handler });
        }
        let event = DragEvent {
            phase,
            start: d.start,
            position: pos,
            delta,
            velocity: self.input.tracker.velocity(),
            moved: d.moved,
        };
        let mut cx = EventCx::new(self, d.target, d.target, bounds, Phase::Bubble);
        handler(&event, &mut cx);
    }

    pub(crate) fn fire_click(
        &mut self,
        id: ElementId,
        pos: Point,
        modifiers: Modifiers,
        keyboard: bool,
    ) -> bool {
        let Some((bounds, h)) = self.node_handlers(id) else {
            return false;
        };
        let Some(handler): Option<ClickHandler> = h.click.clone() else {
            return false;
        };
        let event = ClickEvent {
            position: pos,
            modifiers,
            keyboard,
        };
        let mut cx = EventCx::new(self, id, id, bounds, Phase::Bubble);
        handler(&event, &mut cx);
        true
    }

    fn dispatch_key(&mut self, ev: KeyEvent) {
        let path = self.focus_path();
        let Some(&target) = path.last() else {
            return;
        };
        let mut calls = Vec::new();
        for phase in [Phase::Capture, Phase::Bubble] {
            let ids: Vec<ElementId> = if phase == Phase::Capture {
                path.clone()
            } else {
                path.iter().rev().copied().collect()
            };
            for id in ids {
                if let Some((bounds, h)) = self.node_handlers(id) {
                    for (p, handler) in &h.key {
                        if *p == phase {
                            calls.push((id, bounds, phase, handler.clone()));
                        }
                    }
                }
            }
        }
        for (id, bounds, phase, handler) in calls {
            let mut cx = EventCx::new(self, target, id, bounds, phase);
            handler(&ev, &mut cx);
            if cx.stopped {
                return;
            }
        }
        if !ev.pressed {
            return;
        }
        let contexts: Vec<Rc<str>> = path
            .iter()
            .rev()
            .filter_map(|id| self.tree.nodes.get(id).and_then(|n| n.key_context.clone()))
            .collect();
        if let Some(action) = self.keymap.action_for(&ev.keystroke(), &contexts) {
            if ev.repeat && !self.action_repeats(&action) {
                return;
            }
            self.dispatch_action(&action);
        }
    }

    /// Dispatch a named action from the focused element up to the root.
    /// The first element with a handler for it handles it. Unhandled
    /// built-ins: `focus.next`, `focus.prev`, and `ui.activate` (clicks the
    /// focused element). Returns whether anything handled it.
    pub fn dispatch_action(&mut self, action: &str) -> bool {
        let path = self.focus_path();
        let Some(&target) = path.last() else {
            return false;
        };
        for id in path.iter().rev() {
            let Some((bounds, h)) = self.node_handlers(*id) else {
                continue;
            };
            if let Some((_, handler)) = h.actions.iter().find(|(name, _)| &**name == action) {
                let handler = handler.clone();
                let mut cx = EventCx::new(self, target, *id, bounds, Phase::Bubble);
                handler(&mut cx);
                self.flush_effects();
                return true;
            }
        }
        let handled = match action {
            actions::FOCUS_NEXT => {
                self.focus_next();
                true
            }
            actions::FOCUS_PREV => {
                self.focus_prev();
                true
            }
            actions::ACTIVATE => match self.focus {
                Some(f) => {
                    let center = self.visual_bounds(f).map_or(Point::ZERO, |b| b.center());
                    self.fire_click(f, center, Modifiers::NONE, true)
                }
                None => false,
            },
            _ => false,
        };
        self.flush_effects();
        handled
    }

    fn dispatch_text(&mut self, text: &str) {
        let path = self.focus_path();
        let Some(&target) = path.last() else {
            return;
        };
        for id in path.iter().rev() {
            if let Some((bounds, h)) = self.node_handlers(*id)
                && let Some(handler) = h.text.clone()
            {
                let mut cx = EventCx::new(self, target, *id, bounds, Phase::Bubble);
                handler(text, &mut cx);
                return;
            }
        }
    }

    /// A [`GrabEvent`] to the deepest handler on the focused path.
    fn dispatch_grab(&mut self, ev: &GrabEvent) {
        let path = self.focus_path();
        let Some(&target) = path.last() else {
            return;
        };
        for id in path.iter().rev() {
            if let Some((bounds, h)) = self.node_handlers(*id)
                && let Some(handler) = h.grab.clone()
            {
                let mut cx = EventCx::new(self, target, *id, bounds, Phase::Bubble);
                handler(ev, &mut cx);
                return;
            }
        }
    }

    fn dispatch_ime(&mut self, ev: &ImeEvent) {
        let path = self.focus_path();
        let Some(&target) = path.last() else {
            return;
        };
        for id in path.iter().rev() {
            if let Some((bounds, h)) = self.node_handlers(*id)
                && let Some(handler) = h.ime.clone()
            {
                let mut cx = EventCx::new(self, target, *id, bounds, Phase::Bubble);
                handler(ev, &mut cx);
                return;
            }
        }
    }

    /// Hand a velocity (px/s) to an element's translation spring, for
    /// example a drag's release velocity. It is used by the next retarget.
    pub fn set_translate_velocity(&mut self, id: ElementId, velocity: Vec2) {
        if let Some(n) = self.tree.nodes.get_mut(&id) {
            n.anims.translate.set_velocity(velocity);
            self.tree.visual_dirty.push(id);
        }
    }

    /// Pointer position, if known.
    #[must_use]
    pub fn pointer_position(&self) -> Option<Point> {
        self.input.pointer
    }
}

impl Element {
    pub(crate) fn from_any(view: AnyView) -> Element {
        let mut e = div();
        e.kind = ElementKind::View(view);
        e
    }
}

/// Any input event.
#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    /// Pointer.
    Pointer(PointerEvent),
    /// The pointer left the window.
    PointerLeft,
    /// Key.
    Key(KeyEvent),
    /// Committed text input.
    Text(String),
    /// IME composition.
    Ime(ImeEvent),
    /// While the host holds the pointer for the app: raw motion, or the
    /// end of the hold (see [`PointerGrab`]).
    Grab(GrabEvent),
}

/// Context passed to event handlers; derefs to [`App`].
pub struct EventCx<'a> {
    app: &'a mut App,
    target: ElementId,
    current: ElementId,
    bounds: Rect,
    phase: Phase,
    stopped: bool,
}

impl fmt::Debug for EventCx<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventCx")
            .field("target", &self.target)
            .field("current", &self.current)
            .field("phase", &self.phase)
            .finish_non_exhaustive()
    }
}

impl<'a> EventCx<'a> {
    pub(crate) fn new(
        app: &'a mut App,
        target: ElementId,
        current: ElementId,
        bounds: Rect,
        phase: Phase,
    ) -> Self {
        EventCx {
            app,
            target,
            current,
            bounds,
            phase,
            stopped: false,
        }
    }

    /// The element the event is for (deepest in the path).
    #[must_use]
    pub fn target(&self) -> ElementId {
        self.target
    }

    /// The element whose handler is running.
    #[must_use]
    pub fn element_id(&self) -> ElementId {
        self.current
    }

    /// Bounds of the current element.
    #[must_use]
    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    /// A window position (a pointer position) in the layout space of the
    /// current element, so it can be compared with [`EventCx::bounds`]
    /// whatever scrolls, pans or scales the element.
    #[must_use]
    pub fn layout_position(&self, window: Point) -> Point {
        self.app.to_layout(self.current, window).unwrap_or(window)
    }

    /// Phase.
    #[must_use]
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Stop the event from reaching further handlers.
    pub fn stop_propagation(&mut self) {
        self.stopped = true;
    }

    /// Per-element state of the current element.
    pub fn state<S: Default + 'static>(&mut self) -> &mut S {
        let id = self.current;
        self.app.element_state_mut::<S>(id)
    }

    /// Ask the window the current element is in for `request`: the
    /// nearest element around it that is a window
    /// ([`Element::on_window_request`], a desktop's frame around an app's
    /// content) hears it, else the host does ([`App::request_window`]).
    pub fn request_window(&mut self, request: crate::WindowRequest) {
        let parent = |app: &App, id: ElementId| app.tree.nodes.get(&id).and_then(|n| n.parent);
        let mut at = parent(self.app, self.current);
        while let Some(id) = at {
            if let Some((bounds, handlers)) = self.app.node_handlers(id)
                && let Some(window) = handlers.window.clone()
            {
                let mut cx = EventCx::new(self.app, self.target, id, bounds, self.phase);
                window(request, &mut cx);
                return;
            }
            at = parent(self.app, id);
        }
        self.app.request_window(request);
    }

    /// While a press is handled, make it the drag of the current element
    /// ([`Element::on_drag`], and its [`Element::drag_at_press`]), whatever
    /// was pressed: for a window that takes a press on one of its handles
    /// ([`WindowRequest::Drag`](crate::WindowRequest::Drag)). Nothing once
    /// its drag has started.
    pub fn drag_press(&mut self) {
        let id = self.current;
        self.app.drag_press(id);
    }
}

impl Deref for EventCx<'_> {
    type Target = App;
    fn deref(&self) -> &App {
        self.app
    }
}

impl DerefMut for EventCx<'_> {
    fn deref_mut(&mut self) -> &mut App {
        self.app
    }
}

/// Convenience: a pointer event at time `t`.
#[must_use]
pub fn pointer(kind: PointerKind, x: f32, y: f32, t: Duration) -> PointerEvent {
    PointerEvent {
        kind,
        position: Point::new(x, y),
        modifiers: Modifiers::NONE,
        time: t,
    }
}
