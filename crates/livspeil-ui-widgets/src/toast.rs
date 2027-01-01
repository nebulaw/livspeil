// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`Toasts`]: a stack of transient notifications in a corner of the
//! window.

use std::rc::Rc;
use std::time::Duration;

use livspeil_ui_core::{
    App, Element, ElementId, Render, SharedString, View, ViewContext, actions as core, div, icon,
    text,
};
use livspeil_ui_layout::{Rect, Vec2};
use livspeil_ui_theme::{Color, MotionClass, MotionSpec, PropertyKind, Theme, ToastStyle};

use crate::button::Button;
use crate::env::{Env, LEAVE_TIME, LayerBuilder, OverlayKey, OverlayKind};
use crate::icon_button::IconButton;
use crate::semantics::{Role, Semantics};
use crate::style::{self, metrics};

/// Most action buttons a toast has.
pub const MAX_ACTIONS: usize = 2;

/// How long a toast stays by default.
pub const TOAST_DURATION: Duration = Duration::from_secs(4);
/// Most toasts shown at once; the oldest leaves when another arrives.
pub const MAX_TOASTS: usize = 4;
/// How far a toast slides in from the right (px).
const SLIDE: f32 = 24.0;
/// The cross of the close button.
const CLOSE_ICON: &str = "basic/bx-x";
/// Key of the stack's root element in the overlay layer.
const STACK_KEY: &str = "toasts";

/// How a toast is meant; sets its icon and the icon's color, unless it has
/// an icon of its own ([`Toast::icon`]), and how it is announced (danger toasts are alerts, the others polite status
/// messages).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum ToastTone {
    /// Neutral information; its icon is grey.
    #[default]
    Info,
    /// Something worked.
    Success,
    /// Something needs attention.
    Warning,
    /// Something failed.
    Danger,
}

impl ToastTone {
    fn color(self, theme: &Theme) -> Color {
        let c = theme.colors();
        match self {
            ToastTone::Info => c.text_secondary,
            ToastTone::Success => c.success,
            ToastTone::Warning => c.warning,
            ToastTone::Danger => c.danger,
        }
    }

    fn icon(self) -> &'static str {
        match self {
            ToastTone::Info => "filled/bx-info-circle",
            ToastTone::Success => "filled/bx-check-circle",
            ToastTone::Warning => "filled/bx-alert-triangle",
            ToastTone::Danger => "filled/bx-alert-octagon",
        }
    }
}

/// Identifies a shown toast.
pub type ToastId = u64;

type ActionFn = Rc<dyn Fn(&mut App)>;

/// A notification to show with [`Toasts::show`].
#[derive(Clone)]
pub struct Toast {
    title: Option<SharedString>,
    message: SharedString,
    tone: ToastTone,
    /// The tone's unless set.
    icon: Option<SharedString>,
    duration: Option<Duration>,
    /// What it is about, if another about the same is not to stand beside it.
    about: Option<SharedString>,
    /// At most [`MAX_ACTIONS`] buttons, in the order given.
    actions: Vec<(SharedString, ActionFn)>,
}

impl std::fmt::Debug for Toast {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Toast")
            .field("title", &self.title)
            .field("message", &self.message)
            .field("tone", &self.tone)
            .field("duration", &self.duration)
            .finish_non_exhaustive()
    }
}

impl Toast {
    /// A toast with `message`, dismissed after [`TOAST_DURATION`].
    #[must_use]
    pub fn new(message: impl Into<SharedString>) -> Self {
        Toast {
            title: None,
            message: message.into(),
            tone: ToastTone::Info,
            icon: None,
            duration: Some(TOAST_DURATION),
            about: None,
            actions: Vec::new(),
        }
    }

    /// A bold first line.
    #[must_use]
    pub fn title(mut self, t: impl Into<SharedString>) -> Self {
        self.title = Some(t.into());
        self
    }

    /// The tone.
    #[must_use]
    pub fn tone(mut self, t: ToastTone) -> Self {
        self.tone = t;
        self
    }

