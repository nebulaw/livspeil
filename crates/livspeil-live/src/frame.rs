// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window frame, drawn by the desktop around a client's content (desk
//! spec, section 9): a title bar with the title at the leading edge, two
//! buttons on the right (arrange and close), and edges that resize.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use livspeil_desk::{Arrangement, Command, Point, Rect, Surface, SurfaceId};
use livspeil_ui_core::{
    App, CursorShape, DragEvent, DragPhase, Element, ElementId, EventCx, Layer, Model, Role,
    Semantics, View, div, text,
};
use livspeil_ui_layout::{Corners, Transform2D, Vec2};
use livspeil_ui_theme::{Color, Elevation, MotionClass, Theme};
use livspeil_ui_widgets::{Env, Menu, MenuAnchor, MenuItem, open_menu, shortcut_for};

use crate::keys;
use crate::live::Live;
use crate::motion::{Origin, Stage};
use crate::view::{DesktopView, drive};

/// Height of the title bar.
pub const TITLE_BAR: f32 = 36.0;
/// Side of a title bar button.
const BUTTON: f32 = 24.0;
/// Thickness of the resizing edges, inside the frame.
const EDGE: f32 = 6.0;
/// Side of the resizing corners.
const CORNER: f32 = 14.0;

/// Apply `command` and show the result.
pub(crate) fn command(live: Model<Live>, app: &mut App, command: Command) {
    live.update(app, |l, mcx| {
        if let Err(e) = l.command(command) {
            eprintln!("livspeil-live: {e}");
        }
        mcx.notify();
    });
}

/// Where the arrange button's hover delay is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum Hover {
    /// The pointer is not resting on an arrange button.
    #[default]
    Idle,
    /// It rests on one; the menu opens when the delay is over.
    Waiting,
    /// The menu opened; it opens again only after the pointer leaves.
    Opened,
}

/// What every frame shares: the desktop, the view that draws it, the
/// widget environment, the arrange button's hover state and the motion on
/// the stage.
#[derive(Clone)]
pub(crate) struct Shared {
    pub(crate) live: Model<Live>,
    pub(crate) view: View<DesktopView>,
    pub(crate) env: Env,
    pub(crate) hover: Rc<Cell<Hover>>,
    pub(crate) stage: Rc<RefCell<Stage>>,
}

impl Shared {
    /// Keep the stage moving until it rests.
    fn drive(&self, app: &mut App) {
        drive(app, self.view, &self.stage);
    }
}

/// Whether window `id` is on the shown workspace (one sliding out takes no
/// input).
fn shown(live: Model<Live>, app: &App, id: SurfaceId) -> bool {
    let desktop = live.read(app).desktop();
    let shown = desktop.workspaces().get(desktop.shown_workspace());
    desktop
        .surface(id)
        .is_some_and(|s| shown.is_some_and(|w| w.id() == s.workspace()))
}

