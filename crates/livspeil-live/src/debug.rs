// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Bounded, typed diagnostics for Live Mode.
//!
//! The debugger is part of Livspeil's runtime architecture, not a log
//! viewer.  Producers publish small immutable facts (layer placement,
//! protocol state and causal events); the UI renders a snapshot of those
//! facts.  No producer hands the debugger a client object, a GPU resource or
//! a mutable compositor reference.  This keeps collection cheap and makes a
//! future Floor/host adapter a message boundary instead of a borrow maze.

use std::collections::{BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::time::Instant;

use livspeil_desk::{ClientId, Desktop, Rect, SurfaceId, WindowState};
use livspeil_ui_core::{Damage, Fill, PaintCmd, Scene, UiInspection, UiNodeKind, UiSemanticValue};
use livspeil_ui_layout::{Point, Rect as UiRect, Transform2D};
use serde_json::{Value, json};

use crate::live::{Overlay, OverlayLayer};

/// The maximum number of causal events retained for the visual debugger.
///
/// This is intentionally a hard bound.  A broken client must not be able to
/// turn a diagnostic surface into an unbounded allocation or log amplifier.
pub(crate) const EVENT_CAPACITY: usize = 256;

/// The maximum number of layer rows exposed in one snapshot.
pub(crate) const LAYER_CAPACITY: usize = 512;

/// Maximum records copied by a diagnostic export from any repeated snapshot
/// collection. The live snapshot is already bounded at its producer edges;
/// this second boundary keeps future producers from making export cost grow
/// accidentally.
const EXPORT_ITEM_CAPACITY: usize = 512;

const EXPORT_TEXT_CAPACITY: usize = 512;

const PHYSICAL_DAMAGE_CAPACITY: usize = 64;

/// Which debugger surface is active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Panel {
    /// The compositor/session pipeline and layer stack.
    #[default]
    System,
    /// Livspeil's retained UI tree and interaction state.
    Ui,
}

/// A stable target for a selection in the debugger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// A desk window.
    Surface(SurfaceId),
    /// An unframed client-owned surface.
    Overlay { client: ClientId, key: u64 },
}

/// A diagnostic event category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // Input and presentation are populated by host adapters.
pub(crate) enum Category {
    /// Desktop/model lifecycle.
    Desktop,
    /// Protocol or client boundary.
    Protocol,
    /// Surface/layer composition.
    Composition,
    /// Input, focus or pointer routing.
    Input,
    /// Host/output/presentation state.
    Presentation,
}

/// Event severity as shown by the debugger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // Trace/error are reserved for bounded host/protocol probes.
pub(crate) enum Severity {
    /// Normal state transition.
    Info,
    /// High-volume trace transition retained for recent context.
    Trace,
    /// A state that needs investigation.
    Warn,
    /// A failed or rejected transition.
    Error,
}

/// One bounded causal event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Event {
    /// Monotonic sequence within this Live instance.
    pub(crate) sequence: u64,
    /// Milliseconds since Live initialized.
    pub(crate) elapsed_ms: u64,
    pub(crate) category: Category,
    pub(crate) severity: Severity,
    pub(crate) target: Option<Target>,
    pub(crate) message: String,
}

/// The mutable event buffer owned by Live.
#[derive(Debug)]
pub(crate) struct EventLog {
    started: Instant,
    next: u64,
    entries: VecDeque<Event>,
}

impl Default for EventLog {
    fn default() -> Self {
        Self::new()
    }
}

impl EventLog {
    /// Create an empty bounded log.
    #[must_use]
    pub(crate) fn new() -> Self {
        EventLog {
            started: Instant::now(),
            next: 0,
            entries: VecDeque::with_capacity(EVENT_CAPACITY),
        }
    }

    /// Record one event, evicting the oldest event at the fixed bound.
    pub(crate) fn push(
        &mut self,
        category: Category,
        severity: Severity,
        target: Option<Target>,
        message: impl Into<String>,
    ) {
        let sequence = self.next;
        self.next = self.next.saturating_add(1);
        if self.entries.len() == EVENT_CAPACITY {
            self.entries.pop_front();
        }
        let elapsed_ms = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.entries.push_back(Event {
            sequence,
            elapsed_ms,
            category,
            severity,
            target,
            message: message.into(),
        });
    }

    /// Copy the current bounded history into an immutable snapshot.
    #[must_use]
    pub(crate) fn snapshot(&self) -> Vec<Event> {
        self.entries.iter().cloned().collect()
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

/// A diagnostic layer kind.  The debugger's own layer is deliberately not
/// included in [`Snapshot::layers`]; the UI adds it as a marked diagnostic
/// surface so it cannot contaminate the scene it is inspecting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LayerKind {
    /// The physical or host output.
    Output,
    /// A workspace/stage group.
    Workspace,
    /// A desk window.
    Window,
    /// An external client-owned overlay.
    Overlay,
    /// Livspeil's normal desktop UI.
    Ui,
}

/// Coarse health classification used consistently by the UI and export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // Warning/error become live once source probes are attached.
pub(crate) enum Health {
    /// The observed state is healthy.
    Healthy,
    /// The state is incomplete or waiting for another stage.
    Waiting,
    /// The state is suspicious but still progressing.
    Warning,
    /// The state failed or is known to be inconsistent.
    Error,
}

/// The content source that the host currently associates with a surface.
///
/// This is intentionally coarse.  The debugger must explain ownership and
/// stage transitions without exposing GPU handles or client-owned memory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SourceKind {
    /// No host source has been selected yet.
    #[default]
    Unknown,
    /// A shared-memory picture is resident in a host texture.
    SharedMemory,
    /// A DMA-BUF is currently sampled or held for direct scanout.
    DmaBuf,
    /// A surface tree was composed into a host-owned source.
    Composed,
}

/// Bounded evidence for one surface-tree part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PartEvidence {
    pub(crate) id: u64,
    pub(crate) offset: (i32, i32),
    pub(crate) source: SourceKind,
    pub(crate) logical_size: (u32, u32),
    pub(crate) crop: (u32, u32, u32, u32),
    pub(crate) opaque: bool,
    pub(crate) changed: Option<(u32, u32, u32, u32)>,
    pub(crate) uv: Option<UvRect>,
    pub(crate) alpha_visible_per_mille: Option<u16>,
    pub(crate) sampled_pixels: u32,
}

/// A normalized source rectangle in thousandths of the source texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UvRect {
    pub(crate) left: u16,
    pub(crate) top: u16,
    pub(crate) right: u16,
    pub(crate) bottom: u16,
}

/// Host-side evidence for one Live surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SurfaceEvidence {
    pub(crate) target: Target,
    /// The host/Floor window identity used by UI-core surface commands.
    pub(crate) host_id: u64,
    pub(crate) source: SourceKind,
    pub(crate) generation: Option<u64>,
    pub(crate) logical_size: Option<(u32, u32)>,
    pub(crate) rendered_size: Option<(u32, u32)>,
    /// The source crop as `(x, y, width, height)` in buffer pixels.
    pub(crate) crop: Option<(u32, u32, u32, u32)>,
    pub(crate) opaque: Option<bool>,
    pub(crate) pending: bool,
    pub(crate) showing: bool,
    pub(crate) texture: bool,
    pub(crate) health: Health,
    pub(crate) parts: Vec<PartEvidence>,
}

/// The last physical damage submitted by a session host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DamageSnapshot {
    pub(crate) frame: u64,
    pub(crate) full: bool,
    pub(crate) logical_rects: Vec<TraceRect>,
    pub(crate) rects: Vec<(i32, i32, u32, u32)>,
    pub(crate) scale_per_mille: u32,
    pub(crate) physical_size: (u32, u32),
}

/// A fixed-point rectangle captured at the final UI scene boundary.
/// Coordinates are thousandths of a logical pixel; using integers keeps a
/// frozen snapshot comparable and export-safe without retaining renderer
/// geometry or making `f32` part of the diagnostic equality contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TraceRect {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// The effective transform that reached one external picture in the scene.
/// Every component is scaled by 1000.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TraceTransform {
    pub(crate) a: i32,
    pub(crate) b: i32,
    pub(crate) c: i32,
    pub(crate) d: i32,
    pub(crate) e: i32,
    pub(crate) f: i32,
}

/// Whether the selected scene surface intersected the damage drawn for the
/// last output frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DamageState {
    /// The output buffer had to be redrawn in full.
    Full,
    /// The surface's visible scene bounds intersected output damage.
    Intersected,
    /// The surface was present but its visible bounds were not damaged.
    Unchanged,
}

/// Conservative coverage classification from later opaque scene items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CoverageState {
    /// No later opaque item is known to cover the surface.
    Uncovered,
    /// A later item overlaps, but its shape/source/opacity is insufficient
    /// to prove whether it covers the queried pixels.
    Unknown,
    /// Later opaque items cover part, but not all, of the surface.
    PartiallyCovered,
    /// Later opaque items cover the complete visible surface bounds.
    FullyCovered,
}

/// Final scene evidence for one external picture command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SceneEvidence {
    /// The host/Floor window identity used by UI-core surface commands.
    pub(crate) host_id: u64,
    pub(crate) command: u32,
    pub(crate) opacity_per_mille: u16,
    pub(crate) transform: TraceTransform,
    pub(crate) bounds: TraceRect,
    pub(crate) clip: Option<TraceRect>,
    pub(crate) damage: DamageState,
    pub(crate) physical_damage: DamageState,
    /// Indices into the session's bounded physical damage rectangle list.
    pub(crate) physical_damage_rects: Vec<u32>,
    pub(crate) coverage: CoverageState,
    pub(crate) covered_by: Option<u32>,
    /// Later non-rectangular, translucent or unknown content that prevents a
    /// stronger coverage conclusion.
    pub(crate) coverage_uncertain_by: Option<u32>,
}

