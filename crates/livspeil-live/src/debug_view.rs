// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The first production debugger surface: a forensic trace of the current
//! scene, layer stack and causal event history.  It is deliberately a view
//! over [`debug::Snapshot`], not a second compositor.  The same snapshot can
//! later feed a docked control room or a UI-tree inspector.

use livspeil_desk::Rect as DeskRect;
use livspeil_ui_core::{
    Element, Model, Render, UiInspection, UiNodeSnapshot, ViewContext, div, text,
};
use livspeil_ui_layout::Rect;
use livspeil_ui_theme::{Color, Theme};
use livspeil_ui_widgets::Button;

use crate::debug::{
    CoverageState, DamageSnapshot, DamageState, Event, Health, HostSnapshot, Layer, LayerKind,
    Panel, PartEvidence, SceneEvidence, Severity, Snapshot, SourceKind, SurfaceEvidence, Target,
    TraceRect, TraceTransform, UvRect, export_snapshot_json, export_snapshot_text,
};
use crate::live::Live;

/// The default Live key for opening or closing the debugger.
pub(crate) const TOGGLE_ACTION: &str = "debug.toggle";
/// The default Live key for switching to the UI inspector tab.
pub(crate) const UI_ACTION: &str = "debug.ui";
/// The default Live key for switching back to the system trace tab.
pub(crate) const SYSTEM_ACTION: &str = "debug.system";

const HEADER: f32 = 48.0;
const OUTER: f32 = 12.0;
const GAP: f32 = 8.0;
const EVENTS: f32 = 156.0;
const TRACE: f32 = 350.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExportFormat {
    Json,
    Text,
}

/// The retained state of the debugger itself.
pub(crate) struct DebuggerView {
    live: Model<Live>,
    open: bool,
    panel: Panel,
    selected: Option<Target>,
    /// A frozen copy is explicit and bounded: freezing never holds a live
    /// model borrow or a GPU/client object.
    frozen: Option<Snapshot>,
    /// The ui-core counterpart of `frozen`, captured only when the UI panel
    /// is frozen so normal system tracing does not traverse the UI tree.
    frozen_ui: Option<UiInspection>,
}

impl std::fmt::Debug for DebuggerView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DebuggerView")
            .field("open", &self.open)
            .field("panel", &self.panel)
            .field("selected", &self.selected)
            .field("frozen", &self.frozen.is_some())
            .field("frozen_ui", &self.frozen_ui.is_some())
            .finish_non_exhaustive()
    }
}

impl DebuggerView {
    pub(crate) fn new(live: Model<Live>) -> Self {
        DebuggerView {
            live,
            open: false,
            panel: Panel::System,
            selected: None,
            frozen: None,
            frozen_ui: None,
        }
    }

    pub(crate) fn toggle(&mut self, cx: &mut ViewContext<'_, Self>) {
        self.open = !self.open;
        self.live
            .update(cx, |live, _| live.set_debug_capture(self.open));
        if !self.open {
            self.frozen = None;
            self.frozen_ui = None;
        }
        cx.notify();
    }

    pub(crate) fn set_panel(&mut self, panel: Panel, cx: &mut ViewContext<'_, Self>) {
        self.panel = panel;
        cx.notify();
    }

    pub(crate) fn show_panel(&mut self, panel: Panel, cx: &mut ViewContext<'_, Self>) {
        self.open = true;
        self.panel = panel;
        self.live.update(cx, |live, _| live.set_debug_capture(true));
        cx.notify();
    }

    pub(crate) fn freeze(&mut self, cx: &mut ViewContext<'_, Self>) {
        if self.frozen.is_some() {
            self.frozen = None;
            self.frozen_ui = None;
        } else {
            self.frozen = Some(self.live.read(cx).debug_snapshot());
            self.frozen_ui = Some(cx.ui_inspection());
        }
        cx.notify();
    }

    fn copy_snapshot(&mut self, format: ExportFormat, cx: &mut ViewContext<'_, Self>) {
        let snapshot = self
            .frozen
            .clone()
            .unwrap_or_else(|| self.live.read(cx).debug_snapshot());
        let ui = self.frozen_ui.clone().unwrap_or_else(|| cx.ui_inspection());
        let exported = match format {
            ExportFormat::Json => export_snapshot_json(&snapshot, &ui),
            ExportFormat::Text => export_snapshot_text(&snapshot, &ui),
        };
        cx.set_clipboard_text(exported);
    }
}

impl Render for DebuggerView {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let viewport = cx.viewport();
        let theme = cx.theme().clone();
        if !self.open || viewport.width <= 1.0 || viewport.height <= 1.0 {
            return div()
                .key("debugger-disabled")
                .name("debugger")
                .hit_test(false);
        }

        let snapshot = self
            .frozen
            .clone()
            .unwrap_or_else(|| self.live.read(cx).debug_snapshot());
        let ui_inspection = if self.panel == Panel::Ui {
            self.frozen_ui.clone().unwrap_or_else(|| cx.ui_inspection())
        } else {
            UiInspection::default()
        };
        let selected = selected_layer(&snapshot, self.selected);
        let view = cx.view();
        let full = Rect::new(0.0, 0.0, viewport.width, viewport.height);
        let panel = if self.panel == Panel::Ui {
            ui_inspector(&snapshot, full, &theme, ui_inspection)
        } else {
            forensic_trace(
                &snapshot,
                full,
                selected,
                &theme,
                view,
                self.frozen.is_some(),
            )
        };
        div()
            .key("debugger")
            .name("debugger")
            .absolute(full)
            .hit_test(false)
            .child(backdrop(&theme, full))
            .child(header(
                &theme,
                view,
                self.panel,
                self.frozen.is_some(),
                full.width,
            ))
            .child(panel)
    }
}