/// The frame of `surface` at `rect` (where it is, or where a resize is
/// taking it), with `content` inside. `layer` carries the window while it
/// is dragged, so a move renders nothing until it ends. Without
/// `interactive` it only looks like the window (one on its way out).
#[allow(clippy::too_many_arguments)]
pub(crate) fn window(
    surface: &Surface,
    rect: Rect,
    focused: bool,
    interactive: bool,
    layer: Layer,
    shared: &Shared,
    content: Element,
    theme: &Theme,
) -> Element {
    let colors = theme.colors();
    let live = shared.live;
    let id = surface.id();
    let filled = surface.is_filled();
    let radius = if filled {
        0.0
    } else {
        theme.tokens.radii.window
    };
    let hairline = Color::WHITE.with_alpha(if focused { 0.10 } else { 0.06 });
    let title_color = if focused {
        colors.text_primary
    } else {
        colors.text_tertiary
    };

    let arrange = button(
        "Arrange",
        arrange_glyph(colors.text_secondary),
        theme,
        interactive.then_some(move |cx: &mut EventCx<'_>| {
            command(live, cx, Command::ToggleFill(id));
        }),
    );
    let arrange = if interactive {
        let shared = shared.clone();
        arrange.on_pointer_move(move |_, cx| {
            let button = cx.element_id();
            wait_for_menu(&shared, cx, id, filled, button);
        })
    } else {
        arrange
    };
    let title_bar = div()
        .key("title-bar")
        .name("title-bar")
        .w_full()
        .h(TITLE_BAR)
        .flex_row()
        .items_center()
        .gap(4.0)
        .style(|s| {
            use livspeil_ui_layout::style::LengthPercentage;
            s.padding.left = LengthPercentage::length(12.0);
            s.padding.right = LengthPercentage::length(6.0);
        })
        .child(
            text(surface.title().to_owned())
                .key("title")
                .name("title")
                .font_size(13.0)
                .font_weight(if focused { 600.0 } else { 500.0 })
                .text_color(title_color)
                .hit_test(false),
        )
        .child(div().key("space").grow().hit_test(false))
        .child(arrange)
        .child(button(
            "Close",
            close_glyph(colors.text_secondary),
            theme,
            interactive.then_some(move |cx: &mut EventCx<'_>| {
                command(live, cx, Command::Close(id));
            }),
        ));
    // A filled window does not move; arrange restores it first. A tile
    // follows the pointer and trades places with the tile it is dropped on.
    // The drag starts where the window is seen, even mid-motion.
    let tiled = surface.is_tiled();
    let title_bar = if filled || !interactive {
        title_bar
    } else {
        let shared = shared.clone();
        title_bar.on_drag(move |ev, cx| drag_title(&shared, id, tiled, ev, cx))
    };

    let body = div()
        .key("content")
        .name("content")
        .w_full()
        .grow()
        .clip()
        .radii(Corners {
            top_left: 0.0,
            top_right: 0.0,
            bottom_left: radius,
            bottom_right: radius,
        })
        .child(content);

    let mut frame = div()
        .key(format!("window-{id}"))
        .name(if interactive {
            format!("window:{}", surface.title())
        } else {
            format!("leaving:{}", surface.title())
        })
        .layer(layer)
        .absolute(livspeil_ui_layout::Rect::new(
            rect.x,
            rect.y,
            rect.width,
            rect.height,
        ))
        .flex_col()
        .rounded(radius)
        .bg(colors.surface[1])
        .border(1.0, hairline)
        .elevation(if focused {
            Elevation::E4
        } else {
            Elevation::E2
        })
        .role(Role::Window)
        .semantics(|s: Semantics| s.label(surface.title().to_owned()))
        .child(title_bar)
        .child(body);
    if !interactive {
        return frame;
    }
    frame = frame.on_pointer_down(move |_, cx| {
        if shown(live, cx, id) {
            command(live, cx, Command::Focus(id));
        }
    });
    if !filled {
        for edge in EDGES {
            frame = frame.child(handle(edge, id, shared));
        }
    }
    frame
}