/// Bounded host/Floor telemetry joined to the Live snapshot.
///
/// The values are facts collected at the host boundary.  They are copied into
/// the Live debugger snapshot, so freezing the debugger never retains a
/// renderer, device, buffer, or client object.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct HostSnapshot {
    pub(crate) backend: String,
    pub(crate) attached: bool,
    /// Whether the open debugger requested final-scene tracing.
    pub(crate) capture_scene_evidence: bool,
    /// Whether the open debugger requested bounded source pixel probes.
    ///
    /// This control bit travels beside the value-only host snapshot so the
    /// renderer can keep the normal path free of readback work.
    pub(crate) capture_pixel_samples: bool,
    pub(crate) known_windows: usize,
    pub(crate) waiting_windows: usize,
    pub(crate) showing_windows: usize,
    pub(crate) imported_buffers: usize,
    pub(crate) import_refused_buffers: usize,
    pub(crate) scanout_refused_buffers: usize,
    pub(crate) sync_blocked_buffers: usize,
    pub(crate) held_scanout_buffers: usize,
    pub(crate) gpu_timing_supported: bool,
    pub(crate) gpu_compositions: u64,
    pub(crate) shm_compositions: u64,
    pub(crate) composition_failures: u64,
    pub(crate) withheld_crop: u64,
    pub(crate) withheld_size: u64,
    pub(crate) withheld_import: u64,
    pub(crate) resident_texture_bytes: u64,
    pub(crate) peak_resident_texture_bytes: u64,
    pub(crate) last_damage: Option<DamageSnapshot>,
    pub(crate) scene: Vec<SceneEvidence>,
    pub(crate) presentation_attached: bool,
    pub(crate) output_frames_submitted: u64,
    pub(crate) output_frames_shown: u64,
    pub(crate) output_frames_pending: usize,
    pub(crate) output_frames_discarded: u64,
    pub(crate) output_direct_scanouts: u64,
    pub(crate) output_missed_vblanks: u64,
    pub(crate) surfaces: Vec<SurfaceEvidence>,
}

/// One occupied visual layer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Layer {
    pub(crate) target: Option<Target>,
    pub(crate) kind: LayerKind,
    pub(crate) label: String,
    pub(crate) detail: String,
    pub(crate) rect: Rect,
    pub(crate) z: usize,
    pub(crate) opacity: f32,
    pub(crate) visible: bool,
    pub(crate) hit_testable: bool,
    pub(crate) health: Health,
}

/// A desk surface in a snapshot.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Surface {
    pub(crate) target: Target,
    pub(crate) id: SurfaceId,
    pub(crate) client: ClientId,
    pub(crate) app_id: String,
    pub(crate) title: String,
    pub(crate) rect: Rect,
    pub(crate) state: WindowState,
    pub(crate) workspace: usize,
    pub(crate) focused: bool,
}

/// An external overlay in a snapshot.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ExternalOverlay {
    pub(crate) target: Target,
    pub(crate) layer: OverlayLayer,
    pub(crate) rect: Rect,
    pub(crate) hit_testable: bool,
}

/// Immutable diagnostics consumed by the visual debugger.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Snapshot {
    pub(crate) output: Rect,
    pub(crate) shown_workspace: usize,
    pub(crate) workspace_count: usize,
    pub(crate) client_count: usize,
    pub(crate) focused: Option<SurfaceId>,
    pub(crate) surfaces: Vec<Surface>,
    pub(crate) overlays: Vec<ExternalOverlay>,
    pub(crate) layers: Vec<Layer>,
    pub(crate) events: Vec<Event>,
    pub(crate) host: Option<HostSnapshot>,
}

/// Build the Live-side snapshot.  The function has no access to GPU handles
/// or client objects; those are supplied later by host/Floor adapters as
/// separate snapshot fields.
#[must_use]
pub(crate) fn snapshot(
    desktop: &Desktop,
    overlays: &[Overlay],
    events: &EventLog,
    host: Option<HostSnapshot>,
) -> Snapshot {
    let output = desktop.output();
    let shown_workspace = desktop.shown_workspace();
    let workspace_count = desktop.workspaces().len();
    let focused = desktop.focus();
    let mut surfaces = Vec::new();
    let mut layers = Vec::new();
    let mut z = 0;

    layers.push(Layer {
        target: None,
        kind: LayerKind::Output,
        label: "Output".to_owned(),
        detail: format!("{:.0}×{:.0} logical pixels", output.width, output.height),
        rect: output,
        z,
        opacity: 1.0,
        visible: true,
        hit_testable: false,
        health: Health::Healthy,
    });
    z += 1;

    for (workspace_index, workspace) in desktop.workspaces().iter().enumerate() {
        let visible = workspace_index == shown_workspace;
        layers.push(Layer {
            target: None,
            kind: LayerKind::Workspace,
            label: format!("Workspace {}", workspace_index + 1),
            detail: format!(
                "{:?} · {}",
                workspace.layout(),
                if visible { "shown" } else { "hidden" }
            ),
            rect: output,
            z,
            opacity: if visible { 1.0 } else { 0.0 },
            visible,
            hit_testable: false,
            health: Health::Healthy,
        });
        z += 1;

        for surface in desktop.stack_on(workspace_index) {
            let target = Target::Surface(surface.id());
            let state = surface.state();
            let health = if surface.is_closing() {
                Health::Waiting
            } else {
                Health::Healthy
            };
            surfaces.push(Surface {
                target,
                id: surface.id(),
                client: surface.owner(),
                app_id: surface.app_id().to_owned(),
                title: surface.title().to_owned(),
                rect: surface.rect(),
                state,
                workspace: workspace_index,
                focused: focused == Some(surface.id()),
            });
            layers.push(Layer {
                target: Some(target),
                kind: LayerKind::Window,
                label: if surface.app_id().is_empty() {
                    surface.title().to_owned()
                } else {
                    surface.app_id().to_owned()
                },
                detail: format!(
                    "surface {:?} · {} · {}",
                    surface.id(),
                    state_name(state),
                    if visible { "visible" } else { "off workspace" }
                ),
                rect: surface.rect(),
                z,
                opacity: if visible { 1.0 } else { 0.0 },
                visible,
                hit_testable: visible,
                health,
            });
            z += 1;
        }
    }

    let external_overlays: Vec<ExternalOverlay> = overlays
        .iter()
        .map(|overlay| {
            let target = Target::Overlay {
                client: overlay.client,
                key: overlay.key,
            };
            let hit_testable = overlay.layer.hit_testable();
            layers.push(Layer {
                target: Some(target),
                kind: LayerKind::Overlay,
                label: format!("{:?} overlay", overlay.layer),
                detail: format!(
                    "client {:?} · key {} · {}",
                    overlay.client,
                    overlay.key,
                    if hit_testable {
                        "hit-testable"
                    } else {
                        "visual only"
                    }
                ),
                rect: overlay.rect,
                z,
                opacity: 1.0,
                visible: true,
                hit_testable,
                health: Health::Healthy,
            });
            z += 1;
            ExternalOverlay {
                target,
                layer: overlay.layer,
                rect: overlay.rect,
                hit_testable,
            }
        })
        .collect();

    layers.push(Layer {
        target: None,
        kind: LayerKind::Ui,
        label: "Livspeil desktop UI".to_owned(),
        detail: "workspace indicator · notices · launcher".to_owned(),
        rect: output,
        z,
        opacity: 1.0,
        visible: true,
        hit_testable: true,
        health: Health::Healthy,
    });
    layers.truncate(LAYER_CAPACITY);

    let mut clients = BTreeSet::new();
    clients.extend(surfaces.iter().map(|surface| surface.client));
    clients.extend(
        external_overlays
            .iter()
            .filter_map(|overlay| match overlay.target {
                Target::Overlay { client, .. } => Some(client),
                Target::Surface(_) => None,
            }),
    );

    Snapshot {
        output,
        shown_workspace,
        workspace_count,
        client_count: clients.len(),
        focused,
        surfaces,
        overlays: external_overlays,
        layers,
        events: events.snapshot(),
        host,
    }
}

/// Trace the final transform, opacity, clip, coverage and damage state of
/// external picture commands in a renderer-agnostic scene.
///
/// This intentionally mirrors the state walk in `ui-core`'s damage tracker:
/// the debugger must report the same effective scene geometry that determines
/// repaint bounds, rather than reconstructing it from Live's logical window
/// rectangles. The result is bounded by the same layer cap as the scene
/// snapshot and contains no element tree or renderer resource.
#[must_use]
#[cfg(test)]
pub(crate) fn trace_scene(scene: &Scene, damage: &Damage) -> Vec<SceneEvidence> {
    trace_scene_with_output(scene, damage, None, 1.0, (0, 0), &|_| None)
}