fn color(hex: (u8, u8, u8), alpha: f32) -> Color {
    Color::srgb(
        f32::from(hex.0) / 255.0,
        f32::from(hex.1) / 255.0,
        f32::from(hex.2) / 255.0,
        alpha.clamp(0.0, 1.0),
    )
}

fn backdrop(theme: &Theme, full: Rect) -> Element {
    div()
        .key("backdrop")
        .absolute(full)
        .bg(theme.colors().surface[0].with_alpha(0.72))
        .hit_test(false)
}

fn header(
    theme: &Theme,
    view: livspeil_ui_core::View<DebuggerView>,
    panel: Panel,
    frozen: bool,
    width: f32,
) -> Element {
    let c = theme.colors();
    let mut tabs = div().flex_row().items_center().gap(4.0);
    for (name, tab) in [("SYSTEM TRACE", Panel::System), ("UI INSPECTOR", Panel::Ui)] {
        let selected = panel == tab;
        let tab_view = view;
        let tab_button = div()
            .key(format!("debug-tab-{name}"))
            .h(28.0)
            .px(10.0)
            .items_center()
            .justify_center()
            .rounded(5.0)
            .bg(if selected {
                c.row_highlight
            } else {
                Color::TRANSPARENT
            })
            .border(
                1.0,
                if selected {
                    c.edge_focused
                } else {
                    Color::TRANSPARENT
                },
            )
            .on_click(move |_, cx| {
                tab_view.update(cx, |debugger, cx| debugger.set_panel(tab, cx));
            })
            .child(
                text(name)
                    .font_size(10.0)
                    .font_weight(if selected { 650.0 } else { 500.0 })
                    .text_color(if selected {
                        c.text_primary
                    } else {
                        c.text_tertiary
                    })
                    .hit_test(false),
            );
        tabs = tabs.child(tab_button);
    }
    let view_for_freeze = view;
    let freeze = Button::new(if frozen { "Resume" } else { "Freeze" })
        .ghost()
        .on_click(move |_, cx| {
            view_for_freeze.update(cx, |debugger, cx| debugger.freeze(cx));
        })
        .render(theme);
    let view_for_json = view;
    let copy_json = Button::new("JSON")
        .ghost()
        .on_click(move |_, cx| {
            view_for_json.update(cx, |debugger, cx| {
                debugger.copy_snapshot(ExportFormat::Json, cx);
            });
        })
        .render(theme);
    let view_for_text = view;
    let copy_text = Button::new("TXT")
        .ghost()
        .on_click(move |_, cx| {
            view_for_text.update(cx, |debugger, cx| {
                debugger.copy_snapshot(ExportFormat::Text, cx);
            });
        })
        .render(theme);
    div()
        .key("debug-header")
        .name("debugger-header")
        .absolute(Rect::new(0.0, 0.0, width, HEADER))
        .px(14.0)
        .flex_row()
        .items_center()
        .gap(18.0)
        .bg(c.surface[1].with_alpha(0.98))
        .border(1.0, c.edge_unfocused)
        .child(
            div()
                .flex_col()
                .gap(2.0)
                .w(210.0)
                .child(
                    text("LIVSPEIL / FORENSIC TRACE")
                        .font_size(11.0)
                        .font_weight(650.0)
                        .text_color(c.text_primary)
                        .hit_test(false),
                )
                .child(
                    text("bounded runtime diagnostics")
                        .font_size(9.0)
                        .text_color(c.text_tertiary)
                        .hit_test(false),
                ),
        )
        .child(tabs)
        .child(div().grow())
        .child(copy_json)
        .child(copy_text)
        .child(freeze)
        .child(
            text("Super/Alt+Shift+D · close")
                .font_size(9.0)
                .text_color(c.text_tertiary)
                .hit_test(false),
        )
}

fn selected_layer(snapshot: &Snapshot, selected: Option<Target>) -> Option<&Layer> {
    selected
        .and_then(|target| {
            snapshot
                .layers
                .iter()
                .find(|layer| layer.target == Some(target))
        })
        .or_else(|| {
            snapshot
                .layers
                .iter()
                .rev()
                .find(|layer| layer.target.is_some())
        })
}

fn panel_shell(
    key: &str,
    title: &str,
    subtitle: &str,
    rect: Rect,
    theme: &Theme,
    body: Element,
) -> Element {
    let c = theme.colors();
    div()
        .key(key)
        .name(format!("debug-panel:{title}"))
        .absolute(rect)
        .flex_col()
        .rounded(7.0)
        .bg(c.surface[1].with_alpha(0.97))
        .border(1.0, c.edge_unfocused)
        .child(
            div()
                .key("panel-header")
                .h(38.0)
                .px(12.0)
                .flex_row()
                .items_center()
                .gap(9.0)
                .border(1.0, c.edge_unfocused)
                .child(
                    text(title)
                        .font_size(10.0)
                        .font_weight(650.0)
                        .text_color(c.text_primary)
                        .hit_test(false),
                )
                .child(
                    text(subtitle)
                        .font_size(9.0)
                        .text_color(c.text_tertiary)
                        .hit_test(false),
                ),
        )
        .child(body)
}