/// The title bar of window `id` is dragged.
fn drag_title(shared: &Shared, id: SurfaceId, tiled: bool, ev: &DragEvent, cx: &mut EventCx<'_>) {
    let live = shared.live;
    if ev.phase == DragPhase::Start {
        if !shown(live, cx, id) {
            return;
        }
        shared.stage.borrow_mut().motion.grab(cx, id);
        // A window still fading in goes on fading.
        shared.drive(cx);
    }
    let Some(from) = shared.stage.borrow().motion.taken_at(id) else {
        return;
    };
    let wanted = Point::new(from.x + ev.total().x, from.y + ev.total().y);
    let to = if tiled {
        wanted
    } else {
        let desktop = live.read(cx).desktop();
        desktop.reachable(id, wanted).unwrap_or(from.origin())
    };
    match ev.phase {
        DragPhase::Start | DragPhase::Move => {
            let offset = Vec2::new(to.x - from.x, to.y - from.y);
            shared.stage.borrow_mut().motion.drag(cx, id, offset);
        }
        DragPhase::End if tiled => {
            // Dropped on another tile, it trades places; elsewhere it goes
            // back. Either way it carries the pointer's speed.
            let at = Point::new(ev.position.x, ev.position.y);
            let other = {
                let desktop = live.read(cx).desktop();
                desktop
                    .window_at_except(at, id)
                    .filter(|&o| desktop.surface(o).is_some_and(Surface::is_tiled))
            };
            {
                let mut stage = shared.stage.borrow_mut();
                stage.motion.release(cx, id, ev.velocity, Origin::Pointer);
                if other.is_some() {
                    stage.released.insert(id);
                }
            }
            if let Some(other) = other {
                command(live, cx, Command::Swap(id, other));
            }
            shared.drive(cx);
        }
        DragPhase::End => {
            // A floating window stays where it was let go.
            shared
                .stage
                .borrow_mut()
                .motion
                .release(cx, id, Vec2::ZERO, Origin::Command);
            command(live, cx, Command::Move { surface: id, to });
            shared.drive(cx);
        }
        DragPhase::Cancel => {
            shared
                .stage
                .borrow_mut()
                .motion
                .release(cx, id, ev.velocity, Origin::Pointer);
            shared.drive(cx);
        }
    }
}

/// Which sides of the window a resize handle moves.
#[derive(Clone, Copy, Debug)]
struct Edge {
    key: &'static str,
    left: bool,
    right: bool,
    top: bool,
    bottom: bool,
    cursor: CursorShape,
}

const fn edge(key: &'static str, sides: [bool; 4], cursor: CursorShape) -> Edge {
    let [left, right, top, bottom] = sides;
    Edge {
        key,
        left,
        right,
        top,
        bottom,
        cursor,
    }
}

/// The handles, sides before corners so the corners are on top.
const EDGES: [Edge; 8] = [
    edge("left", [true, false, false, false], CursorShape::ResizeEw),
    edge("right", [false, true, false, false], CursorShape::ResizeEw),
    edge("top", [false, false, true, false], CursorShape::ResizeNs),
    edge("bottom", [false, false, false, true], CursorShape::ResizeNs),
    edge(
        "top-left",
        [true, false, true, false],
        CursorShape::ResizeNwse,
    ),
    edge(
        "bottom-right",
        [false, true, false, true],
        CursorShape::ResizeNwse,
    ),
    edge(
        "top-right",
        [false, true, true, false],
        CursorShape::ResizeNesw,
    ),
    edge(
        "bottom-left",
        [true, false, false, true],
        CursorShape::ResizeNesw,
    ),
];

/// The resize handle for `edge` of window `id`, anchored to the window's
/// sides so it follows the window's frame without being drawn again.
/// While dragged, the window and the tiles that follow it are moved
/// through their layers; one command places them at the end, and a
/// cancelled resize springs back.
fn handle(edge: Edge, id: SurfaceId, shared: &Shared) -> Element {
    use livspeil_ui_layout::style::{Dimension, LengthPercentageAuto, Position};
    let corner = (edge.left || edge.right) && (edge.top || edge.bottom);
    let thick = if corner { CORNER } else { EDGE };
    let shared = shared.clone();
    div()
        .key(edge.key)
        .name(format!("resize:{}", edge.key))
        .style(move |s| {
            let zero = LengthPercentageAuto::length(0.0);
            s.position = Position::Absolute;
            // Along a side it spans the window; at a side it is `thick`.
            if edge.right {
                s.inset.right = zero;
            }
            if edge.left || !edge.right {
                s.inset.left = zero;
            }
            if !(edge.left || edge.right) {
                s.inset.right = zero;
            }
            if edge.bottom {
                s.inset.bottom = zero;
            }
            if edge.top || !edge.bottom {
                s.inset.top = zero;
            }
            if !(edge.top || edge.bottom) {
                s.inset.bottom = zero;
            }
            s.size.width = if edge.left || edge.right {
                Dimension::length(thick)
            } else {
                Dimension::auto()
            };
            s.size.height = if edge.top || edge.bottom {
                Dimension::length(thick)
            } else {
                Dimension::auto()
            };
        })
        .cursor(edge.cursor)
        .on_drag(move |ev, cx| resize(&shared, id, edge, ev, cx))
}

