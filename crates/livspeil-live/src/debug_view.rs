// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The first production debugger surface: a forensic trace of the current
//! scene, layer stack and causal event history.  It is deliberately a view
//! over [`debug::Snapshot`], not a second compositor.  The same snapshot can
//! later feed a docked control room or a UI-tree inspector.

use livspeil_desk::Rect as DeskRect;
use livspeil_ui_core::{Element, Model, Render, ViewContext, div, text};
use livspeil_ui_layout::Rect;
use livspeil_ui_theme::{Color, Theme};
use livspeil_ui_widgets::Button;

use crate::debug::{Event, Health, Layer, LayerKind, Panel, Severity, Snapshot, Target};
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

/// The retained state of the debugger itself.
pub(crate) struct DebuggerView {
    live: Model<Live>,
    open: bool,
    panel: Panel,
    selected: Option<Target>,
    /// A frozen copy is explicit and bounded: freezing never holds a live
    /// model borrow or a GPU/client object.
    frozen: Option<Snapshot>,
}

impl std::fmt::Debug for DebuggerView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DebuggerView")
            .field("open", &self.open)
            .field("panel", &self.panel)
            .field("selected", &self.selected)
            .field("frozen", &self.frozen.is_some())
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
        }
    }

    pub(crate) fn toggle(&mut self, cx: &mut ViewContext<'_, Self>) {
        self.open = !self.open;
        if !self.open {
            self.frozen = None;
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
        cx.notify();
    }

    pub(crate) fn freeze(&mut self, cx: &mut ViewContext<'_, Self>) {
        if self.frozen.is_some() {
            self.frozen = None;
        } else {
            self.frozen = Some(self.live.read(cx).debug_snapshot());
        }
        cx.notify();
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
        let ui_dump = cx.dump_tree();
        let selected = selected_layer(&snapshot, self.selected);
        let view = cx.view();
        let full = Rect::new(0.0, 0.0, viewport.width, viewport.height);
        let panel = if self.panel == Panel::Ui {
            ui_inspector(&snapshot, full, &theme, ui_dump)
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
    for (index, (label, sub, status)) in trace_steps(selected).into_iter().enumerate() {
        body = body.child(trace_step(index, label, sub, status, theme));
    }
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

fn trace_steps(selected: Option<&Layer>) -> Vec<(&'static str, String, Health)> {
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
                "adapter not attached".to_owned(),
                Health::Waiting,
            ),
            (
                "output presentation",
                "not inspected".to_owned(),
                Health::Waiting,
            ),
        ];
    };
    let overlay = layer.kind == LayerKind::Overlay;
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
            if overlay {
                "host source adapter pending".to_owned()
            } else {
                "window source adapter pending".to_owned()
            },
            Health::Waiting,
        ),
        (
            "Output presentation",
            "host presentation adapter pending".to_owned(),
            Health::Waiting,
        ),
    ]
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

fn ui_inspector(snapshot: &Snapshot, full: Rect, theme: &Theme, ui_dump: String) -> Element {
    let c = theme.colors();
    let rect = Rect::new(
        OUTER,
        HEADER + OUTER,
        full.width - 2.0 * OUTER,
        full.height - HEADER - 2.0 * OUTER,
    );
    let mut tree = div().flex_col().gap(2.0);
    for (index, line) in ui_dump.lines().take(20).enumerate() {
        tree = tree.child(
            text(format!("{index:02}  {line}"))
                .font_size(8.0)
                .text_color(c.text_primary)
                .truncate(),
        );
    }
    let body = div()
        .grow()
        .flex_col()
        .p(12.0)
        .gap(8.0)
        .child(
            text("UI tree inspection is intentionally read-only in this first slice.")
                .font_size(10.0)
                .text_color(c.text_secondary),
        )
        .child(
            text(format!(
                "{} client layers · {} overlays · focus {:?}",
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