    /// An icon of the set that says what it is about (`filled/bx-layout`),
    /// in the tone's color, instead of the tone's own.
    #[must_use]
    pub fn icon(mut self, name: impl Into<SharedString>) -> Self {
        self.icon = Some(name.into());
        self
    }

    /// How long it stays (the countdown pauses while the pointer is over
    /// it or focus is on its buttons).
    #[must_use]
    pub fn duration(mut self, d: Duration) -> Self {
        self.duration = Some(d);
        self
    }

    /// It is about `subject`: it takes the place of one about the same that
    /// is still shown, and is not shown again while that says the same.
    #[must_use]
    pub fn about(mut self, subject: impl Into<SharedString>) -> Self {
        self.about = Some(subject.into());
        self
    }

    /// Stay until dismissed.
    #[must_use]
    pub fn sticky(mut self) -> Self {
        self.duration = None;
        self
    }

    /// An action button (for example Undo): runs `f` and dismisses the
    /// toast. A second call adds a second button after the first (a
    /// choice, such as "Restart now" and "Later"); past
    /// [`MAX_ACTIONS`] the call does nothing.
    #[must_use]
    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        f: impl Fn(&mut App) + 'static,
    ) -> Self {
        if self.actions.len() < MAX_ACTIONS {
            self.actions.push((label.into(), Rc::new(f)));
        }
        self
    }

    /// Semantics: `Alert` for danger, else `Status`; named by the title or
    /// message, described by the message when there is a title.
    #[must_use]
    pub fn semantics(&self) -> Semantics {
        let role = if self.tone == ToastTone::Danger {
            Role::Alert
        } else {
            Role::Status
        };
        Semantics::new(role).label(&*self.title.clone().unwrap_or_else(|| self.message.clone()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    /// Rendered once in the hidden look.
    Entering,
    Shown,
    /// Animating out (seconds so far).
    Leaving(f32),
}

struct Item {
    id: ToastId,
    toast: Toast,
    /// Seconds left; `None` for sticky toasts.
    remaining: Option<f32>,
    phase: Phase,
}

/// The toast stack: a view in the overlay layer, created once per app with
/// [`Toasts::new`].
///
/// - New toasts slide in from the right edge and fade in at the bottom of
///   the stack (the newest is lowest); the others move up with the
///   standard spring. Leaving toasts fade and slide out. Under Reduce
///   Motion the movement is instant and only the fades remain.
/// - Each timed toast counts down its [`Toast::duration`] with the frame
///   clock; the countdown pauses while the pointer is over the toast or
///   focus is on one of its buttons, and resumes afterwards. Sticky toasts
///   stay until dismissed.
/// - Dismiss with the close button (`Dismiss`), Escape while focus is in a
///   toast, [`Toasts::dismiss`] or [`Toasts::clear`]; an action button (at
///   most [`MAX_ACTIONS`]) runs its callback and dismisses.
/// - At most [`MAX_TOASTS`] are shown; the oldest leaves first. Of those
///   [`Toast::about`] one thing there is one.
/// - For assistive technology each toast is a live region: `Status`
///   (polite), or `Alert` (assertive) for danger.
///
/// Toasts are named `toast` (key `toast-<id>`), action buttons
/// `toast-action:<id>` and `toast-action-2:<id>`, buttons `button:<action>`
/// and `icon-button:Dismiss`. While any timed toast is on screen the
/// stack renders every frame; with none it is idle.
pub struct Toasts {
    env: Env,
    items: Vec<Item>,
    next_id: ToastId,
    /// Kept free below them.
    floor: f32,
}

impl std::fmt::Debug for Toasts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Toasts")
            .field("count", &self.items.len())
            .finish_non_exhaustive()
    }
}

impl Toasts {
    /// Create the stack and mount it in the overlay layer of `env`.
    pub fn new(env: &Env, app: &mut App) -> View<Toasts> {
        let view = app.new_view(Toasts {
            env: env.clone(),
            items: Vec::new(),
            next_id: 1,
            floor: 0.0,
        });
        let build: LayerBuilder = Rc::new(move |_, _| vec![Element::view(&view).key(STACK_KEY)]);
        env.show_overlay(
            app,
            OverlayKey::Popup(view.id()),
            OverlayKind::Layer(build, None),
        );
        view
    }