fn forensic_trace(
    snapshot: &Snapshot,
    full: Rect,
    selected: Option<&Layer>,
    theme: &Theme,
    view: livspeil_ui_core::View<DebuggerView>,
    frozen: bool,
) -> Element {
    let width = full.width;
    let height = full.height;
    let narrow = width < 900.0;
    let trace_width = if narrow { width - 2.0 * OUTER } else { TRACE };
    let scene_x = if narrow {
        OUTER
    } else {
        OUTER + trace_width + GAP
    };
    let scene_width = if narrow {
        width - 2.0 * OUTER
    } else {
        width - scene_x - OUTER
    };
    let trace_y = HEADER + OUTER;
    let trace_height = if narrow {
        210.0
    } else {
        height - trace_y - OUTER
    };
    let scene_y = if narrow {
        trace_y + trace_height + GAP
    } else {
        trace_y
    };
    let event_height = EVENTS.min((height - scene_y - OUTER - GAP).max(80.0));
    let scene_height = if narrow {
        (height - scene_y - event_height - OUTER - GAP).max(180.0)
    } else {
        height - scene_y - event_height - OUTER - GAP
    };
    let selected_target = selected.and_then(|layer| layer.target);
    let trace = trace_panel(
        snapshot,
        selected,
        Rect::new(OUTER, trace_y, trace_width, trace_height),
        theme,
        view,
        frozen,
    );
    let scene = scene_panel(
        snapshot,
        selected_target,
        Rect::new(scene_x, scene_y, scene_width, scene_height),
        theme,
        view,
    );
    let events = events_panel(
        snapshot,
        Rect::new(
            scene_x,
            scene_y + scene_height + GAP,
            scene_width,
            event_height,
        ),
        theme,
    );
    div()
        .key("debug-content")
        .absolute(Rect::new(0.0, HEADER, width, (height - HEADER).max(1.0)))
        .hit_test(false)
        .child(trace)
        .child(scene)
        .child(events)
}

fn trace_panel(
    snapshot: &Snapshot,
    selected: Option<&Layer>,
    rect: Rect,
    theme: &Theme,
    view: livspeil_ui_core::View<DebuggerView>,
    frozen: bool,
) -> Element {
    let c = theme.colors();
    let mut body = div().grow().flex_col().clip().p(10.0).gap(9.0);
    let (title, detail, health) = selected.map_or(
        (
            "No target selected",
            "Select a layer to inspect",
            Health::Waiting,
        ),
        |layer| (&*layer.label, &*layer.detail, layer.health),
    );
    body = body.child(
        div()
            .key("selected-summary")
            .flex_col()
            .gap(4.0)
            .child(
                text(title)
                    .font_size(14.0)
                    .font_weight(650.0)
                    .text_color(c.text_primary),
            )
            .child(text(detail).font_size(9.0).text_color(c.text_secondary))
            .child(status_badge(health, theme)),
    );
    body = body.child(section_label("CAUSAL TRACE", theme));
    for (index, (label, sub, status)) in trace_steps(snapshot, selected).into_iter().enumerate() {
        body = body.child(trace_step(index, label, sub, status, theme));
    }
    body = body.child(section_label("HOST BOUNDARY", theme));
    body = body.child(host_summary(snapshot, selected, theme));
    body = body.child(section_label("SELECTED GEOMETRY", theme));
    if let Some(layer) = selected {
        body = body.child(detail_grid(layer, theme));
    } else {
        body = body.child(
            text("No visual target has been selected.")
                .font_size(10.0)
                .text_color(c.text_tertiary),
        );
    }
    body = body.child(section_label("LAYER STACK", theme));
    let selected_target = selected.and_then(|layer| layer.target);
    for layer in snapshot.layers.iter().rev().take(5) {
        body = body.child(layer_row(layer, selected_target, theme, view));
    }
    body = body.child(section_label("CAPTURE POLICY", theme));
    body = body.child(
        text(if frozen {
            "Snapshot frozen. No client or GPU resource is retained."
        } else {
            "Live snapshot. Pixel probes are opt-in and sampled, never full-frame."
        })
        .font_size(9.0)
        .text_color(c.text_tertiary),
    );
    panel_shell(
        "trace-panel",
        "Selected surface / evidence",
        &format!(
            "{} layers · {} events",
            snapshot.layers.len(),
            snapshot.events.len()
        ),
        rect,
        theme,
        body,
    )
}

