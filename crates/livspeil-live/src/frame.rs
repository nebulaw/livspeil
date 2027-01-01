// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window frame, drawn by the desktop around a client's content (desk
//! spec, section 9): a title bar with the title at the leading edge, two
//! buttons at the end the setting `window.buttons` names (arrange and
//! close), and edges that resize. A window of the Unified style (D126) has
//! no title bar: its content fills it and Live's buttons are drawn over it.
//!
//! What moves a window is its handles (`Element::window_handle`): Live's
//! title bar, or the app's toolbar in a Unified window. The frame is the
//! window they are in (`Element::on_window_request`): a press on a handle's
//! empty space becomes the frame's one drag ([`drag_window`]), a double
//! press fills or restores the window.

use std::cell::Cell;
use std::rc::Rc;

use livspeil_desk::{
    Actor, Command, Point, Rect, Refused, Size, Surface, SurfaceId, WindowButtons, WindowStyle,
};
use livspeil_ui_core::{
    App, CursorShape, DragEvent, DragPhase, Element, ElementId, EventCx, Layer, Model, Phase,
    PointerFilter, Role, Semantics, View, WindowRequest, div, icon, text,
};
use livspeil_ui_layout::{Corners, Transform2D, Vec2};
use livspeil_ui_theme::{Color, Elevation, MotionClass, Scheme, Theme};
use livspeil_ui_widgets::{Env, Menu, MenuAnchor, Tooltip, open_menu_on_rest, press_look};

use crate::client::ButtonsPlace;
use crate::fade::fade;
use crate::live::Live;
use crate::stage::{SharedShow, drive};
use crate::view::{DesktopView, window_view};

/// Height of the title bar.
pub const TITLE_BAR: f32 = 36.0;
/// Height of the top of a window whose app's toolbar is the bar, in which
/// Live's buttons are centred: a toolbar holds controls (fields of 28 px),
/// so it is taller than a title bar, as on macOS.
pub const UNIFIED_BAR: f32 = 44.0;
/// Side of a title bar button.
const BUTTON: f32 = 24.0;
/// Space between the buttons, and between the title and the buttons.
const BUTTON_GAP: f32 = 4.0;
/// Space after the last button.
const BUTTONS_END: f32 = 6.0;
/// Width the buttons take at their end of the bar.
const BUTTONS: f32 = 2.0 * BUTTON + BUTTON_GAP + BUTTONS_END;
/// Space before the title.
const TITLE_START: f32 = 12.0;
/// Size of the title.
const TITLE_SIZE: f32 = 13.0;
/// Weight of the title, focused or not, so it never reflows.
const TITLE_WEIGHT: f32 = 600.0;
/// What says that a window asks for attention, before its title and in the
/// top strip.
pub(crate) const ATTENTION_ICON: &str = "filled/bx-bell-ring";
/// Side of the attention marker before the title, and the space after it.
const MARK: f32 = 14.0;
const MARK_GAP: f32 = 6.0;
/// Thickness of the resizing edges, inside the frame.
const EDGE: f32 = 6.0;
/// Side of the resizing corners.
const CORNER: f32 = 14.0;
/// How far the pointer may drift on arrange and still count as resting.
const REST_SLOP: f32 = 3.0;
/// The window view's layer of the drop target overlay.
pub(crate) const DROP: &str = "drop";
/// The window view's layer of the attention marker.
pub(crate) const MARKER: &str = "attention";

/// Apply `command` and show the result; a refusal is printed and, when it
/// needs words, shown as a notice (see [`Live::command`]).
pub(crate) fn command(live: Model<Live>, app: &mut App, command: Command) -> Result<(), Refused> {
    live.update(app, |l, mcx| {
        mcx.notify();
        l.command(command)
    })
}

/// Where the arrange button's hover delay is.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub(crate) enum Hover {
    /// The pointer is not on an arrange button.
    #[default]
    Idle,
    /// It is on one, resting since it was at (`x`, `y`) `waited` seconds
    /// ago; the menu opens when the delay is over.
    Waiting { x: f32, y: f32, waited: f32 },
    /// The menu opened; it opens again only after the pointer leaves.
    Opened,
    /// The button was pressed (or a drag began on it): no menu until the
    /// pointer leaves.
    Pressed,
}

