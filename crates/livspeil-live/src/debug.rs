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
use std::time::Instant;

use livspeil_desk::{ClientId, Desktop, Rect, SurfaceId, WindowState};

use crate::live::{Overlay, OverlayLayer};

/// The maximum number of causal events retained for the visual debugger.
///
/// This is intentionally a hard bound.  A broken client must not be able to
/// turn a diagnostic surface into an unbounded allocation or log amplifier.
pub(crate) const EVENT_CAPACITY: usize = 256;

/// The maximum number of layer rows exposed in one snapshot.
pub(crate) const LAYER_CAPACITY: usize = 512;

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
    pub(crate) alpha_visible_per_mille: Option<u16>,
    pub(crate) sampled_pixels: u32,
}

/// Host-side evidence for one Live surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SurfaceEvidence {
    pub(crate) target: Target,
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
    pub(crate) rects: Vec<(i32, i32, u32, u32)>,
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

/// Human-readable state for the forensic trace.
pub(crate) fn state_name(state: WindowState) -> &'static str {
    match state {
        WindowState::Floating => "floating",
        WindowState::Tiled => "tiled",
        WindowState::Filled { .. } => "filled",
        WindowState::Fullscreen { .. } => "fullscreen",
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

        live.set_debug_capture_pixels(true);
        assert!(
            live.debug_snapshot()
                .host
                .expect("host snapshot")
                .capture_pixel_samples
        );
        live.set_debug_capture_pixels(false);
        assert!(
            !live
                .debug_snapshot()
                .host
                .expect("host snapshot")
                .capture_pixel_samples
        );
    }
}