    /// Stand on what is `floor` high at the bottom of the window.
    pub fn set_floor(view: View<Toasts>, app: &mut App, floor: f32) {
        view.update(app, |t, cx| {
            if t.floor != floor {
                t.floor = floor;
                cx.notify();
            }
        });
    }

    /// Show `toast`; returns its id, or that of the one that says the same
    /// already ([`Toast::about`]).
    pub fn show(view: View<Toasts>, app: &mut App, toast: Toast) -> ToastId {
        view.update(app, |t, cx| {
            if let Some(shown) = toast.about.as_deref().and_then(|a| t.about(a)) {
                if shown.toast.message == toast.message {
                    return shown.id;
                }
                shown.phase = Phase::Leaving(0.0);
            }
            let id = t.next_id;
            t.next_id += 1;
            t.items.push(Item {
                id,
                remaining: toast.duration.map(|d| d.as_secs_f32()),
                toast,
                phase: Phase::Entering,
            });
            // Too many: the oldest still-visible toasts leave.
            let live: Vec<usize> = t
                .items
                .iter()
                .enumerate()
                .filter(|(_, i)| !matches!(i.phase, Phase::Leaving(_)))
                .map(|(k, _)| k)
                .collect();
            let extra = live.len().saturating_sub(MAX_TOASTS);
            for k in live.into_iter().take(extra) {
                t.items[k].phase = Phase::Leaving(0.0);
            }
            cx.notify();
            id
        })
    }

    /// Dismiss toast `id` (it fades out). Unknown ids are ignored.
    pub fn dismiss(view: View<Toasts>, app: &mut App, id: ToastId) {
        view.update(app, |t, cx| {
            if let Some(i) = t.items.iter_mut().find(|i| i.id == id)
                && !matches!(i.phase, Phase::Leaving(_))
            {
                i.phase = Phase::Leaving(0.0);
                cx.notify();
            }
        });
    }

    /// Dismiss the toast about `subject` ([`Toast::about`]), if one is shown.
    pub fn dismiss_about(view: View<Toasts>, app: &mut App, subject: &str) {
        view.update(app, |t, cx| {
            if let Some(shown) = t.about(subject) {
                shown.phase = Phase::Leaving(0.0);
                cx.notify();
            }
        });
    }

    /// The toast about `subject` that is not leaving.
    fn about(&mut self, subject: &str) -> Option<&mut Item> {
        self.items.iter_mut().find(|i| {
            i.toast.about.as_deref() == Some(subject) && !matches!(i.phase, Phase::Leaving(_))
        })
    }

    /// Dismiss every toast.
    pub fn clear(view: View<Toasts>, app: &mut App) {
        view.update(app, |t, cx| {
            for i in &mut t.items {
                if !matches!(i.phase, Phase::Leaving(_)) {
                    i.phase = Phase::Leaving(0.0);
                }
            }
            cx.notify();
        });
    }

    /// Ids of the toasts that have not started leaving, oldest first.
    #[must_use]
    pub fn active(&self) -> Vec<ToastId> {
        self.items
            .iter()
            .filter(|i| !matches!(i.phase, Phase::Leaving(_)))
            .map(|i| i.id)
            .collect()
    }

    /// Seconds left of toast `id` (`None` if unknown or sticky).
    #[must_use]
    pub fn remaining(&self, id: ToastId) -> Option<f32> {
        self.items.iter().find(|i| i.id == id)?.remaining
    }