/// What every frame shares: the desktop, the view that draws it, the
/// widget environment, the arrange button's hover state, the tile a
/// dragged tile would trade places with, and the motion on the stage.
#[derive(Clone)]
pub(crate) struct Shared {
    pub(crate) live: Model<Live>,
    pub(crate) view: View<DesktopView>,
    pub(crate) env: Env,
    pub(crate) hover: Rc<Cell<Hover>>,
    pub(crate) target: Rc<Cell<Option<SurfaceId>>>,
    pub(crate) stage: SharedShow,
    /// How windows are drawn.
    pub(crate) drawing: Model<crate::drawing::Drawing>,
}

impl Shared {
    /// Keep the stage moving until it rests.
    fn drive(&self, app: &mut App) {
        drive(app, self.view, &self.stage);
    }

    /// Show the drop target overlay on `to` instead of where it was.
    fn set_target(&self, app: &mut App, to: Option<SurfaceId>) {
        let was = self.target.replace(to);
        if was == to {
            return;
        }
        for (window, opacity) in [(was, 0.0), (to, 1.0)] {
            if let Some(owner) = window.and_then(|w| window_view(app, self.view, w)) {
                let layer = App::layer(app, owner, DROP);
                fade(app, owner, DROP, layer, opacity, MotionClass::Micro);
            }
        }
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

/// Whether window `id` can be dragged or resized: shown, and the layout
/// not locked (the desktop would refuse the change anyway; this keeps the
/// frame from following the pointer first).
fn movable(live: Model<Live>, app: &App, id: SurfaceId) -> bool {
    shown(live, app, id) && !live.read(app).desktop().layout_locked()
}

/// The name a window is known by: its title, else its app id, else
/// "Untitled window".
pub(crate) fn window_name(surface: &Surface) -> String {
    [surface.title(), surface.app_id()]
        .into_iter()
        .find(|t| !t.is_empty())
        .unwrap_or("Untitled window")
        .to_owned()
}

/// Whether `title` is wider than `room` in the title's type.
fn cut(env: &Env, theme: &Theme, title: &str, room: f32) -> bool {
    use livspeil_ui_text::{FamilySpec, LayoutOptions, TextLayout, TextStyle};
    if title.is_empty() {
        return false;
    }
    let style = TextStyle {
        family: FamilySpec::role(&theme.tokens.typography, livspeil_ui_theme::FontRole::Sans),
        ..TextStyle::sized(TITLE_SIZE).with_weight(TITLE_WEIGHT)
    };
    let mut fonts = env.fonts();
    TextLayout::new(&mut fonts, title, &style, LayoutOptions::default()).width() > room + 0.5
}

/// The height of the bar Live draws for a window of `style`: its title bar
/// when it is Framed, none when its app's toolbar is the bar.
pub(crate) fn bar_height(style: WindowStyle) -> f32 {
    match style {
        WindowStyle::Unified => 0.0,
        _ => TITLE_BAR,
    }
}

/// How much of a window's height is its title bar: none when it is
/// fullscreen or its app draws the bar.
pub(crate) fn title_bar(surface: &Surface) -> f32 {
    if surface.is_fullscreen() {
        0.0
    } else {
        bar_height(surface.style())
    }
}

/// Where Live's buttons are over `surface`'s content, at the end `end`:
/// only where the content is under them, a Unified window not fullscreen.
pub(crate) fn buttons_place(surface: &Surface, end: WindowButtons) -> Option<ButtonsPlace> {
    let over = surface.style() == WindowStyle::Unified && !surface.is_fullscreen();
    over.then_some(ButtonsPlace {
        end,
        size: Size::new(BUTTONS, buttons_height(surface)),
    })
}

/// The height of the top of `surface` its buttons are centred in.
fn buttons_height(surface: &Surface) -> f32 {
    match surface.style() {
        WindowStyle::Unified => UNIFIED_BAR,
        _ => TITLE_BAR,
    }
}

/// The size of the content in a window as large as `window`, under a title bar
/// of `title_bar`, in whole pixels: what its app is asked to draw for.
pub(crate) fn content_size(window: Size, title_bar: f32) -> Size {
    Size::new(
        window.width.round().max(1.0),
        (window.height - title_bar).round().max(1.0),
    )
}

/// The layers a window view draws on: the window, its drop target
/// overlay and its attention marker.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Layers {
    pub(crate) frame: Layer,
    pub(crate) drop: Layer,
    pub(crate) marker: Layer,
}

/// The frame of `surface` at `rect` (where it is, or where a resize is
/// taking it), with `content` inside and its buttons at the end `end`.
/// `layers.frame` carries the window while it is dragged, so a move renders
/// nothing until it ends. Without `interactive` it only looks like the
/// window (one on its way out).
#[allow(clippy::too_many_arguments)]
pub(crate) fn window(
    surface: &Surface,
    rect: Rect,
    focused: bool,
    interactive: bool,
    end: WindowButtons,
    layers: Layers,
    shared: &Shared,
    content: Element,
    theme: &Theme,
) -> Element {
    if surface.is_fullscreen() {
        return fullscreen(surface, rect, interactive, layers, shared, content);
    }
    let colors = theme.colors();
    let id = surface.id();
    let radius = frame_radius(surface, theme);
    let edge = if focused {
        colors.edge_focused
    } else {
        colors.edge_unfocused
    };
    // The app draws for `content_size(rect, title_bar)`: the bar keeps its
    // height and the body, which clips and so has no minimum of its own, is
    // the rest of the window, whatever its content asks for.
    let bar = title_bar(surface);
    let top = if bar > 0.0 { 0.0 } else { radius };
    let body = div()
        .key("content")
        .name("content")
        .w_full()
        .grow()
        .clip()
        .radii(Corners {
            top_left: top,
            top_right: top,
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
        .layer(layers.frame)
        .absolute(livspeil_ui_layout::Rect::new(
            rect.x,
            rect.y,
            rect.width,
            rect.height,
        ))
        .flex_col()
        .rounded(radius)
        .bg(colors.surface[1])
        .transition(MotionClass::Micro)
        .elevation(if focused {
            Elevation::E4
        } else {
            Elevation::E2
        })
        .role(Role::Window)
        .semantics({
            let name = window_name(surface);
            move |s: Semantics| s.label(name)
        });
    if bar > 0.0 {
        let bar = title_bar_of(
            surface,
            rect,
            focused,
            interactive,
            end,
            layers,
            shared,
            theme,
        );
        frame = frame.child(bar);
    }
    let frame = frame.child(body).child(outline(radius, edge));
    if !interactive {
        return frame.child(buttons(surface, false, end, shared, theme));
    }
    let mut frame = moved_by_handles(frame, surface, shared);
    frame = focus_on_press(frame, id, shared.live).child(drop_overlay(radius, layers.drop, theme));
    if !surface.is_filled() {
        for edge in EDGES {
            frame = frame.child(handle(edge, id, shared));
        }
    }
    // Last, so the buttons are above the resize handles where they meet,
    // and above the content of a window whose app draws the bar.
    frame.child(buttons(surface, true, end, shared, theme))
}

/// Live's title bar of `surface`: the title at the leading edge, after the
/// buttons when they are at that end, cut with an ellipsis when longer than
/// the room they leave (then the full title shows when it is hovered). It is
/// a handle of the window ([`moved_by_handles`]).
#[allow(clippy::too_many_arguments)]
fn title_bar_of(
    surface: &Surface,
    rect: Rect,
    focused: bool,
    interactive: bool,
    end: WindowButtons,
    layers: Layers,
    shared: &Shared,
    theme: &Theme,
) -> Element {
    use livspeil_ui_layout::style::LengthPercentage;
    let colors = theme.colors();
    let title_color = if focused {
        colors.text_primary
    } else {
        colors.text_tertiary
    };
    let attention = surface.wants_attention() && !focused;
    let mut room = rect.width - 2.0 - TITLE_START - BUTTONS - BUTTON_GAP;
    if attention {
        room -= MARK + MARK_GAP;
    }
    let title = text(surface.title().to_owned())
        .key("title")
        .name("title")
        .font_size(TITLE_SIZE)
        .font_weight(TITLE_WEIGHT)
        .text_color(title_color)
        .truncate()
        .grow();
    let title = if interactive && cut(&shared.env, theme, surface.title(), room) {
        Tooltip::new(surface.title().to_owned()).attach(&shared.env, title)
    } else {
        title.hit_test(false)
    };
    let (start, finish) = match end {
        WindowButtons::Trailing => (TITLE_START, BUTTONS + BUTTON_GAP),
        WindowButtons::Leading => (BUTTONS + BUTTON_GAP, TITLE_START),
    };
    let mut bar = div()
        .key("title-bar")
        .name("title-bar")
        .w_full()
        .h(TITLE_BAR)
        .flex_row()
        .items_center()
        .clip()
        .style(move |s| {
            s.flex_shrink = 0.0;
            s.padding.left = LengthPercentage::length(start);
            s.padding.right = LengthPercentage::length(finish);
        });
    if attention {
        bar = bar.child(
            div()
                .key("attention")
                .name("attention")
                .layer(layers.marker)
                .size(MARK, MARK)
                .child(
                    icon(ATTENTION_ICON)
                        .key("bell")
                        .size(MARK, MARK)
                        .text_color(colors.text_secondary)
                        .hit_test(false),
                )
                .hit_test(false)
                .style(|s| {
                    s.flex_shrink = 0.0;
                    s.margin.right =
                        livspeil_ui_layout::style::LengthPercentageAuto::length(MARK_GAP);
                }),
        );
    }
    let bar = bar.child(title);
    if interactive {
        bar.window_handle()
    } else {
        bar
    }
}

/// `frame` as the window its handles are in: a press on a handle's empty
/// space (Live's title bar, an app's toolbar) is the window's drag, and a
/// double press fills it or restores it as arrange does. A filled window
/// does not move; arrange restores it first. A tile follows the pointer and
/// trades places with the tile it is dropped on. The drag starts where the
/// window is seen, even mid-motion, which a press catches.
fn moved_by_handles(frame: Element, surface: &Surface, shared: &Shared) -> Element {
    let (id, live, tiled) = (surface.id(), shared.live, surface.is_tiled());
    let moves = !surface.is_filled();
    let frame = frame.on_window_request(move |request, cx| match request {
        WindowRequest::Drag if moves => cx.drag_press(),
        WindowRequest::Zoom => {
            let _ = command(live, cx, Command::ToggleFill(id));
        }
        WindowRequest::Minimize => {
            let _ = command(live, cx, Command::Minimize(id));
        }
        // An app closes its own window with a request of its own.
        _ => {}
    });
    if !moves {
        return frame;
    }
    let shared = shared.clone();
    let stage = shared.stage.clone();
    frame
        .on_drag(move |ev, cx| drag_window(&shared, id, tiled, ev, cx))
        .drag_at_press(move |_| stage.borrow().is_window_moving(id))
}

/// A fullscreen window: its content over all of `rect` (the output), on
/// black where the app has not drawn, with no frame, title bar, buttons,
/// shadow, corners or resize edges. A press focuses it, as on a frame.
fn fullscreen(
    surface: &Surface,
    rect: Rect,
    interactive: bool,
    layers: Layers,
    shared: &Shared,
    content: Element,
) -> Element {
    let live = shared.live;
    let id = surface.id();
    let body = div()
        .key("content")
        .name("content")
        .w_full()
        .grow()
        .clip()
        .child(content);
    let frame = div()
        .key(format!("window-{id}"))
        .name(if interactive {
            format!("fullscreen:{}", surface.title())
        } else {
            format!("leaving:{}", surface.title())
        })
        .layer(layers.frame)
        .absolute(livspeil_ui_layout::Rect::new(
            rect.x,
            rect.y,
            rect.width,
            rect.height,
        ))
        .flex_col()
        .bg(Color::BLACK)
        .role(Role::Window)
        .semantics({
            let name = window_name(surface);
            move |s: Semantics| s.label(name)
        })
        .child(body);
    if !interactive {
        return frame;
    }
    focus_on_press(frame, id, live)
}

/// A press anywhere in the frame of `id` focuses it before anything inside hears
/// of the press: its app then has the keyboard when the press comes (A99).
fn focus_on_press(frame: Element, id: SurfaceId, live: Model<Live>) -> Element {
    frame.on_pointer(PointerFilter::Down, Phase::Capture, move |_, cx| {
        if shown(live, cx, id) {
            let _ = command(live, cx, Command::Focus(id));
        }
    })
}

/// The overlay that marks a tile as where a dragged tile would go: shown
/// through its layer, so it fades in and out without drawing the window.
/// The window's border, drawn over its content: the border of the frame
/// itself takes no room, so an app's picture, which fills the content,
/// would hide it everywhere but along the title bar. It covers the app's
/// outermost pixel.
fn outline(radius: f32, edge: Color) -> Element {
    use livspeil_ui_layout::style::{LengthPercentageAuto, Position};
    div()
        .key("outline")
        .name("outline")
        .hit_test(false)
        .rounded(radius)
        .border(1.0, edge)
        .style(|s| {
            let zero = LengthPercentageAuto::length(0.0);
            s.position = Position::Absolute;
            s.inset.top = zero;
            s.inset.left = zero;
            s.inset.right = zero;
            s.inset.bottom = zero;
        })
}

fn drop_overlay(radius: f32, layer: Layer, theme: &Theme) -> Element {
    use livspeil_ui_layout::style::{LengthPercentageAuto, Position};
    let color = match theme.scheme {
        Scheme::Dark => Color::WHITE,
        Scheme::Light => Color::BLACK,
    }
    .with_alpha(0.06);
    div()
        .key("drop")
        .name("drop-target")
        .layer(layer)
        .hit_test(false)
        .rounded(radius)
        .bg(color)
        .style(|s| {
            let zero = LengthPercentageAuto::length(0.0);
            s.position = Position::Absolute;
            s.inset.top = zero;
            s.inset.left = zero;
            s.inset.right = zero;
            s.inset.bottom = zero;
        })
}

/// Arrange and close, at the end `end` of the bar, close at the window's
/// corner. They are drawn over the frame after the resize handles, so where
/// a corner meets a button the button takes the pointer, and over the
/// content of a window whose app draws the bar.
fn buttons(
    surface: &Surface,
    interactive: bool,
    end: WindowButtons,
    shared: &Shared,
    theme: &Theme,
) -> Element {
    use livspeil_ui_layout::style::{Dimension, LengthPercentage, LengthPercentageAuto, Position};
    let colors = theme.colors();
    let (id, live, height) = (surface.id(), shared.live, buttons_height(surface));
    let arrange = button(
        "Arrange",
        arrange_glyph(colors.text_secondary),
        theme,
        interactive.then_some(move |cx: &mut EventCx<'_>| {
            let _ = command(live, cx, Command::ToggleFill(id));
        }),
    );
    let arrange = if interactive {
        let (moved, pressed) = (shared.clone(), shared.clone());
        arrange
            .on_pointer_move(move |ev, cx| {
                let button = cx.element_id();
                wait_for_menu(&moved, cx, id, button, ev.position);
            })
            .on_pointer_down(move |_, cx| {
                let button = cx.element_id();
                pressed.hover.set(Hover::Pressed);
                watch_arrange(&pressed, cx, id, button);
            })
    } else {
        arrange
    };
    let close = button(
        "Close",
        close_glyph(colors.text_secondary),
        theme,
        interactive.then_some(move |cx: &mut EventCx<'_>| {
            let _ = command(live, cx, Command::Close(id));
        }),
    );
    let row = div()
        .key("buttons")
        .name("buttons")
        .hit_test(false)
        .flex_row()
        .items_center()
        .gap(BUTTON_GAP)
        .style(move |s| {
            let zero = LengthPercentageAuto::length(0.0);
            let margin = LengthPercentage::length(BUTTONS_END);
            s.position = Position::Absolute;
            s.inset.top = zero;
            s.size.height = Dimension::length(height);
            match end {
                WindowButtons::Trailing => (s.inset.right, s.padding.right) = (zero, margin),
                WindowButtons::Leading => (s.inset.left, s.padding.left) = (zero, margin),
            }
        });
    match end {
        WindowButtons::Trailing => row.child(arrange).child(close),
        WindowButtons::Leading => row.child(close).child(arrange),
    }
}

/// A drag in the desktop's own space. The desktop may be drawn shrunk (a
/// mode, A27) while the window under the pointer moves with the drag, so
/// positions are mapped through the desktop element, never through the
/// dragged window's own (moving) transform.
struct DesktopDrag {
    /// How far the pointer went since the press.
    total: Vec2,
    /// Where the pointer is.
    at: livspeil_ui_layout::Point,
    /// The pointer's speed.
    velocity: Vec2,
}

impl DesktopDrag {
    fn of(ev: &DragEvent, cx: &EventCx<'_>) -> Self {
        let desktop = cx.find("desktop");
        let map =
            |p: livspeil_ui_layout::Point| desktop.and_then(|d| cx.to_layout(d, p)).unwrap_or(p);
        let (start, at) = (map(ev.start), map(ev.position));
        // The transform is affine: a speed maps as a difference of points.
        let (zero, speed) = (
            map(livspeil_ui_layout::Point::new(0.0, 0.0)),
            map(livspeil_ui_layout::Point::new(ev.velocity.x, ev.velocity.y)),
        );
        DesktopDrag {
            total: Vec2::new(at.x - start.x, at.y - start.y),
            at,
            velocity: Vec2::new(speed.x - zero.x, speed.y - zero.y),
        }
    }
}

/// Window `id` is dragged by one of its handles.
fn drag_window(shared: &Shared, id: SurfaceId, tiled: bool, ev: &DragEvent, cx: &mut EventCx<'_>) {
    let live = shared.live;
    let drag = DesktopDrag::of(ev, cx);
    if ev.phase == DragPhase::Start {
        if !movable(live, cx, id) {
            return;
        }
        shared.stage.borrow_mut().hold(cx, id, tiled);
        // A window still fading in goes on fading.
        shared.drive(cx);
    }
    if matches!(ev.phase, DragPhase::End | DragPhase::Cancel) {
        // Whatever became of the window.
        shared.set_target(cx, None);
    }
    let Some(from) = shared.stage.borrow().taken_at(id) else {
        return;
    };
    let wanted = Point::new(from.x + drag.total.x, from.y + drag.total.y);
    let to = if tiled {
        wanted
    } else {
        let desktop = live.read(cx).desktop();
        let reachable = |at| desktop.reachable(id, at).unwrap_or(from.origin());
        // One caught at the side of the screen, with little of it to see yet,
        // stays under the pointer until it is let go.
        let whole = reachable(from.origin()) == from.origin();
        if whole || ev.phase == DragPhase::End {
            reachable(wanted)
        } else {
            wanted
        }
    };
    // The tile a dragged tile would trade places with, under the pointer. Not
    // while the tiles still slide in: they are not seen where they will be.
    let still = !shared.stage.borrow().is_sliding();
    let other = (tiled && ev.moved && still).then(|| {
        let at = Point::new(drag.at.x, drag.at.y);
        let desktop = live.read(cx).desktop();
        desktop
            .window_at_except(at, id)
            .filter(|&o| desktop.surface(o).is_some_and(Surface::is_tiled))
    });
    let other = other.flatten();
    match ev.phase {
        DragPhase::Start | DragPhase::Move => {
            let at = Rect::new(to.x, to.y, from.width, from.height);
            shared.stage.borrow_mut().drag(cx, id, at);
            if tiled {
                shared.set_target(cx, other);
            }
        }
        DragPhase::End if tiled => {
            // Dropped on another tile, it trades places; elsewhere it goes
            // back. Either way it carries the pointer's speed.
            if let Some(other) = other {
                let _ = command(live, cx, Command::Swap(id, other));
            }
            let placed = live.read(cx).desktop().surface(id).map(Surface::rect);
            shared
                .stage
                .borrow_mut()
                .let_go(cx, id, placed, Some(drag.velocity));
            shared.drive(cx);
        }
        DragPhase::End => {
            // A floating window stays where it was let go: the move is
            // made first, so nothing springs towards where it was before.
            let _ = command(live, cx, Command::Move { surface: id, to });
            let placed = live.read(cx).desktop().surface(id).map(Surface::rect);
            shared.stage.borrow_mut().let_go(cx, id, placed, None);
            shared.drive(cx);
        }
        DragPhase::Cancel => {
            shared
                .stage
                .borrow_mut()
                .let_go(cx, id, None, Some(drag.velocity));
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
    let stage = shared.stage.clone();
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
        .drag_at_press(move |_| stage.borrow().is_window_moving(id))
}

/// The resize handle at `edge` of window `id` is dragged.
fn resize(shared: &Shared, id: SurfaceId, edge: Edge, ev: &DragEvent, cx: &mut EventCx<'_>) {
    let live = shared.live;
    if ev.phase == DragPhase::Start {
        if !movable(live, cx, id) {
            return;
        }
        shared.stage.borrow_mut().hold_edge(cx, id);
        shared.drive(cx);
    }
    let Some(base) = shared.stage.borrow().taken_at(id) else {
        // The window is gone; the tiles that followed it are not.
        if matches!(ev.phase, DragPhase::End | DragPhase::Cancel) {
            give_up_resize(shared, cx);
        }
        return;
    };
    if !ev.moved && ev.phase != DragPhase::Cancel {
        // Caught by the press: nothing is resized before the pointer moves.
        return;
    }
    let d = DesktopDrag::of(ev, cx).total;
    let (rect, tiles) = {
        let desktop = live.read(cx).desktop();
        // A tile that was still on its way: only the split under the pointer
        // is dragged, and its other sides are the desktop's.
        let tile = desktop.surface(id).filter(|s| s.is_tiled());
        let base = tile.map_or(base, |tile| with_edge(tile.rect(), edge, base));
        let rect = resized(base, edge, d.x, d.y);
        let rect = desktop.fitted(id, rect).unwrap_or(base);
        let tiles = desktop
            .placed_tiles(id, rect)
            .unwrap_or_else(|| vec![(id, rect)]);
        (rect, tiles)
    };
    match ev.phase {
        DragPhase::Start | DragPhase::Move => {
            // While a tile is resized, its neighbours follow, and every
            // client is asked for the size it is seen at (the stage says).
            let mut stage = shared.stage.borrow_mut();
            for &(tile, at) in &tiles {
                stage.size(cx, tile, at);
            }
        }
        DragPhase::End => {
            let _ = command(live, cx, Command::Place { surface: id, rect });
            let desktop = live.read(cx).desktop();
            let placed: Vec<(SurfaceId, Rect)> =
                desktop.stack().map(|s| (s.id(), s.rect())).collect();
            // The resize is over: each goes where it is placed, and its
            // client hears so once it is there.
            shared.stage.borrow_mut().let_all_go(cx, |s| {
                placed.iter().find(|(p, _)| *p == s).map(|(_, r)| *r)
            });
            shared.drive(cx);
        }
        DragPhase::Cancel => give_up_resize(shared, cx),
    }
}

/// Every window goes back to where the desktop has it.
fn give_up_resize(shared: &Shared, cx: &mut EventCx<'_>) {
    shared.stage.borrow_mut().let_all_go(cx, |_| None);
    shared.drive(cx);
}

/// `place` with the sides of `edge` where `seen` has them.
fn with_edge(place: Rect, edge: Edge, seen: Rect) -> Rect {
    let side = |taken: bool, seen: f32, place: f32| if taken { seen } else { place };
    let (left, top) = (
        side(edge.left, seen.x, place.x),
        side(edge.top, seen.y, place.y),
    );
    let (right, bottom) = (
        side(edge.right, seen.right(), place.right()),
        side(edge.bottom, seen.bottom(), place.bottom()),
    );
    Rect::new(left, top, right - left, bottom - top)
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

/// The pointer moved to `at` on the arrange button `button`: start its
/// hover delay, or start it again when the pointer moved more than
/// [`REST_SLOP`] since it began resting, so passing over the button never
/// opens the menu. Nothing while the menu is open or after a press, until
/// the pointer leaves.
fn wait_for_menu(
    shared: &Shared,
    cx: &mut EventCx<'_>,
    id: SurfaceId,
    button: ElementId,
    at: livspeil_ui_layout::Point,
) {
    match shared.hover.get() {
        Hover::Opened | Hover::Pressed => {}
        Hover::Waiting { x, y, .. } if (at.x - x).hypot(at.y - y) <= REST_SLOP => {}
        Hover::Waiting { .. } | Hover::Idle => {
            shared.hover.set(Hover::Waiting {
                x: at.x,
                y: at.y,
                waited: 0.0,
            });
        }
    }
    watch_arrange(shared, cx, id, button);
}

/// Count the arrange button's hover delay each frame while the pointer is
/// on it, open the menu when it is over, and forget everything when the
/// pointer leaves.
fn watch_arrange(shared: &Shared, cx: &mut EventCx<'_>, id: SurfaceId, button: ElementId) {
    let owner = shared.view.id();
    if cx.is_animating(owner, "arrange-hover") {
        return;
    }
    let shared = shared.clone();
    cx.animate(owner, "arrange-hover", move |app, dt| {
        if !app.is_hovered(button) {
            shared.hover.set(Hover::Idle);
            return false;
        }
        if let Hover::Waiting { x, y, waited } = shared.hover.get() {
            let waited = waited + dt;
            let delay = shared.live.read(app).desktop().rules().arrange_menu_delay;
            if waited < delay.as_secs_f32() {
                shared.hover.set(Hover::Waiting { x, y, waited });
            } else {
                shared.hover.set(Hover::Opened);
                if let Some(anchor) = app.visual_bounds(button) {
                    // Its edge with the button's at the end they are at.
                    let anchor = match shared.live.read(app).desktop().rules().window_buttons {
                        WindowButtons::Trailing => MenuAnchor::BelowTrailing(anchor),
                        WindowButtons::Leading => MenuAnchor::Below(anchor),
                    };
                    open_menu_on_rest(&shared.env, app, arrange_menu(app, shared.live, id), anchor);
                }
            }
        }
        // Keep watching until the pointer leaves, so the menu opens once
        // per hover.
        true
    });
}

/// The arrange menu for the window `id`.
fn arrange_menu(app: &App, live: Model<Live>, id: SurfaceId) -> Menu {
    let entries = live.read(app).arrange_entries(id);
    livspeil_shell::menu(app, entries, move |app, ask| {
        // As a click on the window: the person's own, and a refusal that
        // needs words is told by Live.
        let _ = live.update(app, |l, cx| {
            cx.notify();
            l.do_ask(Actor::User, &ask)
        });
    })
}

/// A title bar button: `glyph` on a square that lights up under the
/// pointer and, pressed, lights a step more and gives a little. It never
/// shrinks, however long the title.
fn button(
    label: &'static str,
    glyph: Element,
    theme: &Theme,
    on_click: Option<impl Fn(&mut EventCx<'_>) + 'static>,
) -> Element {
    let surface = &theme.colors().surface;
    let hover = surface[3];
    // One step of the surface ramp past the hover fill, either scheme.
    let pressed = Color {
        l: (hover.l + (surface[3].l - surface[2].l)).clamp(0.0, 1.0),
        ..hover
    };
    let el = div()
        .key(label)
        .name(format!("button:{label}"))
        .size(BUTTON, BUTTON)
        .rounded(theme.tokens.radii.sm)
        .flex_row()
        .items_center()
        .justify_center()
        .style(|s| s.flex_shrink = 0.0)
        .role(Role::Button)
        .semantics(|s: Semantics| s.label(label));
    let glyph = glyph.hit_test(false);
    match on_click {
        Some(f) => press_look(theme, el, pressed, glyph)
            .hover(|r| r.bg(hover))
            .on_click(move |_, cx| f(cx)),
        None => el.child(glyph),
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
            .hit_test(false)
            .transform(Transform2D::rotate(angle))
    };
    div()
        .size(12.0, 12.0)
        .child(stroke(std::f32::consts::FRAC_PI_4).key("a"))
        .child(stroke(-std::f32::consts::FRAC_PI_4).key("b"))
}

/// The corner radius of `surface`'s frame: none when it fills its place or
/// the screen, the theme's window radius otherwise.
pub(crate) fn frame_radius(surface: &Surface, theme: &Theme) -> f32 {
    if surface.is_filled() || surface.is_fullscreen() {
        0.0
    } else {
        theme.tokens.radii.window
    }
}