fn trace_steps(
    snapshot: &Snapshot,
    selected: Option<&Layer>,
) -> Vec<(&'static str, String, Health)> {
    let host = snapshot.host.as_ref();
    let Some(layer) = selected else {
        return vec![
            (
                "target selection",
                "waiting for a layer".to_owned(),
                Health::Waiting,
            ),
            (
                "scene placement",
                "not inspected".to_owned(),
                Health::Waiting,
            ),
            (
                "host telemetry",
                host.map_or_else(
                    || "adapter not attached".to_owned(),
                    |host| format!("{} · {} windows", host.backend, host.known_windows),
                ),
                host.map_or(Health::Waiting, |host| {
                    if host.attached {
                        Health::Healthy
                    } else {
                        Health::Waiting
                    }
                }),
            ),
            (
                "output presentation",
                "not inspected".to_owned(),
                Health::Waiting,
            ),
        ];
    };
    let overlay = layer.kind == LayerKind::Overlay;
    let evidence = layer
        .target
        .and_then(|target| host.and_then(|host| host_surface(host, target)));
    let (host_detail, host_health) = match (host, evidence) {
        (None, _) => (
            "host source adapter not attached".to_owned(),
            Health::Waiting,
        ),
        (Some(_), None) if overlay => (
            "overlay has no linked window source evidence".to_owned(),
            Health::Waiting,
        ),
        (Some(_), None) => (
            "surface is not linked to Floor evidence".to_owned(),
            Health::Waiting,
        ),
        (Some(_), Some(evidence)) => (
            format!(
                "{} · {}{}",
                source_name(evidence.source),
                evidence_state(evidence),
                evidence
                    .logical_size
                    .map_or(String::new(), |(width, height)| format!(
                        " · {}×{}",
                        width, height
                    ))
            ),
            evidence.health,
        ),
    };
    let (presentation_detail, presentation_health) = presentation_status(host);
    vec![
        (
            "Live scene",
            format!("{} · z-order {}", layer.label, layer.z),
            layer.health,
        ),
        (
            "Input region",
            if layer.hit_testable {
                "hit-testable target".to_owned()
            } else {
                "visual-only layer".to_owned()
            },
            if layer.hit_testable {
                Health::Healthy
            } else {
                Health::Waiting
            },
        ),
        (
            "Floor / source pixels",
            if overlay && host.is_none() {
                "overlay source adapter pending".to_owned()
            } else {
                host_detail
            },
            if overlay && host.is_none() {
                Health::Waiting
            } else {
                host_health
            },
        ),
        (
            "Output presentation",
            presentation_detail,
            presentation_health,
        ),
    ]
}

fn presentation_status(host: Option<&HostSnapshot>) -> (String, Health) {
    let Some(host) = host else {
        return (
            "host presentation adapter not attached".to_owned(),
            Health::Waiting,
        );
    };
    if !host.presentation_attached {
        return (
            "physical presentation adapter inactive in this host".to_owned(),
            Health::Waiting,
        );
    }
    (
        format!(
            "{} submitted · {} shown · {} pending · {} discarded · {} missed vblank · {}",
            host.output_frames_submitted,
            host.output_frames_shown,
            host.output_frames_pending,
            host.output_frames_discarded,
            host.output_missed_vblanks,
            host.last_damage
                .as_ref()
                .map_or("damage n/a".to_owned(), format_damage)
        ),
        if host.output_frames_pending > 0 {
            Health::Waiting
        } else if host.output_frames_discarded > 0 || host.output_missed_vblanks > 0 {
            Health::Warning
        } else {
            Health::Healthy
        },
    )
}

fn host_surface(host: &HostSnapshot, target: Target) -> Option<&SurfaceEvidence> {
    host.surfaces
        .iter()
        .find(|evidence| evidence.target == target)
}

fn source_name(source: SourceKind) -> &'static str {
    match source {
        SourceKind::Unknown => "unknown source",
        SourceKind::SharedMemory => "SHM texture",
        SourceKind::DmaBuf => "DMA-BUF",
        SourceKind::Composed => "composed tree",
    }
}

fn evidence_state(evidence: &SurfaceEvidence) -> &'static str {
    if evidence.pending {
        "frame pending"
    } else if evidence.showing {
        "showing"
    } else if evidence.texture {
        "texture resident"
    } else {
        "no host source"
    }
}

