// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`Slider`]: a horizontal slider bound to a `Model<f32>`.

use std::fmt;
use std::rc::Rc;

use livspeil_ui_core::{
    App, DragPhase, Element, EventCx, FontFeature, Model, Render, SharedString, Transition,
    ValueRequest, View, ViewContext, actions, div, text,
};
use livspeil_ui_layout::style::{JustifyContent, LengthPercentageAuto, length};
use livspeil_ui_layout::{Rect, Vec2};
use livspeil_ui_theme::{Color, Elevation, MotionClass, SliderStyle, Theme};

use crate::semantics::{Role, SemanticAction, Semantics};
use crate::style::{self, metrics};

/// Slider thumb size unless the theme says otherwise
/// (`components.slider.thumb`).
pub const SLIDER_THUMB: f32 = 16.0;

/// On a logarithmic scale a key moves the thumb by this part of the track
/// (ten times as much for a large step), and at least one step.
const LOG_KEY_STEP: f32 = 0.01;

/// How a slider's values lie along its track.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SliderScale {
    /// Equal distances are equal differences.
    #[default]
    Linear,
    /// Equal distances are equal ratios, for a range over several orders
    /// of magnitude (a speed from 0.1× to 10×). It needs `min > 0`; with
    /// another range the slider is linear.
    Logarithmic,
}

/// Writes a value as the slider shows it and tells it to assistive
/// technology.
#[derive(Clone)]
struct Format(Rc<dyn Fn(f32) -> String>);

impl fmt::Debug for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Format")
    }
}

/// A horizontal slider bound to a `Model<f32>`.
///
/// Pointer down jumps to the position; dragging follows the pointer 1:1
/// (no spring while dragging); on release the value snaps to `step` and the
/// thumb springs there carrying the release velocity. Arrow keys step,
/// Shift+arrows and Page Up/Down step ×10, Home/End go to the ends (key
/// context `Slider`). The thumb grows on hover and press. With
/// [`Slider::show_value`] the formatted value is shown to the right, in a
/// width kept for it; [`Slider::ticks`] marks values under the track,
/// [`Slider::ends`] labels its two ends, and [`Slider::logarithmic`] lays
/// the values out by ratio. Its sizes are `components.slider`.
#[derive(Debug)]
pub struct Slider {
    /// The value.
    pub value: Model<f32>,
    /// Minimum.
    pub min: f32,
    /// Maximum.
    pub max: f32,
    /// Step (> 0).
    pub step: f32,
    /// Track width.
    pub width: f32,
    /// Accessible name.
    pub label: Option<SharedString>,
    /// Show the value label.
    pub show_value: bool,
    /// Disabled.
    pub disabled: bool,
    /// How the values lie along the track.
    pub scale: SliderScale,
    /// Values marked under the track.
    pub ticks: Vec<f32>,
    /// Labels under the track's two ends (`Slow`, `Fast`).
    pub ends: Option<(SharedString, SharedString)>,
    format: Option<Format>,
    /// The thumb's side as last drawn (`components.slider.thumb`), for the
    /// pointer's handlers.
    thumb: f32,
    dragging: bool,
    /// The value before the press, restored when the drag is cancelled.
    origin: Option<f32>,
}

impl Slider {
    /// A slider over `min..=max` in steps of `step`, 200 px wide.
    #[must_use]
    pub fn new(value: Model<f32>, min: f32, max: f32, step: f32) -> Self {
        Slider {
            value,
            min,
            max: max.max(min),
            step: if step > 0.0 { step } else { 1.0 },
            width: 200.0,
            label: None,
            show_value: false,
            disabled: false,
            scale: SliderScale::Linear,
            ticks: Vec::new(),
            ends: None,
            format: None,
            thumb: SLIDER_THUMB,
            dragging: false,
            origin: None,
        }
    }

    /// Set the track width.
    #[must_use]
    pub fn width(mut self, w: f32) -> Self {
        self.width = w.max(SLIDER_THUMB);
        self
    }

    /// Lay the values out by ratio ([`SliderScale::Logarithmic`]).
    #[must_use]
    pub fn logarithmic(mut self) -> Self {
        self.scale = SliderScale::Logarithmic;
        self
    }