/// Trace scene evidence with the output boundary's physical damage and
/// source opacity facts joined in. The source callback is value-only and is
/// called only for the bounded set of surface commands in the scene.
#[must_use]
pub(crate) fn trace_scene_with_output(
    scene: &Scene,
    damage: &Damage,
    physical_damage: Option<&[(i32, i32, u32, u32)]>,
    scale: f32,
    physical_size: (u32, u32),
    source_opaque: &dyn Fn(u64) -> Option<bool>,
) -> Vec<SceneEvidence> {
    #[derive(Clone, Copy)]
    struct State {
        transform: Transform2D,
        opacity: f32,
        clip: Option<UiRect>,
    }

    #[derive(Clone)]
    struct Pending {
        evidence: SceneEvidence,
        visible: Option<UiRect>,
    }

    const CAPACITY: usize = LAYER_CAPACITY;
    const STACK_CAPACITY: usize = LAYER_CAPACITY;
    let mut state = State {
        transform: Transform2D::IDENTITY,
        opacity: 1.0,
        clip: None,
    };
    let mut transforms = Vec::with_capacity(STACK_CAPACITY);
    let mut opacities = Vec::with_capacity(STACK_CAPACITY);
    let mut clips = Vec::with_capacity(STACK_CAPACITY);
    let mut pending = Vec::with_capacity(CAPACITY);
    let mut covers = Vec::with_capacity(CAPACITY);
    let mut uncertain = Vec::with_capacity(CAPACITY);

    for (command, item) in scene.commands.iter().enumerate() {
        if pending.len() == CAPACITY {
            break;
        }
        match item {
            PaintCmd::PushTransform(transform) => {
                if transforms.len() == STACK_CAPACITY {
                    break;
                }
                transforms.push(state.transform);
                state.transform = transform.then(state.transform);
            }
            PaintCmd::PopTransform => {
                state.transform = transforms.pop().unwrap_or(Transform2D::IDENTITY);
            }
            PaintCmd::PushOpacity(opacity) => {
                if opacities.len() == STACK_CAPACITY {
                    break;
                }
                opacities.push(state.opacity);
                state.opacity *= opacity;
            }
            PaintCmd::PopOpacity => {
                state.opacity = opacities.pop().unwrap_or(1.0);
            }
            PaintCmd::PushClip { rect, .. } => {
                if clips.len() == STACK_CAPACITY {
                    break;
                }
                clips.push(state.clip);
                let transformed = state.transform.apply_rect(rect);
                state.clip = Some(match state.clip {
                    Some(clip) => clip.intersection(&transformed).unwrap_or(UiRect::ZERO),
                    None => transformed,
                });
            }
            PaintCmd::PopClip => {
                state.clip = clips.pop().unwrap_or(None);
            }
            PaintCmd::Surface(surface) => {
                let transformed = state.transform.apply_rect(&surface.rect);
                let visible = state
                    .clip
                    .map_or(Some(transformed), |clip| clip.intersection(&transformed));
                let command = u32::try_from(command).unwrap_or(u32::MAX);
                let opaque = source_opaque(surface.surface.0).unwrap_or(false);
                if let Some(rect) = visible {
                    if state.opacity >= 0.999
                        && opaque
                        && surface.radii.is_zero()
                        && axis_aligned_positive(state.transform)
                        && covers.len() < CAPACITY
                    {
                        covers.push(CoverCandidate { command, rect });
                    } else if surface_may_affect(
                        state.opacity,
                        opaque,
                        surface.radii.is_zero(),
                        axis_aligned_positive(state.transform),
                    ) && uncertain.len() < CAPACITY
                    {
                        uncertain.push(UncertainCandidate { command, rect });
                    }
                }
                let (physical_damage, physical_damage_rects) =
                    physical_damage_attribution(visible, physical_damage, scale, physical_size);
                pending.push(Pending {
                    evidence: SceneEvidence {
                        host_id: surface.surface.0,
                        command,
                        opacity_per_mille: opacity_per_mille(state.opacity),
                        transform: trace_transform(state.transform),
                        bounds: trace_rect(visible.unwrap_or(UiRect::ZERO)),
                        clip: state.clip.map(trace_rect),
                        damage: damage_state(visible, damage),
                        physical_damage,
                        physical_damage_rects,
                        coverage: CoverageState::Uncovered,
                        covered_by: None,
                        coverage_uncertain_by: None,
                    },
                    visible,
                });
            }
            PaintCmd::Quad(quad) => {
                if let Some(rect) = visible_rect(state.transform, state.clip, quad.rect) {
                    let command = u32::try_from(command).unwrap_or(u32::MAX);
                    if state.opacity >= 0.999
                        && matches!(quad.fill, Some(Fill::Solid(color)) if color.alpha >= 0.999)
                        && quad.radii.is_zero()
                        && axis_aligned_positive(state.transform)
                        && covers.len() < CAPACITY
                    {
                        covers.push(CoverCandidate { command, rect });
                    } else if quad_may_affect(quad, state.opacity) && uncertain.len() < CAPACITY {
                        uncertain.push(UncertainCandidate { command, rect });
                    }
                }
            }
            PaintCmd::Text(text) => {
                if let Some(rect) = visible_rect(state.transform, state.clip, text.rect)
                    && state.opacity > 0.001
                    && text.color.alpha > 0.001
                    && uncertain.len() < CAPACITY
                {
                    uncertain.push(UncertainCandidate {
                        command: u32::try_from(command).unwrap_or(u32::MAX),
                        rect,
                    });
                }
            }
            PaintCmd::Icon(icon) => {
                if let Some(rect) = visible_rect(state.transform, state.clip, icon.rect)
                    && state.opacity > 0.001
                    && icon.color.alpha > 0.001
                    && uncertain.len() < CAPACITY
                {
                    uncertain.push(UncertainCandidate {
                        command: u32::try_from(command).unwrap_or(u32::MAX),
                        rect,
                    });
                }
            }
            PaintCmd::Wire(wire) => {
                let rect = UiRect::new(
                    wire.from.x.min(wire.c1.x).min(wire.c2.x).min(wire.to.x),
                    wire.from.y.min(wire.c1.y).min(wire.c2.y).min(wire.to.y),
                    wire.from.x.max(wire.c1.x).max(wire.c2.x).max(wire.to.x)
                        - wire.from.x.min(wire.c1.x).min(wire.c2.x).min(wire.to.x),
                    wire.from.y.max(wire.c1.y).max(wire.c2.y).max(wire.to.y)
                        - wire.from.y.min(wire.c1.y).min(wire.c2.y).min(wire.to.y),
                );
                if let Some(rect) = visible_rect(state.transform, state.clip, rect)
                    && state.opacity > 0.001
                    && wire.width > 0.0
                    && wire.color.alpha > 0.001
                    && uncertain.len() < CAPACITY
                {
                    uncertain.push(UncertainCandidate {
                        command: u32::try_from(command).unwrap_or(u32::MAX),
                        rect,
                    });
                }
            }
        }
    }

    pending
        .into_iter()
        .map(|mut item| {
            let (coverage, covered_by, coverage_uncertain_by) =
                coverage_state(item.visible, &covers, &uncertain, item.evidence.command);
            item.evidence.coverage = coverage;
            item.evidence.covered_by = covered_by;
            item.evidence.coverage_uncertain_by = coverage_uncertain_by;
            item.evidence
        })
        .collect()
}

#[derive(Clone, Copy)]
struct CoverCandidate {
    command: u32,
    rect: UiRect,
}

#[derive(Clone, Copy)]
struct UncertainCandidate {
    command: u32,
    rect: UiRect,
}

fn visible_rect(transform: Transform2D, clip: Option<UiRect>, rect: UiRect) -> Option<UiRect> {
    let transformed = transform.apply_rect(&rect);
    clip.map_or(Some(transformed), |clip| clip.intersection(&transformed))
}

fn axis_aligned_positive(transform: Transform2D) -> bool {
    transform.b.abs() <= 0.001
        && transform.c.abs() <= 0.001
        && transform.a > 0.0
        && transform.d > 0.0
}

fn surface_may_affect(opacity: f32, opaque: bool, rectangular: bool, axis_aligned: bool) -> bool {
    opacity > 0.001 && (!opaque || opacity < 0.999 || !rectangular || !axis_aligned)
}

fn quad_may_affect(quad: &livspeil_ui_core::Quad, opacity: f32) -> bool {
    let fill = matches!(quad.fill, Some(Fill::Solid(color)) if color.alpha > 0.001)
        || matches!(quad.fill, Some(Fill::LinearGradient { from, to, .. }) if from.alpha > 0.001 || to.alpha > 0.001);
    let border = quad
        .border
        .is_some_and(|border| border.width > 0.0 && border.color.alpha > 0.001);
    let shadow = quad.shadow.is_some();
    let material = quad.material.is_some();
    opacity > 0.001 && (fill || border || shadow || material)
}