fn host_summary(snapshot: &Snapshot, selected: Option<&Layer>, theme: &Theme) -> Element {
    let c = theme.colors();
    let Some(host) = snapshot.host.as_ref() else {
        return text("No Floor/Pictures adapter is attached to this Live instance.")
            .font_size(9.0)
            .text_color(c.text_tertiary);
    };
    let selected_evidence = selected
        .and_then(|layer| layer.target)
        .and_then(|target| host_surface(host, target));
    let selected_scene = selected
        .and_then(|layer| layer.target)
        .and_then(|target| host_surface(host, target))
        .and_then(|surface| {
            host.scene
                .iter()
                .find(|scene| scene.host_id == surface.host_id)
        });
    let values = [
        (
            "adapter",
            format!(
                "{} · {}",
                host.backend,
                if host.attached {
                    "GPU attached"
                } else {
                    "waiting for GPU"
                }
            ),
        ),
        (
            "windows",
            format!(
                "{} known · {} waiting · {} showing",
                host.known_windows, host.waiting_windows, host.showing_windows
            ),
        ),
        (
            "buffers",
            format!(
                "{} imported · {} import-refused · {} sync-blocked · {} scanout-held",
                host.imported_buffers,
                host.import_refused_buffers,
                host.sync_blocked_buffers,
                host.held_scanout_buffers
            ),
        ),
        (
            "composition",
            format!(
                "GPU {} · SHM {} · failures {}",
                host.gpu_compositions, host.shm_compositions, host.composition_failures
            ),
        ),
        (
            "pixel probes",
            if host.capture_pixel_samples {
                "bounded SHM alpha sampling enabled".to_owned()
            } else {
                "disabled while debugger is closed".to_owned()
            },
        ),
        (
            "withheld",
            format!(
                "crop {} · size {} · import {}",
                host.withheld_crop, host.withheld_size, host.withheld_import
            ),
        ),
        (
            "resident",
            format!(
                "{} · peak {}",
                format_bytes(host.resident_texture_bytes),
                format_bytes(host.peak_resident_texture_bytes)
            ),
        ),
        (
            "output",
            if host.presentation_attached {
                format!(
                    "{} submitted · {} shown · {} direct scanout",
                    host.output_frames_submitted,
                    host.output_frames_shown,
                    host.output_direct_scanouts
                )
            } else {
                "physical presentation inactive".to_owned()
            },
        ),
        (
            "damage",
            host.last_damage
                .as_ref()
                .map_or("no session damage observed".to_owned(), format_damage),
        ),
        (
            "scene evidence",
            format!("{} external picture layers traced", host.scene.len()),
        ),
    ];
    let mut body = div().flex_col().gap(3.0);
    for (name, value) in values {
        body = body.child(
            div()
                .h(20.0)
                .px(7.0)
                .flex_row()
                .items_center()
                .bg(c.surface[2].with_alpha(0.30))
                .child(text(name).font_size(8.0).text_color(c.text_tertiary).grow())
                .child(text(value).font_size(8.0).text_color(c.text_secondary)),
        );
    }
    if let Some(evidence) = selected_evidence {
        let details = format_surface_evidence(evidence);
        body = body.child(
            text(format!("selected: {details}"))
                .font_size(8.0)
                .text_color(health_color(evidence.health, theme))
                .truncate(),
        );
    }
    if let Some(scene) = selected_scene {
        body = body.child(
            text(format!("scene: {}", format_scene_evidence(scene)))
                .font_size(8.0)
                .text_color(c.text_secondary)
                .truncate(),
        );
    }
    body
}

fn format_surface_evidence(evidence: &SurfaceEvidence) -> String {
    let size = match (evidence.logical_size, evidence.rendered_size) {
        (Some(logical), Some(rendered)) => format!("logical {logical:?} / rendered {rendered:?}"),
        (logical, rendered) => format!("logical {logical:?} / rendered {rendered:?}"),
    };
    let crop = evidence.crop.map_or_else(
        || "crop n/a".to_owned(),
        |(x, y, width, height)| format!("crop {x},{y} {width}×{height}"),
    );
    let parts = if evidence.parts.is_empty() {
        "parts n/a".to_owned()
    } else {
        let details = evidence
            .parts
            .iter()
            .take(3)
            .map(format_part_evidence)
            .collect::<Vec<_>>()
            .join(" | ");
        format!("{} parts · {details}", evidence.parts.len())
    };
    format!(
        "{} · gen {:?} · {size} · {crop} · opaque {:?} · {parts}",
        source_name(evidence.source),
        evidence.generation,
        evidence.opaque,
    )
}

fn format_part_evidence(part: &PartEvidence) -> String {
    let uv = part.uv.map_or_else(|| "uv n/a".to_owned(), format_uv);
    let alpha = part.alpha_visible_per_mille.map_or_else(
        || "alpha n/a".to_owned(),
        |visible| format!("alpha {visible}‰/{}", part.sampled_pixels),
    );
    format!("p{} {} {uv} {alpha}", part.id, source_name(part.source))
}

fn format_scene_evidence(scene: &SceneEvidence) -> String {
    let clip = scene
        .clip
        .map_or_else(|| "clip n/a".to_owned(), format_trace_rect);
    let damage = match scene.damage {
        DamageState::Full => "full",
        DamageState::Intersected => "intersected",
        DamageState::Unchanged => "unchanged",
    };
    let physical = match scene.physical_damage {
        DamageState::Full => "physical full",
        DamageState::Intersected => "physical intersected",
        DamageState::Unchanged => "physical unchanged",
    };
    let physical_rects = if scene.physical_damage_rects.is_empty() {
        "physical rects n/a".to_owned()
    } else {
        format!("physical rects {:?}", scene.physical_damage_rects)
    };
    let coverage = match scene.coverage {
        CoverageState::Uncovered => "uncovered",
        CoverageState::Unknown => "unknown coverage",
        CoverageState::PartiallyCovered => "partially covered",
        CoverageState::FullyCovered => "fully covered",
    };
    let covered_by = scene.covered_by.map_or_else(
        || "cover n/a".to_owned(),
        |command| format!("cover cmd {command}"),
    );
    let uncertain_by = scene.coverage_uncertain_by.map_or_else(
        || "uncertainty n/a".to_owned(),
        |command| format!("uncertain cmd {command}"),
    );
    format!(
        "cmd {} · opacity {}‰ · bounds {} · {} · {damage} · {physical} · {physical_rects} · {coverage} · {covered_by} · {uncertain_by} · {clip}",
        scene.command,
        scene.opacity_per_mille,
        format_trace_rect(scene.bounds),
        format_transform(scene.transform),
    )
}

fn format_uv(uv: UvRect) -> String {
    format!("uv {}‰,{}‰→{}‰,{}‰", uv.left, uv.top, uv.right, uv.bottom)
}