/// The resize handle at `edge` of window `id` is dragged.
fn resize(shared: &Shared, id: SurfaceId, edge: Edge, ev: &DragEvent, cx: &mut EventCx<'_>) {
    let live = shared.live;
    if ev.phase == DragPhase::Start {
        if !shown(live, cx, id) {
            return;
        }
        shared.stage.borrow_mut().motion.grab(cx, id);
        shared.drive(cx);
    }
    let Some(base) = shared.stage.borrow().motion.taken_at(id) else {
        return;
    };
    let d = ev.total();
    let rect = resized(base, edge, d.x, d.y);
    let (rect, tiles) = {
        let desktop = live.read(cx).desktop();
        let rect = desktop.fitted(id, rect).unwrap_or(base);
        let tiles = desktop
            .placed_tiles(id, rect)
            .unwrap_or_else(|| vec![(id, rect)]);
        (rect, tiles)
    };
    match ev.phase {
        DragPhase::Start | DragPhase::Move => {
            // While a tile is resized, its neighbours follow.
            let mut stage = shared.stage.borrow_mut();
            for (tile, at) in tiles {
                stage.motion.place(cx, tile, at);
            }
        }
        DragPhase::End => {
            shared.stage.borrow_mut().motion.release_all(cx);
            command(live, cx, Command::Place { surface: id, rect });
            shared.drive(cx);
        }
        DragPhase::Cancel => {
            shared.stage.borrow_mut().motion.release_all(cx);
            shared.drive(cx);
        }
    }
}

/// `base` with the sides of `edge` moved by `dx`, `dy`, never narrower or
/// shorter than the smallest window: the opposite side stays put.
fn resized(base: Rect, edge: Edge, dx: f32, dy: f32) -> Rect {
    let min = livspeil_desk::limits::MIN_WINDOW;
    let (mut left, mut right) = (base.x, base.right());
    let (mut top, mut bottom) = (base.y, base.bottom());
    if edge.left {
        left = (left + dx).min(right - min.width);
    }
    if edge.right {
        right = (right + dx).max(left + min.width);
    }
    if edge.top {
        top = (top + dy).min(bottom - min.height);
    }
    if edge.bottom {
        bottom = (bottom + dy).max(top + min.height);
    }
    Rect::new(left, top, right - left, bottom - top)
}

/// Start the arrange button's hover delay, unless it runs or its menu is
/// already open for this hover.
fn wait_for_menu(
    shared: &Shared,
    cx: &mut EventCx<'_>,
    id: SurfaceId,
    filled: bool,
    button: ElementId,
) {
    if shared.hover.get() != Hover::Idle {
        return;
    }
    shared.hover.set(Hover::Waiting);
    let shared = shared.clone();
    let mut waited = 0.0_f32;
    let owner = shared.view.id();
    cx.animate(owner, "arrange-hover", move |app, dt| {
        if !app.is_hovered(button) {
            shared.hover.set(Hover::Idle);
            return false;
        }
        if shared.hover.get() == Hover::Waiting {
            waited += dt;
            let delay = shared.live.read(app).desktop().rules().arrange_menu_delay;
            if waited >= delay.as_secs_f32() {
                shared.hover.set(Hover::Opened);
                if let Some(anchor) = app.visual_bounds(button) {
                    open_menu(
                        &shared.env,
                        app,
                        arrange_menu(app, shared.live, id, filled),
                        MenuAnchor::Below(anchor),
                    );
                }
            }
        }
        // Keep watching until the pointer leaves, so the menu opens once
        // per hover.
        true
    });
}