fn coverage_state(
    bounds: Option<UiRect>,
    covers: &[CoverCandidate],
    uncertain: &[UncertainCandidate],
    command: u32,
) -> (CoverageState, Option<u32>, Option<u32>) {
    let Some(bounds) = bounds.filter(|bounds| bounds.width > 0.0 && bounds.height > 0.0) else {
        return (CoverageState::Uncovered, None, None);
    };
    let relevant: Vec<_> = covers
        .iter()
        .copied()
        .filter(|cover| cover.command > command && cover.rect.intersects(&bounds))
        .collect();
    let relevant_uncertain: Vec<_> = uncertain
        .iter()
        .copied()
        .filter(|candidate| candidate.command > command && candidate.rect.intersects(&bounds))
        .collect();
    if relevant.is_empty() && relevant_uncertain.is_empty() {
        return (CoverageState::Uncovered, None, None);
    }

    let mut xs = Vec::with_capacity((relevant.len() + relevant_uncertain.len()) * 2 + 2);
    let mut ys = Vec::with_capacity((relevant.len() + relevant_uncertain.len()) * 2 + 2);
    xs.extend([bounds.x, bounds.right()]);
    ys.extend([bounds.y, bounds.bottom()]);
    for cover in &relevant {
        if let Some(intersection) = cover.rect.intersection(&bounds) {
            xs.extend([intersection.x, intersection.right()]);
            ys.extend([intersection.y, intersection.bottom()]);
        }
    }
    for candidate in &relevant_uncertain {
        if let Some(intersection) = candidate.rect.intersection(&bounds) {
            xs.extend([intersection.x, intersection.right()]);
            ys.extend([intersection.y, intersection.bottom()]);
        }
    }
    xs.sort_by(f32::total_cmp);
    ys.sort_by(f32::total_cmp);
    xs.dedup_by(|a, b| (*a - *b).abs() < 0.001);
    ys.dedup_by(|a, b| (*a - *b).abs() < 0.001);

    let mut any = false;
    let mut complete = true;
    let mut unresolved = false;
    for x in xs.windows(2) {
        for y in ys.windows(2) {
            if x[1] - x[0] <= 0.0 || y[1] - y[0] <= 0.0 {
                continue;
            }
            let point = Point::new((x[0] + x[1]) * 0.5, (y[0] + y[1]) * 0.5);
            if relevant.iter().any(|cover| cover.rect.contains(point)) {
                any = true;
            } else {
                complete = false;
                if relevant_uncertain
                    .iter()
                    .any(|candidate| candidate.rect.contains(point))
                {
                    unresolved = true;
                }
            }
        }
    }
    let state = if complete {
        CoverageState::FullyCovered
    } else if unresolved {
        CoverageState::Unknown
    } else if any {
        CoverageState::PartiallyCovered
    } else {
        CoverageState::Uncovered
    };
    let covered_by = relevant.first().map(|candidate| candidate.command);
    let uncertain_by = unresolved
        .then(|| {
            relevant_uncertain
                .first()
                .map(|candidate| candidate.command)
        })
        .flatten();
    (state, covered_by, uncertain_by)
}

fn damage_state(bounds: Option<UiRect>, damage: &Damage) -> DamageState {
    match damage {
        Damage::Full => DamageState::Full,
        Damage::Rects(rects) if rects.is_empty() => DamageState::Unchanged,
        Damage::Rects(rects) => {
            if bounds.is_some_and(|bounds| rects.iter().any(|rect| rect.intersects(&bounds))) {
                DamageState::Intersected
            } else {
                DamageState::Unchanged
            }
        }
    }
}