    /// Size of a toast in `theme` (text measured and wrapped).
    fn measure(&self, theme: &Theme, width: f32, toast: &Toast) -> Measured {
        let m = metrics(theme);
        let look = theme.tokens.components.toast;
        // One action sits beside the text; two go in a row under it, so
        // the text keeps the width.
        let action_w: f32 = if stacked(toast) {
            0.0
        } else {
            toast
                .actions
                .iter()
                .map(|(l, _)| {
                    style::measure_text(&self.env, theme, l, m.font, 500.0).0
                        + 2.0 * m.pad_x
                        + look.content_gap
                })
                .sum()
        };
        let icon_w = if look.icon {
            look.icon_size + look.content_gap
        } else {
            0.0
        };
        // The row's gaps: before the room that is left over, and after it.
        let close_w = close_slot(&look) + 2.0 * look.content_gap;
        let text_w = (width - 2.0 * look.pad_x - icon_w - action_w - close_w).max(0.0);
        let words = Words::new(&look, m.font);
        let mut h = 0.0;
        if let Some(t) = &toast.title {
            h +=
                style::measure_wrapped(&self.env, theme, t, words.title, look.title_weight, text_w);
            h += look.title_gap;
        }
        h += style::measure_wrapped(
            &self.env,
            theme,
            &toast.message,
            words.description,
            look.description_weight,
            text_w,
        );
        if stacked(toast) {
            h += look.actions_gap + m.height;
        }
        Measured {
            text: (text_w, h),
            height: h.max(m.height) + 2.0 * look.pad_y,
        }
    }
}

/// The sizes of a toast's words.
#[derive(Clone, Copy)]
struct Words {
    title: f32,
    description: f32,
}

impl Words {
    /// As `look` says, else the density's text size, `font`.
    fn new(look: &ToastStyle, font: f32) -> Self {
        Words {
            title: look.title_size.unwrap_or(font),
            description: look.description_size.unwrap_or(font),
        }
    }
}

/// The room the close button has in a toast's row: a little more than its
/// cross, so by default it mirrors the icon.
fn close_slot(look: &ToastStyle) -> f32 {
    look.close_size + 4.0
}

/// How large a toast is.
#[derive(Clone, Copy)]
struct Measured {
    /// Its words, with the row of actions under them.
    text: (f32, f32),
    /// All of it, padding included.
    height: f32,
}

/// Whether `toast`'s buttons go in a row under its text (it has two).
fn stacked(toast: &Toast) -> bool {
    toast.actions.len() > 1
}

/// The name of a toast's action button `i` (from 0): `toast-action:<id>`
/// for the first, `toast-action-2:<id>` for the second.
fn action_name(i: usize, id: ToastId) -> String {
    if i == 0 {
        format!("toast-action:{id}")
    } else {
        format!("toast-action-{}:{id}", i + 1)
    }
}

/// The icon of `toast`, centred on a line of text `line` px high:
/// decorative, the words say it too.
fn mark(toast: &Toast, size: f32, line: f32, theme: &Theme) -> Element {
    let name = toast
        .icon
        .clone()
        .unwrap_or_else(|| toast.tone.icon().into());
    div()
        .key("mark")
        .size(size, line)
        .style(|s| s.flex_shrink = 0.0)
        .flex_row()
        .items_center()
        .hit_test(false)
        .child(
            icon(name)
                .key("icon")
                .size(size, size)
                .style(|s| s.flex_shrink = 0.0)
                .text_color(toast.tone.color(theme))
                .hit_test(false),
        )
}

/// `button` centred on a `slot` (its room, and the first line's height)
/// beside words `text` px high.
fn on_first_line(button: Element, slot: (f32, f32), text: f32) -> Element {
    div()
        .key("corner")
        .h(text)
        .style(|s| s.flex_shrink = 0.0)
        .child(
            div()
                .key("line")
                .size(slot.0, slot.1)
                .flex_row()
                .items_center()
                .justify_center()
                .child(button.style(|s| s.flex_shrink = 0.0)),
        )
}

fn dismiss_action(view: View<Toasts>, id: ToastId) -> impl Fn(&mut livspeil_ui_core::EventCx<'_>) {
    move |cx| Toasts::dismiss(view, cx, id)
}