fn format_trace_rect(rect: TraceRect) -> String {
    format!(
        "{:.3},{:.3} {:.3}×{:.3}",
        fixed_i32(rect.x),
        fixed_i32(rect.y),
        fixed_u32(rect.width),
        fixed_u32(rect.height)
    )
}

#[allow(clippy::cast_precision_loss)]
fn fixed_i32(value: i32) -> f32 {
    value as f32 / 1000.0
}

#[allow(clippy::cast_precision_loss)]
fn fixed_u32(value: u32) -> f32 {
    value as f32 / 1000.0
}

fn format_transform(transform: TraceTransform) -> String {
    format!(
        "m[{:.3},{:.3};{:.3},{:.3}] + {:.3},{:.3}",
        fixed_i32(transform.a),
        fixed_i32(transform.c),
        fixed_i32(transform.b),
        fixed_i32(transform.d),
        fixed_i32(transform.e),
        fixed_i32(transform.f),
    )
}

fn format_damage(damage: &DamageSnapshot) -> String {
    if damage.full {
        format!(
            "full damage @{} · scale {:.3} · output {}×{}",
            damage.frame,
            damage.scale_per_mille as f32 / 1000.0,
            damage.physical_size.0,
            damage.physical_size.1
        )
    } else {
        format!(
            "logical {} · physical {} rects @{} · scale {:.3}",
            damage.logical_rects.len(),
            damage.rects.len(),
            damage.frame,
            damage.scale_per_mille as f32 / 1000.0
        )
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn trace_step(index: usize, label: &str, detail: String, health: Health, theme: &Theme) -> Element {
    let c = theme.colors();
    let tone = health_color(health, theme);
    div()
        .key(format!("trace-step-{index}"))
        .h(34.0)
        .flex_row()
        .items_center()
        .gap(8.0)
        .px(8.0)
        .rounded(5.0)
        .bg(c.surface[2].with_alpha(0.52))
        .child(div().size(7.0, 7.0).rounded(4.0).bg(tone).hit_test(false))
        .child(
            div()
                .flex_col()
                .gap(2.0)
                .grow()
                .child(
                    text(label)
                        .font_size(10.0)
                        .text_color(c.text_primary)
                        .hit_test(false),
                )
                .child(
                    text(detail)
                        .font_size(8.0)
                        .text_color(c.text_tertiary)
                        .truncate()
                        .hit_test(false),
                ),
        )
}

fn detail_grid(layer: &Layer, theme: &Theme) -> Element {
    let c = theme.colors();
    let values = [
        (
            "rect",
            format!(
                "{:.0},{:.0} · {:.0}×{:.0}",
                layer.rect.x, layer.rect.y, layer.rect.width, layer.rect.height
            ),
        ),
        ("opacity", format!("{:.3}", layer.opacity)),
        (
            "visibility",
            if layer.visible {
                "visible".to_owned()
            } else {
                "hidden".to_owned()
            },
        ),
        (
            "hit test",
            if layer.hit_testable {
                "enabled".to_owned()
            } else {
                "transparent".to_owned()
            },
        ),
    ];
    let mut grid = div().flex_col().gap(4.0);
    for (name, value) in values {
        grid = grid.child(
            div()
                .h(22.0)
                .px(8.0)
                .flex_row()
                .items_center()
                .bg(c.surface[2].with_alpha(0.34))
                .child(text(name).font_size(9.0).text_color(c.text_tertiary).grow())
                .child(text(value).font_size(9.0).text_color(c.text_primary)),
        );
    }
    grid
}

fn layer_row(
    layer: &Layer,
    selected: Option<Target>,
    theme: &Theme,
    view: livspeil_ui_core::View<DebuggerView>,
) -> Element {
    let c = theme.colors();
    let tone = layer_color(layer, theme);
    let active = layer.target.is_some() && layer.target == selected;
    let target = layer.target;
    let mut row = div()
        .key(format!("trace-layer-{}", layer.z))
        .h(25.0)
        .px(7.0)
        .flex_row()
        .items_center()
        .gap(7.0)
        .rounded(4.0)
        .bg(if active {
            c.row_highlight
        } else {
            c.surface[2].with_alpha(0.30)
        })
        .hit_test(target.is_some())
        .child(div().size(6.0, 6.0).rounded(3.0).bg(tone).hit_test(false))
        .child(
            text(layer.label.clone())
                .font_size(9.0)
                .text_color(if active {
                    c.text_primary
                } else {
                    c.text_secondary
                })
                .truncate()
                .grow(),
        )
        .child(
            text(format!("z{}", layer.z))
                .font_size(8.0)
                .text_color(c.text_tertiary),
        );
    if let Some(target) = target {
        row = row.on_click(move |_, cx| {
            view.update(cx, |debugger, cx| {
                debugger.selected = Some(target);
                cx.notify();
            });
        });
    }
    row
}

fn scene_panel(
    snapshot: &Snapshot,
    selected: Option<Target>,
    rect: Rect,
    theme: &Theme,
    view: livspeil_ui_core::View<DebuggerView>,
) -> Element {
    let c = theme.colors();
    let map = Rect::new(
        12.0,
        44.0,
        (rect.width - 24.0).max(40.0),
        (rect.height - 56.0).max(40.0),
    );
    let mut canvas = div()
        .key("scene-canvas")
        .absolute(map)
        .rounded(5.0)
        .bg(c.surface[0].with_alpha(0.92))
        .border(1.0, c.edge_unfocused)
        .hit_test(false);
    canvas = canvas.child(
        text(format!(
            "OUTPUT · {:.0}×{:.0} · workspace {}/{}",
            snapshot.output.width,
            snapshot.output.height,
            snapshot.shown_workspace + 1,
            snapshot.workspace_count.max(1)
        ))
        .absolute(Rect::new(8.0, 7.0, map.width - 16.0, 14.0))
        .font_size(8.0)
        .text_color(c.text_tertiary)
        .truncate()
        .hit_test(false),
    );
    let content = Rect::new(8.0, 28.0, map.width - 16.0, map.height - 36.0);
    for layer in snapshot.layers.iter().filter(|layer| {
        matches!(layer.kind, LayerKind::Window | LayerKind::Overlay) && layer.visible
    }) {
        let target = layer.target;
        let selected_here = target.is_some() && target == selected;
        let color = layer_color(layer, theme);
        let position = map_rect(layer.rect, snapshot.output, content);
        let layer_view = view;
        let mut item = div()
            .key(format!("scene-layer-{}", layer.z))
            .absolute(position)
            .rounded(4.0)
            .bg(color.with_alpha(if selected_here { 0.24 } else { 0.12 }))
            .border(if selected_here { 2.0 } else { 1.0 }, color)
            .hit_test(target.is_some())
            .child(
                text(layer.label.clone())
                    .absolute(Rect::new(6.0, 5.0, (position.width - 12.0).max(10.0), 13.0))
                    .font_size(9.0)
                    .text_color(if selected_here { c.text_primary } else { color })
                    .truncate()
                    .hit_test(false),
            );
        if let Some(target) = target {
            item = item.on_click(move |_, cx| {
                layer_view.update(cx, |debugger, cx| {
                    debugger.selected = Some(target);
                    cx.notify();
                });
            });
        }
        canvas = canvas.child(item);
    }
    let body = div().grow().hit_test(false).child(canvas);
    panel_shell(
        "scene-panel",
        "Spatial evidence",
        "click a layer to select it",
        rect,
        theme,
        body,
    )
}

fn map_rect(source: DeskRect, output: DeskRect, canvas: Rect) -> Rect {
    let sx = if output.width > 0.0 {
        canvas.width / output.width
    } else {
        1.0
    };
    let sy = if output.height > 0.0 {
        canvas.height / output.height
    } else {
        1.0
    };
    Rect::new(
        canvas.x + source.x * sx,
        canvas.y + source.y * sy,
        (source.width * sx).max(5.0),
        (source.height * sy).max(5.0),
    )
}

fn events_panel(snapshot: &Snapshot, rect: Rect, theme: &Theme) -> Element {
    let c = theme.colors();
    let mut list = div().grow().flex_col().clip().px(10.0).py(6.0).gap(3.0);
    for event in snapshot.events.iter().rev().take(6) {
        list = list.child(event_row(event, theme));
    }
    if snapshot.events.is_empty() {
        list = list.child(
            text("No retained events yet.")
                .font_size(9.0)
                .text_color(c.text_tertiary),
        );
    }
    panel_shell(
        "events-panel",
        "Causal events",
        &format!("{} retained · bounded ring", snapshot.events.len()),
        rect,
        theme,
        list,
    )
}

fn event_row(event: &Event, theme: &Theme) -> Element {
    let c = theme.colors();
    let tone = match event.severity {
        Severity::Info => c.accent,
        Severity::Trace => c.text_tertiary,
        Severity::Warn => c.warning,
        Severity::Error => c.danger,
    };
    div()
        .key(format!("event-{}", event.sequence))
        .h(20.0)
        .flex_row()
        .items_center()
        .gap(8.0)
        .child(
            text(format!("{:>6}ms", event.elapsed_ms))
                .font_size(8.0)
                .text_color(c.text_tertiary),
        )
        .child(div().size(6.0, 6.0).rounded(3.0).bg(tone).hit_test(false))
        .child(
            text(format!("{:?}", event.category))
                .font_size(8.0)
                .text_color(tone),
        )
        .child(
            text(event.message.clone())
                .font_size(9.0)
                .text_color(c.text_secondary)
                .truncate()
                .grow(),
        )
}

fn ui_inspector(
    snapshot: &Snapshot,
    full: Rect,
    theme: &Theme,
    inspection: UiInspection,
) -> Element {
    let c = theme.colors();
    let rect = Rect::new(
        OUTER,
        HEADER + OUTER,
        full.width - 2.0 * OUTER,
        full.height - HEADER - 2.0 * OUTER,
    );
    let mut tree = div().flex_col().gap(2.0);
    for (index, node) in inspection.nodes.iter().take(32).enumerate() {
        tree = tree.child(
            text(format!("{index:02}  {}", format_ui_node(node)))
                .font_size(8.0)
                .text_color(c.text_primary)
                .truncate(),
        );
    }
    if inspection.nodes.len() > 32 {
        tree = tree.child(
            text(format!(
                "… {} more nodes in bounded snapshot",
                inspection.nodes.len() - 32
            ))
            .font_size(8.0)
            .text_color(c.text_tertiary)
            .truncate(),
        );
    }
    let hit_path = if inspection.hit_path.is_empty() {
        "none".to_owned()
    } else {
        inspection
            .hit_path
            .iter()
            .map(|id| format!("{id:?}"))
            .collect::<Vec<_>>()
            .join(" → ")
    };
    let truncation = if inspection.truncated {
        " · bounded/truncated"
    } else {
        ""
    };
    let body = div()
        .grow()
        .flex_col()
        .p(12.0)
        .gap(8.0)
        .child(
            text("Read-only retained-tree snapshot; selection never mutates UI state.")
                .font_size(10.0)
                .text_color(c.text_secondary),
        )
        .child(
            text(format!(
                "{} captured / {} total-frame nodes{} · root {:?} · focus {:?}",
                inspection.nodes.len(),
                inspection.frame.nodes,
                truncation,
                inspection.root,
                inspection.focus,
            ))
            .font_size(9.0)
            .text_color(c.text_tertiary),
        )
        .child(
            text(format!(
                "painted {} · culled {} · views {} · reconciled {} · animating {} · pointer {:?}",
                inspection.frame.paint.painted,
                inspection.frame.paint.culled,
                inspection.frame.views_rendered,
                inspection.frame.reconciled,
                inspection.frame.animating,
                inspection.pointer,
            ))
            .font_size(9.0)
            .text_color(c.text_tertiary),
        )
        .child(
            text(format!(
                "hit path: {hit_path} · {} client layers · {} overlays · Live focus {:?}",
                snapshot.surfaces.len(),
                snapshot.overlays.len(),
                snapshot.focused
            ))
            .font_size(9.0)
            .text_color(c.text_tertiary),
        )
        .child(tree);
    panel_shell(
        "ui-panel",
        "UI Inspector",
        "core tree adapter",
        rect,
        theme,
        body,
    )
}

fn format_ui_node(node: &UiNodeSnapshot) -> String {
    let indent = "  ".repeat(node.depth.min(12));
    let role = node
        .semantics
        .as_ref()
        .and_then(|semantics| semantics.role)
        .map_or_else(|| "role n/a".to_owned(), |role| format!("role {role:?}"));
    let state = [
        node.focused.then_some("focus"),
        node.hovered.then_some("hover"),
        node.pressed.then_some("press"),
        (!node.hit_test).then_some("pass-through"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(",");
    let state = if state.is_empty() {
        "steady"
    } else {
        state.as_str()
    };
    let handlers = format!(
        "handlers p{} c{} k{} a{}",
        node.handlers.pointer,
        if node.handlers.click { 1 } else { 0 },
        node.handlers.key,
        node.handlers.actions,
    );
    format!(
        "{indent}{:?} {:?} {} · {} · {} · {} · {} · {}",
        node.kind,
        node.id,
        node.label,
        format_ui_rect(node.visual_bounds.or(Some(node.bounds))),
        role,
        state,
        handlers,
        node.opacity,
    )
}

fn format_ui_rect(rect: Option<Rect>) -> String {
    rect.map_or_else(
        || "bounds n/a".to_owned(),
        |rect| {
            format!(
                "{:.0},{:.0} {:.0}×{:.0}",
                rect.x, rect.y, rect.width, rect.height
            )
        },
    )
}

fn section_label(label: &str, theme: &Theme) -> Element {
    text(label)
        .font_size(8.0)
        .font_weight(650.0)
        .text_color(theme.colors().text_tertiary)
        .hit_test(false)
}

fn status_badge(health: Health, theme: &Theme) -> Element {
    let c = theme.colors();
    let (label, tone) = match health {
        Health::Healthy => ("healthy", c.success),
        Health::Waiting => ("waiting", c.text_tertiary),
        Health::Warning => ("warning", c.warning),
        Health::Error => ("error", c.danger),
    };
    div()
        .h(20.0)
        .px(7.0)
        .items_center()
        .rounded(10.0)
        .border(1.0, tone.with_alpha(0.42))
        .child(text(label).font_size(8.0).text_color(tone).hit_test(false))
}

fn health_color(health: Health, theme: &Theme) -> Color {
    let c = theme.colors();
    match health {
        Health::Healthy => c.success,
        Health::Waiting => c.text_tertiary,
        Health::Warning => c.warning,
        Health::Error => c.danger,
    }
}

fn layer_color(layer: &Layer, theme: &Theme) -> Color {
    match layer.kind {
        LayerKind::Overlay => theme.colors().danger,
        LayerKind::Window => color((130, 170, 255), 1.0),
        LayerKind::Workspace | LayerKind::Output | LayerKind::Ui => theme.colors().accent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_rect_preserves_output_origin_and_scales_size() {
        let result = map_rect(
            DeskRect::new(100.0, 50.0, 400.0, 200.0),
            DeskRect::new(0.0, 0.0, 1000.0, 500.0),
            Rect::new(10.0, 20.0, 500.0, 250.0),
        );
        assert_eq!(result, Rect::new(60.0, 45.0, 200.0, 100.0));
    }

    #[test]
    fn state_name_is_stable_for_trace_export() {
        assert_eq!(
            crate::debug::state_name(livspeil_desk::WindowState::Floating),
            "floating"
        );
        assert_eq!(
            crate::debug::state_name(livspeil_desk::WindowState::Tiled),
            "tiled"
        );
    }
}