fn physical_damage_attribution(
    bounds: Option<UiRect>,
    physical_damage: Option<&[(i32, i32, u32, u32)]>,
    scale: f32,
    physical_size: (u32, u32),
) -> (DamageState, Vec<u32>) {
    let Some(physical_damage) = physical_damage else {
        return (DamageState::Full, Vec::new());
    };
    if physical_damage.is_empty() {
        return (DamageState::Unchanged, Vec::new());
    }
    let Some(bounds) = bounds.and_then(|bounds| physical_rect(bounds, scale, physical_size)) else {
        return (DamageState::Unchanged, Vec::new());
    };
    let indices = physical_damage
        .iter()
        .take(PHYSICAL_DAMAGE_CAPACITY)
        .enumerate()
        .filter(|(_, damage)| physical_intersects(bounds, **damage))
        .filter_map(|(index, _)| u32::try_from(index).ok())
        .collect::<Vec<_>>();
    if indices.is_empty() {
        (DamageState::Unchanged, indices)
    } else {
        (DamageState::Intersected, indices)
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn physical_rect(rect: UiRect, scale: f32, size: (u32, u32)) -> Option<(i32, i32, u32, u32)> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let max_x = size.0.min(i32::MAX as u32) as f32;
    let max_y = size.1.min(i32::MAX as u32) as f32;
    let x1 = (rect.x * scale).floor().clamp(0.0, max_x) as i32;
    let y1 = (rect.y * scale).floor().clamp(0.0, max_y) as i32;
    let x2 = ((rect.x + rect.width) * scale).ceil().clamp(0.0, max_x) as i32;
    let y2 = ((rect.y + rect.height) * scale).ceil().clamp(0.0, max_y) as i32;
    (x2 > x1 && y2 > y1).then_some((x1, y1, (x2 - x1) as u32, (y2 - y1) as u32))
}

fn physical_intersects(a: (i32, i32, u32, u32), b: (i32, i32, u32, u32)) -> bool {
    let ar = i64::from(a.0) + i64::from(a.2);
    let ab = i64::from(a.1) + i64::from(a.3);
    let br = i64::from(b.0) + i64::from(b.2);
    let bb = i64::from(b.1) + i64::from(b.3);
    i64::from(a.0) < br && i64::from(b.0) < ar && i64::from(a.1) < bb && i64::from(b.1) < ab
}

/// Convert the bounded logical damage record into frozen debugger geometry.
#[must_use]
pub(crate) fn trace_damage_rects(damage: &Damage) -> Vec<TraceRect> {
    match damage {
        Damage::Full => Vec::new(),
        Damage::Rects(rects) => rects.iter().take(64).copied().map(trace_rect).collect(),
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) fn scale_per_mille(scale: f32) -> u32 {
    if !scale.is_finite() || scale <= 0.0 {
        return 0;
    }
    (scale * 1000.0).round().min(u32::MAX as f32) as u32
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn scaled_i32(value: f32) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    (value * 1000.0)
        .round()
        .clamp(i32::MIN as f32, i32::MAX as f32) as i32
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn scaled_u32(value: f32) -> u32 {
    if !value.is_finite() || value <= 0.0 {
        return 0;
    }
    (value * 1000.0).round().min(u32::MAX as f32) as u32
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn opacity_per_mille(opacity: f32) -> u16 {
    if !opacity.is_finite() || opacity <= 0.0 {
        return 0;
    }
    (opacity.clamp(0.0, 1.0) * 1000.0).round() as u16
}

fn trace_rect(rect: UiRect) -> TraceRect {
    TraceRect {
        x: scaled_i32(rect.x),
        y: scaled_i32(rect.y),
        width: scaled_u32(rect.width),
        height: scaled_u32(rect.height),
    }
}

fn trace_transform(transform: Transform2D) -> TraceTransform {
    TraceTransform {
        a: scaled_i32(transform.a),
        b: scaled_i32(transform.b),
        c: scaled_i32(transform.c),
        d: scaled_i32(transform.d),
        e: scaled_i32(transform.e),
        f: scaled_i32(transform.f),
    }
}

/// Human-readable state for the forensic trace.
pub(crate) fn state_name(state: WindowState) -> &'static str {
    match state {
        WindowState::Floating => "floating",
        WindowState::Tiled => "tiled",
        WindowState::Filled { .. } => "filled",
        WindowState::Fullscreen { .. } => "fullscreen",
    }
}

/// Export the immutable debugger facts as a stable, human-readable report.
///
/// The report is intentionally line-oriented so it remains useful when
/// pasted into an issue or recovered from a session log. It contains only
/// value snapshots and applies the export caps again at this boundary.
#[must_use]
pub(crate) fn export_snapshot_text(snapshot: &Snapshot, ui: &UiInspection) -> String {
    let mut out = String::with_capacity(16 * 1024);
    let _ = writeln!(out, "livspeil-debug schema=livspeil.debug.v1");
    let _ = writeln!(
        out,
        "output={:.3},{:.3} {:.3}x{:.3} workspace={}/{} clients={} focus={:?}",
        snapshot.output.x,
        snapshot.output.y,
        snapshot.output.width,
        snapshot.output.height,
        snapshot.shown_workspace + 1,
        snapshot.workspace_count.max(1),
        snapshot.client_count,
        snapshot.focused,
    );
    let _ = writeln!(
        out,
        "layers={}",
        snapshot.layers.len().min(EXPORT_ITEM_CAPACITY)
    );
    for layer in snapshot.layers.iter().take(EXPORT_ITEM_CAPACITY) {
        let _ = writeln!(
            out,
            "layer z={} kind={} target={:?} rect={} opacity={:.3} visible={} hit_test={} health={} label={}",
            layer.z,
            layer_kind_name(layer.kind),
            layer.target,
            format_desk_rect(layer.rect),
            layer.opacity,
            layer.visible,
            layer.hit_testable,
            health_name(layer.health),
            export_text(&layer.label),
        );
    }
    let _ = writeln!(
        out,
        "surfaces={}",
        snapshot.surfaces.len().min(EXPORT_ITEM_CAPACITY)
    );
    for surface in snapshot.surfaces.iter().take(EXPORT_ITEM_CAPACITY) {
        let _ = writeln!(
            out,
            "surface id={:?} target={:?} client={:?} rect={} state={} workspace={} focused={} app={} title={}",
            surface.id,
            surface.target,
            surface.client,
            format_desk_rect(surface.rect),
            state_name(surface.state),
            surface.workspace,
            surface.focused,
            export_text(&surface.app_id),
            export_text(&surface.title),
        );
    }
    let _ = writeln!(
        out,
        "overlays={}",
        snapshot.overlays.len().min(EXPORT_ITEM_CAPACITY)
    );
    for overlay in snapshot.overlays.iter().take(EXPORT_ITEM_CAPACITY) {
        let _ = writeln!(
            out,
            "overlay target={:?} layer={:?} rect={} hit_test={}",
            overlay.target,
            overlay.layer,
            format_desk_rect(overlay.rect),
            overlay.hit_testable,
        );
    }
    let _ = writeln!(out, "events={}", snapshot.events.len().min(EVENT_CAPACITY));
    for event in snapshot.events.iter().take(EVENT_CAPACITY) {
        let _ = writeln!(
            out,
            "event seq={} elapsed_ms={} category={} severity={} target={:?} message={}",
            event.sequence,
            event.elapsed_ms,
            category_name(event.category),
            severity_name(event.severity),
            event.target,
            export_text(&event.message),
        );
    }
    if let Some(host) = &snapshot.host {
        let _ = writeln!(
            out,
            "host backend={} attached={} windows={}/{}/{} imported={} refused={} scanout_refused={} sync_blocked={} resident_bytes={} peak_bytes={}",
            export_text(&host.backend),
            host.attached,
            host.known_windows,
            host.waiting_windows,
            host.showing_windows,
            host.imported_buffers,
            host.import_refused_buffers,
            host.scanout_refused_buffers,
            host.sync_blocked_buffers,
            host.resident_texture_bytes,
            host.peak_resident_texture_bytes,
        );
        if let Some(damage) = &host.last_damage {
            let _ = writeln!(out, "damage {}", format_damage_text(damage));
        }
        for scene in host.scene.iter().take(EXPORT_ITEM_CAPACITY) {
            let _ = writeln!(
                out,
                "scene host_id={} command={} opacity_per_mille={} bounds={} clip={:?} damage={} physical_damage={} physical_rects={:?} coverage={} covered_by={:?} coverage_uncertain_by={:?}",
                scene.host_id,
                scene.command,
                scene.opacity_per_mille,
                format_trace_rect_text(scene.bounds),
                scene.clip,
                damage_state_name(scene.damage),
                damage_state_name(scene.physical_damage),
                scene.physical_damage_rects,
                coverage_name(scene.coverage),
                scene.covered_by,
                scene.coverage_uncertain_by,
            );
        }
    } else {
        let _ = writeln!(out, "host=waiting");
    }
    let _ = writeln!(
        out,
        "ui root={:?} nodes={} truncated={} focus={:?} focus_visible={} pointer={:?} hit_path={:?} frame_nodes={} painted={} culled={}",
        ui.root,
        ui.nodes.len(),
        ui.truncated,
        ui.focus,
        ui.focus_visible,
        ui.pointer,
        ui.hit_path,
        ui.frame.nodes,
        ui.frame.paint.painted,
        ui.frame.paint.culled,
    );
    for node in ui.nodes.iter().take(EXPORT_ITEM_CAPACITY) {
        let _ = writeln!(
            out,
            "ui_node id={:?} parent={:?} depth={} kind={:?} label={} bounds={:?} visual_bounds={:?} opacity={:.3} hit_test={} focused={} hovered={} pressed={} children={}/{} role={:?}",
            node.id,
            node.parent,
            node.depth,
            node.kind,
            export_text(&node.label),
            node.bounds,
            node.visual_bounds,
            node.opacity,
            node.hit_test,
            node.focused,
            node.hovered,
            node.pressed,
            node.children.len(),
            node.child_count,
            node.semantics.as_ref().and_then(|semantics| semantics.role),
        );
    }
    out
}

/// Export the same detached facts as versioned JSON for automated issue
/// fixtures and regression comparison. Floating-point values that are not
/// finite are represented as `null`, never as invalid JSON.
#[must_use]
pub(crate) fn export_snapshot_json(snapshot: &Snapshot, ui: &UiInspection) -> String {
    let value = json!({
        "schema": "livspeil.debug.v1",
        "system": {
            "output": desk_rect_value(snapshot.output),
            "shown_workspace": snapshot.shown_workspace,
            "workspace_count": snapshot.workspace_count,
            "client_count": snapshot.client_count,
            "focused": snapshot.focused.map(|id| format!("{id:?}")),
            "layers": snapshot.layers.iter().take(EXPORT_ITEM_CAPACITY).map(layer_value).collect::<Vec<_>>(),
            "surfaces": snapshot.surfaces.iter().take(EXPORT_ITEM_CAPACITY).map(surface_value).collect::<Vec<_>>(),
            "overlays": snapshot.overlays.iter().take(EXPORT_ITEM_CAPACITY).map(overlay_value).collect::<Vec<_>>(),
            "events": snapshot.events.iter().take(EVENT_CAPACITY).map(event_value).collect::<Vec<_>>(),
            "host": snapshot.host.as_ref().map(host_value),
        },
        "ui": ui_value(ui),
    });
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| {
        "{\"schema\":\"livspeil.debug.v1\",\"error\":\"serialization\"}".to_owned()
    })
}

fn layer_value(layer: &Layer) -> Value {
    json!({
        "target": layer.target.map(target_value),
        "kind": layer_kind_name(layer.kind),
        "label": export_text(&layer.label),
        "detail": export_text(&layer.detail),
        "rect": desk_rect_value(layer.rect),
        "z": layer.z,
        "opacity": finite_f32(layer.opacity),
        "visible": layer.visible,
        "hit_testable": layer.hit_testable,
        "health": health_name(layer.health),
    })
}

fn surface_value(surface: &Surface) -> Value {
    json!({
        "target": target_value(surface.target),
        "id": format!("{:?}", surface.id),
        "client": format!("{:?}", surface.client),
        "app_id": export_text(&surface.app_id),
        "title": export_text(&surface.title),
        "rect": desk_rect_value(surface.rect),
        "state": state_name(surface.state),
        "workspace": surface.workspace,
        "focused": surface.focused,
    })
}

fn overlay_value(overlay: &ExternalOverlay) -> Value {
    json!({
        "target": target_value(overlay.target),
        "layer": format!("{:?}", overlay.layer),
        "rect": desk_rect_value(overlay.rect),
        "hit_testable": overlay.hit_testable,
    })
}

fn event_value(event: &Event) -> Value {
    json!({
        "sequence": event.sequence,
        "elapsed_ms": event.elapsed_ms,
        "category": category_name(event.category),
        "severity": severity_name(event.severity),
        "target": event.target.map(target_value),
        "message": export_text(&event.message),
    })
}

fn host_value(host: &HostSnapshot) -> Value {
    json!({
        "backend": export_text(&host.backend),
        "attached": host.attached,
        "capture_scene_evidence": host.capture_scene_evidence,
        "capture_pixel_samples": host.capture_pixel_samples,
        "known_windows": host.known_windows,
        "waiting_windows": host.waiting_windows,
        "showing_windows": host.showing_windows,
        "imported_buffers": host.imported_buffers,
        "import_refused_buffers": host.import_refused_buffers,
        "scanout_refused_buffers": host.scanout_refused_buffers,
        "sync_blocked_buffers": host.sync_blocked_buffers,
        "held_scanout_buffers": host.held_scanout_buffers,
        "gpu_timing_supported": host.gpu_timing_supported,
        "gpu_compositions": host.gpu_compositions,
        "shm_compositions": host.shm_compositions,
        "composition_failures": host.composition_failures,
        "withheld_crop": host.withheld_crop,
        "withheld_size": host.withheld_size,
        "withheld_import": host.withheld_import,
        "resident_texture_bytes": host.resident_texture_bytes,
        "peak_resident_texture_bytes": host.peak_resident_texture_bytes,
        "last_damage": host.last_damage.as_ref().map(damage_value),
        "scene": host.scene.iter().take(EXPORT_ITEM_CAPACITY).map(scene_value).collect::<Vec<_>>(),
        "presentation_attached": host.presentation_attached,
        "output_frames_submitted": host.output_frames_submitted,
        "output_frames_shown": host.output_frames_shown,
        "output_frames_pending": host.output_frames_pending,
        "output_frames_discarded": host.output_frames_discarded,
        "output_direct_scanouts": host.output_direct_scanouts,
        "output_missed_vblanks": host.output_missed_vblanks,
        "surfaces": host.surfaces.iter().take(EXPORT_ITEM_CAPACITY).map(surface_evidence_value).collect::<Vec<_>>(),
    })
}

fn damage_value(damage: &DamageSnapshot) -> Value {
    json!({
        "frame": damage.frame,
        "full": damage.full,
        "logical_rects": damage
            .logical_rects
            .iter()
            .map(|rect| trace_rect_value(*rect))
            .collect::<Vec<_>>(),
        "physical_rects": damage.rects.iter().map(|rect| json!([rect.0, rect.1, rect.2, rect.3])).collect::<Vec<_>>(),
        "scale_per_mille": damage.scale_per_mille,
        "physical_size": [damage.physical_size.0, damage.physical_size.1],
    })
}

fn scene_value(scene: &SceneEvidence) -> Value {
    json!({
        "host_id": scene.host_id,
        "command": scene.command,
        "opacity_per_mille": scene.opacity_per_mille,
        "transform": trace_transform_value(scene.transform),
        "bounds": trace_rect_value(scene.bounds),
        "clip": scene.clip.map(trace_rect_value),
        "damage": damage_state_name(scene.damage),
        "physical_damage": damage_state_name(scene.physical_damage),
        "physical_damage_rects": scene.physical_damage_rects,
        "coverage": coverage_name(scene.coverage),
        "covered_by": scene.covered_by,
        "coverage_uncertain_by": scene.coverage_uncertain_by,
    })
}

fn surface_evidence_value(evidence: &SurfaceEvidence) -> Value {
    json!({
        "target": target_value(evidence.target),
        "host_id": evidence.host_id,
        "source": source_name(evidence.source),
        "generation": evidence.generation,
        "logical_size": evidence.logical_size.map(|size| json!([size.0, size.1])),
        "rendered_size": evidence.rendered_size.map(|size| json!([size.0, size.1])),
        "crop": evidence.crop.map(|crop| json!([crop.0, crop.1, crop.2, crop.3])),
        "opaque": evidence.opaque,
        "pending": evidence.pending,
        "showing": evidence.showing,
        "texture": evidence.texture,
        "health": health_name(evidence.health),
        "parts": evidence.parts.iter().take(EXPORT_ITEM_CAPACITY).map(part_value).collect::<Vec<_>>(),
    })
}

fn part_value(part: &PartEvidence) -> Value {
    json!({
        "id": part.id,
        "offset": [part.offset.0, part.offset.1],
        "source": source_name(part.source),
        "logical_size": [part.logical_size.0, part.logical_size.1],
        "crop": [part.crop.0, part.crop.1, part.crop.2, part.crop.3],
        "opaque": part.opaque,
        "changed": part.changed.map(|changed| json!([changed.0, changed.1, changed.2, changed.3])),
        "uv": part.uv.map(uv_value),
        "alpha_visible_per_mille": part.alpha_visible_per_mille,
        "sampled_pixels": part.sampled_pixels,
    })
}

fn ui_value(ui: &UiInspection) -> Value {
    json!({
        "root": ui.root.map(|id| id.0),
        "truncated": ui.truncated,
        "focus": ui.focus.map(|id| id.0),
        "focus_visible": ui.focus_visible,
        "pointer": ui.pointer.map(|point| json!([finite_f32(point.x), finite_f32(point.y)])),
        "hit_path": ui.hit_path.iter().map(|id| id.0).collect::<Vec<_>>(),
        "frame": {
            "views_rendered": ui.frame.views_rendered,
            "layout": ui.frame.layout,
            "nodes": ui.frame.nodes,
            "reconciled": ui.frame.reconciled,
            "animating": ui.frame.animating,
            "painted": ui.frame.paint.painted,
            "culled": ui.frame.paint.culled,
        },
        "nodes": ui.nodes.iter().take(EXPORT_ITEM_CAPACITY).map(ui_node_value).collect::<Vec<_>>(),
    })
}

fn ui_node_value(node: &livspeil_ui_core::UiNodeSnapshot) -> Value {
    let semantics = node.semantics.as_ref().map(|semantics| {
        json!({
            "role": semantics.role.map(|role| format!("{role:?}")),
            "label": semantics.label.as_deref().map(export_text),
            "description": semantics.description.as_deref().map(export_text),
            "value": semantics.value.as_ref().map(semantic_value),
            "checked": semantics.checked.map(|checked| format!("{checked:?}")),
            "expanded": semantics.expanded,
            "selected": semantics.selected,
            "disabled": semantics.disabled,
            "hidden": semantics.hidden,
            "actions": semantics.actions.iter().map(|action| format!("{action:?}")).collect::<Vec<_>>(),
        })
    });
    let layer = node.layer.map(|layer| {
        json!({
            "id": layer.id,
            "transform": ui_transform_value(layer.transform),
            "opacity": finite_f32(layer.opacity),
            "frame": layer.frame.map(ui_rect_value),
        })
    });
    json!({
        "id": node.id.0,
        "parent": node.parent.map(|id| id.0),
        "depth": node.depth,
        "children": node.children.iter().map(|id| id.0).collect::<Vec<_>>(),
        "child_count": node.child_count,
        "children_truncated": node.children_truncated,
        "label": export_text(&node.label),
        "kind": ui_kind_name(node.kind),
        "text": node.text.as_deref().map(export_text),
        "icon": node.icon.as_deref().map(export_text),
        "bounds": ui_rect_value(node.bounds),
        "visual_bounds": node.visual_bounds.map(ui_rect_value),
        "transform": ui_transform_value(node.transform),
        "opacity": finite_f32(node.opacity),
        "clip": node.clip,
        "hit_test": node.hit_test,
        "hovered": node.hovered,
        "pressed": node.pressed,
        "focused": node.focused,
        "focusable": node.focusable,
        "focus_scope": node.focus_scope,
        "cull": node.cull,
        "handlers": {
            "pointer": node.handlers.pointer,
            "click": node.handlers.click,
            "drag": node.handlers.drag,
            "key": node.handlers.key,
            "text": node.handlers.text,
            "ime": node.handlers.ime,
            "grab": node.handlers.grab,
            "actions": node.handlers.actions,
        },
        "surface": node.surface.map(|surface| surface.0),
        "semantics": semantics,
        "layer": layer,
    })
}

fn semantic_value(value: &UiSemanticValue) -> Value {
    match value {
        UiSemanticValue::Text(text) => json!({"kind": "text", "value": export_text(text)}),
        UiSemanticValue::Number {
            value,
            min,
            max,
            step,
        } => json!({
            "kind": "number",
            "value": finite_f64(*value),
            "min": min.map(finite_f64),
            "max": max.map(finite_f64),
            "step": step.map(finite_f64),
        }),
    }
}

fn target_value(target: Target) -> Value {
    match target {
        Target::Surface(id) => json!({"kind": "surface", "id": format!("{id:?}")}),
        Target::Overlay { client, key } => {
            json!({"kind": "overlay", "client": format!("{client:?}"), "key": key})
        }
    }
}

fn desk_rect_value(rect: Rect) -> Value {
    json!({
        "x": finite_f32(rect.x),
        "y": finite_f32(rect.y),
        "width": finite_f32(rect.width),
        "height": finite_f32(rect.height),
    })
}

fn ui_rect_value(rect: UiRect) -> Value {
    json!({
        "x": finite_f32(rect.x),
        "y": finite_f32(rect.y),
        "width": finite_f32(rect.width),
        "height": finite_f32(rect.height),
    })
}

fn trace_rect_value(rect: TraceRect) -> Value {
    json!({
        "x_thousandths": rect.x,
        "y_thousandths": rect.y,
        "width_thousandths": rect.width,
        "height_thousandths": rect.height,
    })
}

fn trace_transform_value(transform: TraceTransform) -> Value {
    json!({
        "a_thousandths": transform.a,
        "b_thousandths": transform.b,
        "c_thousandths": transform.c,
        "d_thousandths": transform.d,
        "e_thousandths": transform.e,
        "f_thousandths": transform.f,
    })
}

fn ui_transform_value(transform: livspeil_ui_layout::Transform2D) -> Value {
    json!({
        "a": finite_f32(transform.a),
        "b": finite_f32(transform.b),
        "c": finite_f32(transform.c),
        "d": finite_f32(transform.d),
        "e": finite_f32(transform.e),
        "f": finite_f32(transform.f),
    })
}

fn uv_value(uv: UvRect) -> Value {
    json!({"left": uv.left, "top": uv.top, "right": uv.right, "bottom": uv.bottom})
}

fn finite_f32(value: f32) -> Value {
    if value.is_finite() {
        json!(value)
    } else {
        Value::Null
    }
}

fn finite_f64(value: f64) -> Value {
    if value.is_finite() {
        json!(value)
    } else {
        Value::Null
    }
}

fn export_text(value: &str) -> String {
    if value.len() <= EXPORT_TEXT_CAPACITY {
        return value.to_owned();
    }
    let budget = EXPORT_TEXT_CAPACITY.saturating_sub('…'.len_utf8());
    let mut end = 0;
    for (index, character) in value.char_indices() {
        if index + character.len_utf8() > budget {
            break;
        }
        end = index + character.len_utf8();
    }
    let mut bounded = value[..end].to_owned();
    bounded.push('…');
    bounded
}

fn format_desk_rect(rect: Rect) -> String {
    format!(
        "{:.3},{:.3} {:.3}×{:.3}",
        rect.x, rect.y, rect.width, rect.height
    )
}

fn format_trace_rect_text(rect: TraceRect) -> String {
    format!(
        "{:.3},{:.3} {:.3}×{:.3}",
        rect.x as f32 / 1000.0,
        rect.y as f32 / 1000.0,
        rect.width as f32 / 1000.0,
        rect.height as f32 / 1000.0,
    )
}

fn format_damage_text(damage: &DamageSnapshot) -> String {
    if damage.full {
        format!(
            "full frame={} scale={} output={}x{}",
            damage.frame, damage.scale_per_mille, damage.physical_size.0, damage.physical_size.1
        )
    } else {
        format!(
            "logical_rects={} physical_rects={} frame={} scale={}",
            damage.logical_rects.len(),
            damage.rects.len(),
            damage.frame,
            damage.scale_per_mille
        )
    }
}

fn category_name(category: Category) -> &'static str {
    match category {
        Category::Desktop => "desktop",
        Category::Protocol => "protocol",
        Category::Composition => "composition",
        Category::Input => "input",
        Category::Presentation => "presentation",
    }
}

fn severity_name(severity: Severity) -> &'static str {
    match severity {
        Severity::Info => "info",
        Severity::Trace => "trace",
        Severity::Warn => "warn",
        Severity::Error => "error",
    }
}