    /// Mark `values` with ticks under the track (those outside the range
    /// are left out).
    #[must_use]
    pub fn ticks(mut self, values: impl IntoIterator<Item = f32>) -> Self {
        self.ticks = values.into_iter().collect();
        self
    }

    /// Label the track's leading and trailing ends, under it.
    #[must_use]
    pub fn ends(mut self, lead: impl Into<SharedString>, trail: impl Into<SharedString>) -> Self {
        self.ends = Some((lead.into(), trail.into()));
        self
    }

    /// Write the value with `f` (`1.5×`, `200 ms`), beside the track with
    /// [`Slider::show_value`] and for assistive technology. Without it the
    /// value has as many decimals as the step.
    #[must_use]
    pub fn format_with(mut self, f: impl Fn(f32) -> String + 'static) -> Self {
        self.format = Some(Format(Rc::new(f)));
        self
    }

    /// Show the value to the right of the track.
    #[must_use]
    pub fn show_value(mut self) -> Self {
        self.show_value = true;
        self
    }

    /// Accessible name.
    #[must_use]
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Disable.
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Whether a drag is in progress.
    #[must_use]
    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// Snap to the step grid (from `min`) and clamp.
    #[must_use]
    pub fn snap(&self, v: f32) -> f32 {
        let steps = ((v - self.min) / self.step).round();
        (self.min + steps * self.step).clamp(self.min, self.max)
    }

    /// Whether the values lie by ratio: asked for, and possible.
    fn is_logarithmic(&self) -> bool {
        self.scale == SliderScale::Logarithmic && self.min > 0.0 && self.max > self.min
    }

    /// Where `v` lies along the track, from 0 at `min` to 1 at `max`.
    #[must_use]
    pub fn fraction(&self, v: f32) -> f32 {
        let span = self.max - self.min;
        if span <= 0.0 {
            0.0
        } else if self.is_logarithmic() {
            ((v.max(self.min) / self.min).ln() / (self.max / self.min).ln()).clamp(0.0, 1.0)
        } else {
            ((v - self.min) / span).clamp(0.0, 1.0)
        }
    }

    /// The value at `f` along the track (0 at `min`, 1 at `max`), unsnapped.
    #[must_use]
    pub fn value_at_fraction(&self, f: f32) -> f32 {
        let f = f.clamp(0.0, 1.0);
        if self.is_logarithmic() {
            (self.min * (self.max / self.min).powf(f)).clamp(self.min, self.max)
        } else {
            self.min + f * (self.max - self.min)
        }
    }

    fn value_at(&self, x: f32, track: Rect) -> f32 {
        let usable = (track.width - self.thumb).max(1.0);
        self.value_at_fraction((x - track.x - self.thumb / 2.0) / usable)
    }

    /// The value `steps` key steps from `v` (negative: down), snapped. On
    /// a logarithmic scale a step is a part of the track, and at least
    /// one step of the value.
    #[must_use]
    pub fn stepped(&self, v: f32, steps: f32) -> f32 {
        if !self.is_logarithmic() {
            return self.snap(v + steps * self.step);
        }
        let moved = self.snap(self.value_at_fraction(self.fraction(v) + steps * LOG_KEY_STEP));
        if (moved - v).abs() > f32::EPSILON {
            moved
        } else {
            self.snap(v + steps.signum() * self.step)
        }
    }

    /// Thumb x offset for value `v`.
    #[must_use]
    pub fn thumb_offset(&self, v: f32) -> f32 {
        self.fraction(v) * (self.width - self.thumb)
    }

    /// The value as shown: by [`Slider::format_with`], or with as many
    /// decimals as the step has.
    #[must_use]
    pub fn format(&self, v: f32) -> String {
        if let Some(Format(f)) = &self.format {
            return f(v);
        }
        let decimals = style::step_decimals(f64::from(self.step));
        format!("{v:.decimals$}")
    }

    /// Semantics: `Slider` with value and range.
    #[must_use]
    pub fn semantics(&self, app: &App) -> Semantics {
        let v = *self.value.read(app);
        Semantics::new(Role::Slider)
            .label_opt(self.label.as_deref())
            .value(self.format(v))
            .numeric(
                f64::from(v),
                f64::from(self.min),
                f64::from(self.max),
                f64::from(self.step),
            )
            .interactive(
                self.disabled,
                &[
                    SemanticAction::Increment,
                    SemanticAction::Decrement,
                    SemanticAction::SetValue,
                    SemanticAction::Focus,
                ],
            )
    }
}