impl Render for Toasts {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let view = cx.view();
        let theme = cx.theme().clone();
        let m = metrics(&theme);
        let c = theme.colors();
        let vp = cx.viewport();
        let dt = cx.frame_delta();
        let instant = matches!(
            cx.motion()
                .resolve(None, MotionClass::Standard, PropertyKind::Appearance),
            MotionSpec::Instant
        );
        let pointer = cx.pointer_position();
        let look = theme.tokens.components.toast;
        let width = look.width.min(vp.width - 2.0 * look.margin).max(200.0);
        let x = vp.width - look.margin - width;
        let words = Words::new(&look, m.font);
        let sizes: Vec<Measured> = self
            .items
            .iter()
            .map(|i| self.measure(&theme, width, &i.toast))
            .collect();
        // Where each toast rests (the tree cannot be queried while
        // rendering, so hover is the pointer against these rectangles).
        let mut rects = vec![Rect::ZERO; self.items.len()];
        let mut lift = 0.0;
        for k in (0..self.items.len()).rev() {
            let h = sizes[k].height;
            rects[k] = Rect::new(x, vp.height - self.floor - look.margin - h - lift, width, h);
            lift += h + look.gap;
        }
        // The look of this render (before the phases advance below).
        let looks: Vec<Phase> = self.items.iter().map(|i| i.phase).collect();