/// The arrange menu for the window `id`.
fn arrange_menu(app: &App, live: Model<Live>, id: SurfaceId, filled: bool) -> Menu {
    let desktop = live.read(app).desktop();
    let tiled = desktop.surface(id).is_some_and(Surface::is_tiled);
    let tiling = desktop
        .workspaces()
        .get(desktop.shown_workspace())
        .is_some_and(|w| w.layout() == livspeil_desk::Layout::Dwindle);
    let (count, shown) = (desktop.workspaces().len(), desktop.shown_workspace());
    let keymap = app.keymap().clone();
    let item = |label: &str, action: &str, command: Command| {
        let mut item = MenuItem::new(label.to_owned()).on_select(move |app| {
            self::command(live, app, command);
        });
        if let Some(keys) = shortcut_for(&keymap, action) {
            item = item.shortcut(keys);
        }
        item
    };
    let arrange = |to: Arrangement| Command::Arrange { surface: id, to };
    let mut menu = Menu::new()
        .item(item(
            if filled { "Restore" } else { "Fill" },
            keys::FILL,
            Command::ToggleFill(id),
        ))
        .separator()
        .item(item(
            "Left half",
            "desk.arrange.left",
            arrange(Arrangement::LeftHalf),
        ))
        .item(item(
            "Right half",
            "desk.arrange.right",
            arrange(Arrangement::RightHalf),
        ))
        .separator()
        .item(item(
            "Top left",
            "desk.arrange.top_left",
            arrange(Arrangement::TopLeft),
        ))
        .item(item(
            "Top right",
            "desk.arrange.top_right",
            arrange(Arrangement::TopRight),
        ))
        .item(item(
            "Bottom left",
            "desk.arrange.bottom_left",
            arrange(Arrangement::BottomLeft),
        ))
        .item(item(
            "Bottom right",
            "desk.arrange.bottom_right",
            arrange(Arrangement::BottomRight),
        ))
        .separator()
        .item(item(
            "Centre",
            "desk.arrange.centre",
            arrange(Arrangement::Centre),
        ));
    if tiled || tiling {
        menu = menu.separator().item(item(
            if tiled { "Float" } else { "Tile" },
            keys::FLOAT,
            Command::ToggleFloat(id),
        ));
    }
    if count > 1 {
        let mut to = Menu::new();
        for index in (0..count).filter(|&i| i != shown) {
            let action = format!("desk.to_workspace.{}", index + 1);
            let command = Command::ToWorkspace { surface: id, index };
            to = to.item(item(&format!("Workspace {}", index + 1), &action, command));
        }
        menu = menu.separator().submenu("Move to workspace", to);
    }
    menu
}

/// A title bar button: `glyph` on a square that lights up under the
/// pointer.
fn button(
    label: &'static str,
    glyph: Element,
    theme: &Theme,
    on_click: Option<impl Fn(&mut EventCx<'_>) + 'static>,
) -> Element {
    let hover = theme.colors().surface[3];
    let el = div()
        .key(label)
        .name(format!("button:{label}"))
        .size(BUTTON, BUTTON)
        .rounded(theme.tokens.radii.sm)
        .flex_row()
        .items_center()
        .justify_center()
        .role(Role::Button)
        .semantics(|s: Semantics| s.label(label))
        .child(glyph.hit_test(false));
    match on_click {
        Some(f) => el
            .hover(|r| r.bg(hover))
            .transition(MotionClass::Micro)
            .on_click(move |_, cx| f(cx)),
        None => el,
    }
}

/// A small window outline: the arrange button.
fn arrange_glyph(color: Color) -> Element {
    div().size(12.0, 10.0).rounded(2.0).border(1.5, color)
}

/// Two crossed strokes: the close button.
fn close_glyph(color: Color) -> Element {
    let stroke = |angle: f32| {
        div()
            .absolute(livspeil_ui_layout::Rect::new(-1.0, 5.25, 14.0, 1.5))
            .rounded(0.75)
            .bg(color)
            .transform(Transform2D::rotate(angle))
    };
    div()
        .size(12.0, 12.0)
        .child(stroke(std::f32::consts::FRAC_PI_4).key("a"))
        .child(stroke(-std::f32::consts::FRAC_PI_4).key("b"))
}