fn layer_kind_name(kind: LayerKind) -> &'static str {
    match kind {
        LayerKind::Output => "output",
        LayerKind::Workspace => "workspace",
        LayerKind::Window => "window",
        LayerKind::Overlay => "overlay",
        LayerKind::Ui => "ui",
    }
}

fn health_name(health: Health) -> &'static str {
    match health {
        Health::Healthy => "healthy",
        Health::Waiting => "waiting",
        Health::Warning => "warning",
        Health::Error => "error",
    }
}

fn source_name(source: SourceKind) -> &'static str {
    match source {
        SourceKind::Unknown => "unknown",
        SourceKind::SharedMemory => "shared-memory",
        SourceKind::DmaBuf => "dma-buf",
        SourceKind::Composed => "composed",
    }
}

fn damage_state_name(state: DamageState) -> &'static str {
    match state {
        DamageState::Full => "full",
        DamageState::Intersected => "intersected",
        DamageState::Unchanged => "unchanged",
    }
}

fn coverage_name(coverage: CoverageState) -> &'static str {
    match coverage {
        CoverageState::Uncovered => "uncovered",
        CoverageState::Unknown => "unknown",
        CoverageState::PartiallyCovered => "partially-covered",
        CoverageState::FullyCovered => "fully-covered",
    }
}