        // Advance: timers (paused under the pointer or focus), exits.
        let mut again = false;
        for (k, item) in self.items.iter_mut().enumerate() {
            match item.phase {
                Phase::Entering => {
                    item.phase = Phase::Shown;
                    again = true;
                }
                Phase::Shown => {
                    if let Some(rem) = &mut item.remaining {
                        let paused = pointer.is_some_and(|p| rects[k].contains(p))
                            || (0..MAX_ACTIONS)
                                .any(|i| self.env.is_focused(cx, &action_name(i, item.id)))
                            || self.env.is_focused(cx, &format!("toast-close:{}", item.id));
                        if !paused {
                            *rem -= dt;
                            if *rem <= 0.0 {
                                item.phase = Phase::Leaving(0.0);
                            }
                        }
                        again = true;
                    }
                }
                Phase::Leaving(t) => {
                    item.phase = Phase::Leaving(t + dt);
                    again = true;
                }
            }
        }
        let keep: Vec<bool> = self
            .items
            .iter()
            .map(|i| match i.phase {
                Phase::Leaving(t) => !(instant || t >= LEAVE_TIME),
                _ => true,
            })
            .collect();
        let mut k = 0;
        self.items.retain(|_| {
            k += 1;
            keep[k - 1]
        });
        if again {
            cx.notify();
        }
        // Items that were removed are not drawn (their looks are dropped
        // with them).
        let looks: Vec<Phase> = looks
            .into_iter()
            .zip(&keep)
            .filter_map(|(l, k)| k.then_some(l))
            .collect();
        let sizes: Vec<Measured> = sizes
            .into_iter()
            .zip(&keep)
            .filter_map(|(r, k)| k.then_some(r))
            .collect();
        let mut root = div()
            .name("toast-stack")
            .absolute(Rect::new(0.0, 0.0, vp.width, vp.height))
            .hit_test(false)
            .semantics(|s| s.role(livspeil_ui_core::Role::Group).label("Notifications"));
        // The newest toast is lowest; older ones are offset upwards.
        let mut lift = 0.0;
        for (k, item) in self.items.iter().enumerate().rev() {
            let Measured {
                text: (text_w, text_h),
                height: h,
            } = sizes[k];
            let hidden = !matches!(looks[k], Phase::Shown);
            let leaving = matches!(looks[k], Phase::Leaving(_));
            let id = item.id;
            let t = &item.toast;
            let sem = t.semantics();
            // The icon and the close button stand beside the first line,
            // however many follow.
            let (first, weight) = if t.title.is_some() {
                (words.title, look.title_weight)
            } else {
                (words.description, look.description_weight)
            };
            let line = style::measure_text(&self.env, &theme, "X", first, weight).1;
            let mut col = div()
                .key("text")
                .flex_col()
                .w(text_w)
                .style(|s| s.flex_shrink = 0.0);
            if let Some(title) = &t.title {
                col = col.child(
                    text(title.clone())
                        .key("title")
                        .font_size(words.title)
                        .font_weight(look.title_weight)
                        .style(|s| {
                            use livspeil_ui_layout::style::LengthPercentageAuto;
                            s.margin.bottom = LengthPercentageAuto::length(look.title_gap);
                        })
                        .text_color(c.text_primary)
                        .hit_test(false),
                );
            }
            col = col.child(
                text(t.message.clone())
                    .key("message")
                    .font_size(words.description)
                    .font_weight(look.description_weight)
                    .text_color(if t.title.is_some() {
                        c.text_secondary
                    } else {
                        c.text_primary
                    })
                    .hit_test(false),
            );
            let buttons: Vec<Element> = t
                .actions
                .iter()
                .enumerate()
                .map(|(i, (label, f))| {
                    let f = f.clone();
                    Button::new(label.clone())
                        .ghost()
                        .disabled(leaving)
                        .on_click(move |_, cx| {
                            f(cx);
                            Toasts::dismiss(view, cx, id);
                        })
                        .render(&theme)
                        .keeps_focus()
                        .name(action_name(i, id))
                        .key(if i == 0 {
                            "action".to_owned()
                        } else {
                            format!("action-{}", i + 1)
                        })
                })
                .collect();
            // One action beside the text, two in a row under it (the first
            // button's text lined up with the message).
            let beside = if stacked(t) {
                let (gap, pad) = (look.actions_gap, m.pad_x);
                let mut row = div().key("actions").flex_row().gap(4.0).style(move |s| {
                    use livspeil_ui_layout::style::LengthPercentageAuto;
                    s.margin.top = LengthPercentageAuto::length(gap);
                    s.margin.left = LengthPercentageAuto::length(-pad);
                });
                for b in buttons {
                    row = row.child(b);
                }
                col = col.child(row);
                None
            } else {
                Some(buttons)
            };
            let mut el = div()
                .key(format!("toast-{id}"))
                .name("toast")
                // It is answered in passing: the keyboard stays with the work.
                .keeps_focus()
                .absolute(Rect::new(
                    x,
                    vp.height - self.floor - look.margin - h,
                    width,
                    h,
                ))
                .flex_row()
                .items_center()
                .gap(look.content_gap)
                .px(look.pad_x)
                .rounded(look.radius)
                .material(livspeil_ui_theme::Material::Glass)
                .opacity(if hidden { 0.0 } else { 1.0 })
                .translate(Vec2::new(if hidden { SLIDE } else { 0.0 }, -lift))
                .transition(MotionClass::Standard)
                .child(
                    div()
                        .key("about")
                        .flex_row()
                        .gap(look.content_gap)
                        .style(|s| {
                            s.flex_shrink = 0.0;
                            s.align_items = livspeil_ui_layout::style::AlignItems::START;
                        })
                        .children(look.icon.then(|| mark(t, look.icon_size, line, &theme)))
                        .child(col),
                );
            el = el.child(div().grow().hit_test(false));
            if let Some(buttons) = beside {
                for b in buttons {
                    el = el.child(b);
                }
            }
            let close = IconButton::new(CLOSE_ICON, "Dismiss")
                .quiet()
                .icon_px(look.close_size)
                .disabled(leaving)
                .on_click(move |_, cx| Toasts::dismiss(view, cx, id))
                .render(&theme)
                .keeps_focus()
                .name(format!("toast-close:{id}"))
                .key("close");
            el = el.child(on_first_line(close, (close_slot(&look), line), text_h));
            el = sem.apply(el);
            if let Some(msg) = t.title.as_ref().map(|_| t.message.clone()) {
                el = el.semantics(move |s| s.description(msg.clone()));
            }
            el = if leaving {
                el.hit_test(false)
            } else {
                el.on_action(core::CANCEL, dismiss_action(view, id))
            };
            root = root.child(el);
            lift += h + look.gap;
        }
        root
    }
}

/// The element id a toast has (for tests and hosts), if the stack is
/// mounted.
#[must_use]
pub fn toast_element(env: &Env, app: &App, id: ToastId) -> Option<ElementId> {
    env.overlay_child(app, STACK_KEY)
        .map(|s| s.child(&format!("toast-{id}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icons_of_a_toast_are_in_the_set() {
        for name in [
            ToastTone::Info.icon(),
            ToastTone::Success.icon(),
            ToastTone::Warning.icon(),
            ToastTone::Danger.icon(),
            CLOSE_ICON,
        ] {
            assert!(
                livspeil_ui_icons::IconId::from_name(name).is_some(),
                "{name}"
            );
        }
    }
}