fn set_value(slider: &View<Slider>, cx: &mut App, f: impl FnOnce(&Slider, f32) -> f32) {
    let (model, new) = {
        let s = slider.read(cx);
        let current = *s.value.read(cx);
        (s.value, f(s, current))
    };
    model.update(cx, |v, mcx| {
        if (*v - new).abs() > f32::EPSILON {
            *v = new;
            mcx.notify();
        }
    });
}

/// Where a slider's parts lie, from its style: the height of the row the
/// thumb moves in, and the tops of the track, the thumb and the ticks.
struct Geometry {
    height: f32,
    track_y: f32,
    thumb_y: f32,
    tick_y: f32,
}

impl Geometry {
    fn of(look: &SliderStyle, ticks: bool) -> Self {
        let thumb_row = look.thumb + 4.0;
        let track_y = (thumb_row - look.track) / 2.0;
        let tick_y = track_y + look.track + look.tick_gap;
        let height = if ticks {
            thumb_row.max(tick_y + look.tick)
        } else {
            thumb_row
        };
        Geometry {
            height,
            track_y,
            thumb_y: (thumb_row - look.thumb) / 2.0,
            tick_y,
        }
    }
}

impl Slider {
    /// The tick marks under the track, at the thumb's centre for each value.
    fn tick_marks(&self, theme: &Theme, g: &Geometry) -> impl Iterator<Item = Element> {
        let look = theme.tokens.components.slider;
        let color = theme.colors().text_tertiary;
        let inside = |t: &&f32| (self.min..=self.max).contains(*t);
        let xs: Vec<f32> = self
            .ticks
            .iter()
            .filter(inside)
            .map(|t| (self.thumb_offset(*t) + look.thumb / 2.0 - 0.5).round())
            .collect();
        let (y, h) = (g.tick_y, look.tick);
        xs.into_iter().enumerate().map(move |(i, x)| {
            div()
                .key(format!("tick-{i}"))
                .absolute(Rect::new(x, y, 1.0, h))
                .bg(color)
                .hit_test(false)
        })
    }

    /// The labels under the track's ends.
    fn end_labels(&self, theme: &Theme) -> Option<Element> {
        let (lead, trail) = self.ends.clone()?;
        let look = theme.tokens.components.slider;
        let color = theme.colors().text_tertiary;
        let label = |key: &'static str, words: SharedString| {
            text(words)
                .key(key)
                .font_size(look.ends_size)
                .text_color(color)
                .hit_test(false)
        };
        Some(
            div()
                .key("ends")
                .name("slider-ends")
                .flex_row()
                .w(self.width)
                .style(|s| {
                    s.justify_content = JustifyContent::SPACE_BETWEEN;
                    s.margin.top = length(look.ends_gap);
                })
                .child(label("lead", lead))
                .child(label("trail", trail)),
        )
    }

    /// The value beside the track, at the end of a width kept for it.
    fn readout(&self, theme: &Theme, value: f32) -> Element {
        let look = theme.tokens.components.slider;
        let m = metrics(theme);
        div()
            .key("readout")
            .flex_row()
            .style(|s| {
                s.min_size.width = LengthPercentageAuto::length(look.readout_width);
                s.justify_content = JustifyContent::FLEX_END;
            })
            .child(
                text(self.format(value))
                    .key("value")
                    .font_size(m.font)
                    .font_feature(FontFeature::TNUM)
                    .text_color(theme.colors().text_secondary)
                    .hit_test(false),
            )
    }
}