fn ui_kind_name(kind: UiNodeKind) -> &'static str {
    match kind {
        UiNodeKind::Div => "div",
        UiNodeKind::Text => "text",
        UiNodeKind::Icon => "icon",
        UiNodeKind::View => "view",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::Blank;
    use crate::live::Live;
    use livspeil_desk::{Launch, Rect};

    #[test]
    fn event_log_is_bounded_and_sequences_are_monotonic() {
        let mut log = EventLog::new();
        for i in 0..(EVENT_CAPACITY + 3) {
            log.push(
                Category::Desktop,
                Severity::Trace,
                None,
                format!("event {i}"),
            );
        }
        assert_eq!(log.len(), EVENT_CAPACITY);
        let events = log.snapshot();
        assert_eq!(events.first().map(|event| event.sequence), Some(3));
        assert_eq!(events.last().map(|event| event.sequence), Some(258));
        assert!(
            events
                .windows(2)
                .all(|pair| pair[0].sequence < pair[1].sequence)
        );
    }

    #[test]
    fn snapshot_exposes_the_same_stack_live_draws() {
        let mut live = Live::new(Rect::new(0.0, 0.0, 800.0, 600.0));
        live.launch(Launch::User, Box::new(Blank::new("Firefox")))
            .expect("window");
        let snapshot = live.debug_snapshot();
        let surface = snapshot.surfaces.first().expect("surface snapshot");
        assert_eq!(surface.title, "Firefox");
        assert!(
            snapshot
                .layers
                .iter()
                .any(|layer| layer.target == Some(surface.target))
        );
        assert_eq!(snapshot.workspace_count, 1);
    }

    #[test]
    fn scene_trace_reports_effective_state_and_damage_attribution() {
        use livspeil_ui_core::{ElementId, PaintCmd, SurfaceId, SurfaceRun};
        use livspeil_ui_layout::{Corners, Rect as UiRect, Vec2};
        use livspeil_ui_theme::Color;

        let scene = Scene {
            commands: vec![
                PaintCmd::PushTransform(Transform2D::translate(Vec2::new(5.0, 7.0))),
                PaintCmd::PushOpacity(0.5),
                PaintCmd::PushClip {
                    rect: UiRect::new(0.0, 0.0, 100.0, 100.0),
                    radii: Corners::default(),
                },
                PaintCmd::Surface(SurfaceRun {
                    element: ElementId::ROOT,
                    rect: UiRect::new(10.0, 12.0, 30.0, 20.0),
                    radii: Corners::default(),
                    surface: SurfaceId(9),
                    placeholder: Color::TRANSPARENT,
                }),
                PaintCmd::PopClip,
                PaintCmd::PopOpacity,
                PaintCmd::PopTransform,
            ],
        };
        let damage = Damage::Rects(vec![UiRect::new(14.0, 18.0, 2.0, 2.0)]);

        let evidence = trace_scene(&scene, &damage);
        let evidence = evidence.first().expect("surface evidence");
        assert_eq!(evidence.host_id, 9);
        assert_eq!(evidence.opacity_per_mille, 500);
        assert_eq!(evidence.bounds.x, 15_000);
        assert_eq!(evidence.bounds.y, 19_000);
        assert_eq!(evidence.bounds.width, 30_000);
        assert_eq!(evidence.bounds.height, 20_000);
        assert_eq!(evidence.transform.e, 5_000);
        assert_eq!(evidence.transform.f, 7_000);
        assert_eq!(evidence.damage, DamageState::Intersected);
    }

    #[test]
    fn scene_trace_reports_opaque_coverage_and_physical_damage() {
        use livspeil_ui_core::{ElementId, PaintCmd, Quad, SurfaceId, SurfaceRun};
        use livspeil_ui_layout::{Corners, Rect as UiRect};
        use livspeil_ui_theme::Color;

        let scene = Scene {
            commands: vec![
                PaintCmd::Surface(SurfaceRun {
                    element: ElementId::ROOT,
                    rect: UiRect::new(0.0, 0.0, 10.0, 10.0),
                    radii: Corners::default(),
                    surface: SurfaceId(9),
                    placeholder: Color::TRANSPARENT,
                }),
                PaintCmd::Quad(Quad {
                    element: ElementId::ROOT,
                    rect: UiRect::new(0.0, 0.0, 10.0, 10.0),
                    radii: Corners::default(),
                    fill: Some(livspeil_ui_core::Fill::Solid(Color::BLACK)),
                    border: None,
                    shadow: None,
                    material: None,
                }),
            ],
        };
        let damage = Damage::Rects(vec![UiRect::new(0.0, 0.0, 2.0, 2.0)]);
        let physical = [(0, 0, 2, 2)];
        let opaque = |host_id| (host_id == 9).then_some(true);

        let evidence =
            trace_scene_with_output(&scene, &damage, Some(&physical), 1.0, (100, 100), &opaque);
        let evidence = evidence.first().expect("surface evidence");
        assert_eq!(evidence.coverage, CoverageState::FullyCovered);
        assert_eq!(evidence.covered_by, Some(1));
        assert_eq!(evidence.physical_damage, DamageState::Intersected);
        assert_eq!(evidence.physical_damage_rects, vec![0]);

        let mut partial = scene.clone();
        let PaintCmd::Quad(quad) = &mut partial.commands[1] else {
            panic!("coverage command");
        };
        quad.rect.width = 5.0;
        let evidence =
            trace_scene_with_output(&partial, &damage, Some(&physical), 1.0, (100, 100), &opaque);
        assert_eq!(
            evidence.first().expect("surface evidence").coverage,
            CoverageState::PartiallyCovered
        );

        let mut rounded = scene;
        let PaintCmd::Quad(quad) = &mut rounded.commands[1] else {
            panic!("coverage command");
        };
        quad.radii = Corners::all(2.0);
        let evidence =
            trace_scene_with_output(&rounded, &damage, Some(&physical), 1.0, (100, 100), &opaque);
        let evidence = evidence.first().expect("surface evidence");
        assert_eq!(evidence.coverage, CoverageState::Unknown);
        assert_eq!(evidence.covered_by, None);
        assert_eq!(evidence.coverage_uncertain_by, Some(1));

        let offset_uncertain = Scene {
            commands: vec![
                PaintCmd::Surface(SurfaceRun {
                    element: ElementId::ROOT,
                    rect: UiRect::new(0.0, 0.0, 10.0, 10.0),
                    radii: Corners::default(),
                    surface: SurfaceId(9),
                    placeholder: Color::TRANSPARENT,
                }),
                PaintCmd::Quad(Quad {
                    element: ElementId::ROOT,
                    rect: UiRect::new(2.0, 2.0, 2.0, 2.0),
                    radii: Corners::all(0.5),
                    fill: Some(livspeil_ui_core::Fill::Solid(Color::BLACK)),
                    border: None,
                    shadow: None,
                    material: None,
                }),
            ],
        };
        let evidence = trace_scene_with_output(
            &offset_uncertain,
            &Damage::Full,
            Some(&physical),
            1.0,
            (100, 100),
            &opaque,
        );
        let evidence = evidence.first().expect("offset uncertain evidence");
        assert_eq!(evidence.coverage, CoverageState::Unknown);
        assert_eq!(evidence.coverage_uncertain_by, Some(1));
    }

    #[test]
    fn scene_trace_is_bounded_by_the_layer_capacity() {
        use livspeil_ui_core::{ElementId, PaintCmd, SurfaceId, SurfaceRun};
        use livspeil_ui_layout::{Corners, Rect as UiRect};
        use livspeil_ui_theme::Color;

        let commands = (0..(LAYER_CAPACITY + 32))
            .map(|id| {
                PaintCmd::Surface(SurfaceRun {
                    element: ElementId::ROOT,
                    rect: UiRect::new(0.0, 0.0, 10.0, 10.0),
                    radii: Corners::default(),
                    surface: SurfaceId(u64::try_from(id).unwrap_or(u64::MAX)),
                    placeholder: Color::TRANSPARENT,
                })
            })
            .collect();
        let scene = Scene { commands };

        assert_eq!(trace_scene(&scene, &Damage::Full).len(), LAYER_CAPACITY);
    }

    #[test]
    fn debugger_exports_are_versioned_and_include_both_snapshots() {
        let live = Live::new(Rect::new(0.0, 0.0, 800.0, 600.0));
        let snapshot = live.debug_snapshot();
        let ui = UiInspection::default();
        let json = export_snapshot_json(&snapshot, &ui);
        let value: serde_json::Value = serde_json::from_str(&json).expect("valid debug JSON");
        assert_eq!(value["schema"], "livspeil.debug.v1");
        assert!(value["system"].is_object());
        assert!(value["ui"].is_object());
        assert!(export_snapshot_text(&snapshot, &ui).contains("schema=livspeil.debug.v1"));
    }

    #[test]
    fn debugger_export_fixtures_cover_reported_visibility_classes() {
        let popup = fixture_snapshot(
            FixtureSurface {
                source: SourceKind::SharedMemory,
                opaque: Some(false),
                logical_size: (288, 218),
                rendered_size: (288, 218),
                crop: (0, 0, 288, 218),
                alpha_visible_per_mille: 0,
            },
            scene_fixture(
                TraceRect {
                    x: 36_000,
                    y: 40_000,
                    width: 288_000,
                    height: 218_000,
                },
                TraceTransform {
                    a: 1_000,
                    b: 0,
                    c: 0,
                    d: 1_000,
                    e: 36_000,
                    f: 40_000,
                },
                DamageState::Intersected,
                DamageState::Intersected,
                CoverageState::Uncovered,
            ),
            None,
        );
        assert_fixture(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/debug-scenarios/invisible-firefox-popup.json"
            )),
            popup,
        );

        let flicker = fixture_snapshot(
            FixtureSurface {
                source: SourceKind::DmaBuf,
                opaque: Some(true),
                logical_size: (800, 600),
                rendered_size: (800, 600),
                crop: (0, 0, 800, 600),
                alpha_visible_per_mille: 1_000,
            },
            scene_fixture(
                TraceRect {
                    x: 24_000,
                    y: 18_000,
                    width: 800_000,
                    height: 600_000,
                },
                TraceTransform {
                    a: 1_000,
                    b: 0,
                    c: 0,
                    d: 1_000,
                    e: 24_000,
                    f: 18_000,
                },
                DamageState::Intersected,
                DamageState::Intersected,
                CoverageState::Uncovered,
            ),
            Some(Event {
                sequence: 7,
                elapsed_ms: 120,
                category: Category::Input,
                severity: Severity::Info,
                target: None,
                message: "focus changed before resize".to_owned(),
            }),
        );
        assert_fixture(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/debug-scenarios/focus-resize-flicker.json"
            )),
            flicker,
        );

        let fullscreen = fixture_snapshot(
            FixtureSurface {
                source: SourceKind::DmaBuf,
                opaque: Some(true),
                logical_size: (1920, 1080),
                rendered_size: (1920, 1080),
                crop: (0, 0, 1920, 1080),
                alpha_visible_per_mille: 1_000,
            },
            scene_fixture(
                TraceRect {
                    x: 0,
                    y: 0,
                    width: 1_920_000,
                    height: 1_080_000,
                },
                TraceTransform {
                    a: 1_000,
                    b: 0,
                    c: 0,
                    d: 1_000,
                    e: 0,
                    f: 0,
                },
                DamageState::Full,
                DamageState::Full,
                CoverageState::Uncovered,
            ),
            None,
        );
        assert_fixture(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/debug-scenarios/fullscreen-crop.json"
            )),
            fullscreen,
        );
    }

    struct FixtureSurface {
        source: SourceKind,
        opaque: Option<bool>,
        logical_size: (u32, u32),
        rendered_size: (u32, u32),
        crop: (u32, u32, u32, u32),
        alpha_visible_per_mille: u16,
    }

    fn fixture_snapshot(
        surface: FixtureSurface,
        scene: SceneEvidence,
        event: Option<Event>,
    ) -> Snapshot {
        let mut fixture_live = Live::new(Rect::new(0.0, 0.0, 800.0, 600.0));
        fixture_live
            .launch(Launch::User, Box::new(Blank::new("fixture")))
            .expect("fixture client");
        let surface_id = fixture_live
            .desktop()
            .stack()
            .next()
            .map(|surface| surface.id())
            .expect("fixture surface");
        let target = Target::Surface(surface_id);
        let event = event.map(|mut event| {
            event.target = Some(target);
            event
        });
        let host = HostSnapshot {
            attached: true,
            backend: "fixture".to_owned(),
            last_damage: Some(DamageSnapshot {
                frame: 12,
                full: false,
                logical_rects: vec![TraceRect {
                    x: 0,
                    y: 0,
                    width: 100_000,
                    height: 100_000,
                }],
                rects: vec![(0, 0, 100, 100)],
                scale_per_mille: 1_000,
                physical_size: (1920, 1080),
            }),
            scene: vec![scene],
            presentation_attached: true,
            output_frames_pending: 0,
            output_frames_discarded: 0,
            surfaces: vec![SurfaceEvidence {
                target,
                host_id: 9,
                source: surface.source,
                generation: Some(12),
                logical_size: Some(surface.logical_size),
                rendered_size: Some(surface.rendered_size),
                crop: Some(surface.crop),
                opaque: surface.opaque,
                pending: false,
                showing: true,
                texture: true,
                health: Health::Healthy,
                parts: vec![PartEvidence {
                    id: 1,
                    offset: (0, 0),
                    source: surface.source,
                    logical_size: surface.logical_size,
                    crop: surface.crop,
                    opaque: surface.opaque.unwrap_or(false),
                    changed: None,
                    uv: Some(UvRect {
                        left: 0,
                        top: 0,
                        right: 1_000,
                        bottom: 1_000,
                    }),
                    alpha_visible_per_mille: Some(surface.alpha_visible_per_mille),
                    sampled_pixels: 16,
                }],
            }],
            ..HostSnapshot::default()
        };
        Snapshot {
            events: event.into_iter().collect(),
            host: Some(host),
            ..Snapshot::default()
        }
    }

    fn scene_fixture(
        bounds: TraceRect,
        transform: TraceTransform,
        damage: DamageState,
        physical_damage: DamageState,
        coverage: CoverageState,
    ) -> SceneEvidence {
        SceneEvidence {
            host_id: 9,
            command: 4,
            opacity_per_mille: 1_000,
            transform,
            bounds,
            clip: None,
            damage,
            physical_damage,
            physical_damage_rects: if matches!(physical_damage, DamageState::Full) {
                Vec::new()
            } else {
                vec![0]
            },
            coverage,
            covered_by: None,
            coverage_uncertain_by: None,
        }
    }

    fn assert_fixture(fixture: &str, snapshot: Snapshot) {
        let fixture: serde_json::Value = serde_json::from_str(fixture).expect("fixture JSON");
        let exported: serde_json::Value =
            serde_json::from_str(&export_snapshot_json(&snapshot, &UiInspection::default()))
                .expect("export JSON");
        let scenario = fixture["scenario"].as_str().unwrap_or("unknown");
        for assertion in fixture["assertions"].as_array().expect("assertions") {
            let path = assertion["path"].as_str().expect("assertion path");
            let expected = &assertion["equals"];
            let actual = exported.pointer(path).unwrap_or_else(|| {
                panic!("{scenario}: missing export path {path}");
            });
            assert_eq!(actual, expected, "{scenario}: {path}");
        }
    }

    #[test]
    fn visual_only_overlays_are_not_marked_as_input_targets() {
        let mut live = Live::new(Rect::new(0.0, 0.0, 800.0, 600.0));
        let client = live
            .launch(Launch::Background, Box::new(Blank::new("IME")))
            .expect("client");
        live.set_layer_overlay(
            client,
            1,
            Rect::new(10.0, 20.0, 80.0, 40.0),
            OverlayLayer::InputMethod,
        );
        let snapshot = live.debug_snapshot();
        assert!(!snapshot.overlays[0].hit_testable);
        assert_eq!(
            snapshot.layers.last().map(|layer| layer.kind),
            Some(LayerKind::Ui)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn host_diagnostics_are_copied_into_the_snapshot() {
        use std::cell::RefCell;
        use std::rc::Rc;

        let mut live = Live::new(Rect::new(0.0, 0.0, 800.0, 600.0));
        let diagnostics = Rc::new(RefCell::new(HostSnapshot {
            backend: "test-host".to_owned(),
            attached: true,
            known_windows: 2,
            ..HostSnapshot::default()
        }));
        live.attach_host_diagnostics(diagnostics);
        let snapshot = live.debug_snapshot();
        let host = snapshot.host.expect("host snapshot");
        assert_eq!(host.backend, "test-host");
        assert_eq!(host.known_windows, 2);
        assert!(host.attached);
        assert!(!host.capture_pixel_samples);

        live.set_debug_capture(true);
        assert!(
            live.debug_snapshot()
                .host
                .expect("host snapshot")
                .capture_scene_evidence
        );
        assert!(
            live.debug_snapshot()
                .host
                .expect("host snapshot")
                .capture_pixel_samples
        );
        live.set_debug_capture(false);
        assert!(
            !live
                .debug_snapshot()
                .host
                .expect("host snapshot")
                .capture_scene_evidence
        );
        assert!(
            !live
                .debug_snapshot()
                .host
                .expect("host snapshot")
                .capture_pixel_samples
        );
    }
}
