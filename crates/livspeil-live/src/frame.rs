// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window frame, drawn by the desktop around a client's content (desk
//! spec, section 9): a title bar with the title at the leading edge and two
//! buttons on the right, arrange and close.

use livspeil_desk::{Command, Point, Surface};
use livspeil_ui_core::{DragPhase, Element, EventCx, Layer, Model, Role, Semantics, div, text};
use livspeil_ui_layout::{Corners, Rect, Transform2D, Vec2};
use livspeil_ui_theme::{Color, Elevation, MotionClass, Theme};

use crate::live::Live;

/// Height of the title bar.
pub const TITLE_BAR: f32 = 36.0;
/// Side of a title bar button.
const BUTTON: f32 = 24.0;

/// Apply `command` and show the result.
pub(crate) fn command(live: Model<Live>, cx: &mut EventCx<'_>, command: Command) {
    live.update(cx, |l, mcx| {
        if let Err(e) = l.command(command) {
            eprintln!("livspeil-live: {e}");
        }
        mcx.notify();
    });
}

/// The frame of `surface`, with `content` inside. `layer` carries the
/// window while it is dragged, so a move renders nothing until it ends.
pub(crate) fn window(
    surface: &Surface,
    focused: bool,
    layer: Layer,
    live: Model<Live>,
    content: Element,
    theme: &Theme,
) -> Element {
    let colors = theme.colors();
    let radius = theme.tokens.radii.window;
    let id = surface.id();
    let rect = surface.rect();
    let filled = surface.is_filled();
    let radius = if filled { 0.0 } else { radius };
    let hairline = Color::WHITE.with_alpha(if focused { 0.10 } else { 0.06 });
    let title_color = if focused {
        colors.text_primary
    } else {
        colors.text_tertiary
    };
    let origin = rect.origin();

    let title_bar = div()
        .key("title-bar")
        .name("title-bar")
        .w_full()
        .h(TITLE_BAR)
        .flex_row()
        .items_center()
        .gap(4.0)
        .px(12.0)
        .style(|s| s.padding.right = livspeil_ui_layout::style::LengthPercentage::length(6.0))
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
        .child(button(
            "Arrange",
            arrange_glyph(colors.text_secondary),
            theme,
            move |cx| command(live, cx, Command::ToggleFill(id)),
        ))
        .child(button(
            "Close",
            close_glyph(colors.text_secondary),
            theme,
            move |cx| command(live, cx, Command::Close(id)),
        ));
    // A filled window does not move; arrange restores it first.
    let title_bar = if filled {
        title_bar
    } else {
        title_bar.on_drag(move |ev, cx| {
            let to = Point::new(origin.x + ev.total().x, origin.y + ev.total().y);
            let to = live.read(cx).desktop().reachable(id, to).unwrap_or(origin);
            match ev.phase {
                DragPhase::Start | DragPhase::Move => {
                    let offset = Vec2::new(to.x - origin.x, to.y - origin.y);
                    layer.set_transform(cx, Transform2D::translate(offset));
                }
                DragPhase::End => {
                    layer.set_transform(cx, Transform2D::IDENTITY);
                    command(live, cx, Command::Move { surface: id, to });
                }
            }
        })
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

    div()
        .key(format!("window-{id}"))
        .name(format!("window:{}", surface.title()))
        .layer(layer)
        .absolute(Rect::new(rect.x, rect.y, rect.width, rect.height))
        .flex_col()
        .rounded(radius)
        .bg(colors.surface[1])
        .border(1.0, hairline)
        .elevation(if focused {
            Elevation::E4
        } else {
            Elevation::E2
        })
        .on_pointer_down(move |_, cx| command(live, cx, Command::Focus(id)))
        .role(Role::Window)
        .semantics(|s: Semantics| s.label(surface.title().to_owned()))
        .child(title_bar)
        .child(body)
}

/// A title bar button: `glyph` on a square that lights up under the
/// pointer.
fn button(
    label: &'static str,
    glyph: Element,
    theme: &Theme,
    on_click: impl Fn(&mut EventCx<'_>) + 'static,
) -> Element {
    let hover = theme.colors().surface[3];
    div()
        .key(label)
        .name(format!("button:{label}"))
        .size(BUTTON, BUTTON)
        .rounded(theme.tokens.radii.sm)
        .flex_row()
        .items_center()
        .justify_center()
        .hover(|r| r.bg(hover))
        .transition(MotionClass::Micro)
        .on_click(move |_, cx| on_click(cx))
        .role(Role::Button)
        .semantics(|s: Semantics| s.label(label))
        .child(glyph.hit_test(false))
}

/// A small window outline: the arrange button.
fn arrange_glyph(color: Color) -> Element {
    div().size(12.0, 10.0).rounded(2.0).border(1.5, color)
}

/// Two crossed strokes: the close button.
fn close_glyph(color: Color) -> Element {
    let stroke = |angle: f32| {
        div()
            .absolute(Rect::new(-1.0, 5.25, 14.0, 1.5))
            .rounded(0.75)
            .bg(color)
            .transform(Transform2D::rotate(angle))
    };
    div()
        .size(12.0, 12.0)
        .child(stroke(std::f32::consts::FRAC_PI_4).key("a"))
        .child(stroke(-std::f32::consts::FRAC_PI_4).key("b"))
}