impl Render for Slider {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let value = *self.value.read(cx);
        let view = cx.view();
        let theme = cx.theme().clone();
        let look = theme.tokens.components.slider;
        self.thumb = look.thumb;
        let c = theme.colors();
        let accent = theme.accent();
        let offset = self.thumb_offset(value);
        let g = Geometry::of(&look, !self.ticks.is_empty());
        let mut slider = div()
            .name("slider")
            .size(self.width, g.height)
            .child(
                div()
                    .key("track")
                    .absolute(Rect::new(0.0, g.track_y, self.width, look.track))
                    .rounded(look.track / 2.0)
                    .bg(c.surface[3])
                    .hit_test(false),
            )
            .child(
                div()
                    .key("fill")
                    .absolute(Rect::new(
                        0.0,
                        g.track_y,
                        offset + look.thumb / 2.0,
                        look.track,
                    ))
                    .rounded(look.track / 2.0)
                    .bg(accent.with_alpha(0.7))
                    .hit_test(false),
            )
            .children(self.tick_marks(&theme, &g));
        let mut thumb = div()
            .key("thumb")
            .absolute(Rect::new(0.0, g.thumb_y, look.thumb, look.thumb))
            .rounded(look.thumb / 2.0)
            .bg(Color::WHITE)
            .border(1.0, accent)
            .elevation(Elevation::E1)
            .translate(Vec2::new(offset, 0.0))
            .transition_with((!self.dragging).then_some(Transition::Motion(MotionClass::Micro)));
        if self.disabled {
            thumb = thumb.hit_test(false);
        } else {
            thumb = thumb.hover(|r| r.scale(1.15)).active(|r| r.scale(1.25));
            let step_action = |steps: f32| {
                move |cx: &mut EventCx<'_>| {
                    set_value(&view, cx, |s, v| s.stepped(v, steps));
                }
            };
            slider = slider
                .key_context("Slider")
                .focusable()
                .on_pointer_down(move |ev, cx| {
                    let track = cx.bounds();
                    let x = cx.layout_position(ev.position).x;
                    let before = *view.read(cx).value.read(cx);
                    view.update(cx, |s, _| s.origin = Some(before));
                    set_value(&view, cx, |s, _| s.snap(s.value_at(x, track)));
                })
                .on_drag(move |ev, cx| {
                    if !view.is_alive(cx) {
                        return;
                    }
                    let track = cx.bounds();
                    let thumb = cx.element_id().child("thumb");
                    let x = cx.layout_position(ev.position).x;
                    match ev.phase {
                        DragPhase::Start | DragPhase::Move => {
                            view.update(cx, |s, vcx| {
                                if !s.dragging {
                                    s.dragging = true;
                                    vcx.notify();
                                }
                            });
                            set_value(&view, cx, |s, _| s.value_at(x, track));
                        }
                        DragPhase::End => {
                            view.update(cx, |s, vcx| {
                                s.dragging = false;
                                vcx.notify();
                            });
                            set_value(&view, cx, |s, v| s.snap(v));
                            cx.set_translate_velocity(thumb, Vec2::new(ev.velocity.x, 0.0));
                        }
                        DragPhase::Cancel => {
                            let origin = view.update(cx, |s, vcx| {
                                s.dragging = false;
                                vcx.notify();
                                s.origin.take()
                            });
                            if let Some(v) = origin {
                                set_value(&view, cx, |_, _| v);
                            }
                        }
                    }
                })
                .on_action(actions::INCREMENT, step_action(1.0))
                .on_action(actions::DECREMENT, step_action(-1.0))
                .on_action(actions::INCREMENT_LARGE, step_action(10.0))
                .on_action(actions::DECREMENT_LARGE, step_action(-10.0))
                .on_action(actions::MIN, move |cx| set_value(&view, cx, |s, _| s.min))
                .on_action(actions::MAX, move |cx| set_value(&view, cx, |s, _| s.max));
        }
        slider = self.semantics(cx).apply(slider);
        if !self.disabled {
            slider = slider.on_set_value(move |req, cx| {
                if let ValueRequest::Number(v) = req {
                    #[allow(clippy::cast_possible_truncation)]
                    let v = *v as f32;
                    set_value(&view, cx, |s, _| s.snap(v));
                }
            });
        }
        slider = slider.child(thumb);
        let mut el = if self.show_value {
            div()
                .name("slider-row")
                .flex_row()
                .items_center()
                .gap(metrics(&theme).gap)
                .child(slider)
                .child(self.readout(&theme, value))
        } else {
            slider
        };
        if let Some(ends) = self.end_labels(&theme) {
            el = div().name("slider-column").flex_col().child(el).child(ends);
        }
        style::disabled(el, self.disabled)
    }
}
