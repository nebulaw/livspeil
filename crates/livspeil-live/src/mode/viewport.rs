// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Debug canvas's viewport bar (A29 slice 7): a strip at the top of
//! the canvas, like a 3D viewport's header, with the viewport options
//! (how the canvas is used and drawn), the emulated screen and the view.
//! "Tools" are kept for the real tools Livspeil will have later.
//!
//! The options so far: **Pick** (a press on the frame selects the window
//! under it in the inspector instead of reaching it), **Lock input**
//! (nothing reaches the desktop or its apps: the pointer on the frame,
//! every key but the Debug mode's own) and **Lock view** (no zoom or pan
//! by gesture). They act in one place, the canvas's input filter
//! (`super::gestures`), and all turn off when the mode closes.

use livspeil_ui_core::{App, Element, Model, Render, View, ViewContext, div, text};
use livspeil_ui_theme::Theme;
use livspeil_ui_widgets::{Button, DockView, Env, IconButton, Select};

use super::canvas::{self, Framing, Look};
use crate::Live;
use crate::drawing::{Drawing, Windows};

/// The viewport bar's height.
pub const VIEWPORT_BAR: f32 = 36.0;

/// What the viewport options are set to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ViewportOptions {
    pub(super) pick: bool,
    pub(super) lock_input: bool,
    pub(super) lock_view: bool,
}

impl ViewportOptions {
    /// Whether a press, a move or a scroll on the frame stops at the canvas.
    pub(super) fn holds_pointer(self) -> bool {
        self.pick || self.lock_input
    }
}

/// One viewport option. Pick and the input and view locks are the
/// canvas's ([`ViewportOptions`]); the layout and key locks are Live's,
/// which enforces them (the desktop refuses layout changes, the key
/// routing passes Live's keys on).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Setting {
    Pick,
    LockInput,
    LockView,
    LockLayout,
    LockKeys,
}

impl Setting {
    const ALL: [Setting; 5] = [
        Setting::Pick,
        Setting::LockInput,
        Setting::LockView,
        Setting::LockLayout,
        Setting::LockKeys,
    ];

    /// Its Boxicons name in the core set (`basic/` off, `filled/` on).
    fn icon(self) -> &'static str {
        match self {
            Setting::Pick => "bx-cursor-click",
            Setting::LockInput => "bx-lock",
            Setting::LockView => "bx-pin",
            Setting::LockLayout => "bx-layout",
            Setting::LockKeys => "bx-keyboard",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Setting::Pick => "Pick",
            Setting::LockInput => "Lock input",
            Setting::LockView => "Lock view",
            Setting::LockLayout => "Lock layout",
            Setting::LockKeys => "Lock desktop keys",
        }
    }

    fn get(self, options: ViewportOptions, live: &Live) -> bool {
        match self {
            Setting::Pick => options.pick,
            Setting::LockInput => options.lock_input,
            Setting::LockView => options.lock_view,
            Setting::LockLayout => live.desktop().layout_locked(),
            Setting::LockKeys => live.keys_locked(),
        }
    }

    /// The canvas's flag for this option; `None` for Live's locks.
    fn flag(self, options: &mut ViewportOptions) -> Option<&mut bool> {
        match self {
            Setting::Pick => Some(&mut options.pick),
            Setting::LockInput => Some(&mut options.lock_input),
            Setting::LockView => Some(&mut options.lock_view),
            Setting::LockLayout | Setting::LockKeys => None,
        }
    }

    fn flip(self, app: &mut App, options: Model<ViewportOptions>, live: Model<Live>) {
        match self {
            Setting::LockLayout => live.update(app, |live, cx| {
                let on = !live.desktop().layout_locked();
                live.set_layout_locked(on);
                cx.notify();
            }),
            Setting::LockKeys => live.update(app, |live, cx| {
                let on = !live.keys_locked();
                live.set_keys_locked(on);
                cx.notify();
            }),
            _ => options.update(app, |options, cx| {
                if let Some(flag) = self.flag(options) {
                    *flag = !*flag;
                    tracing::info!(
                        option = self.label(),
                        on = *flag,
                        "debug viewport option changed"
                    );
                    cx.notify();
                }
            }),
        }
    }
}

/// The bar's state and the views it shows.
pub(super) struct ViewportBar {
    options: Model<ViewportOptions>,
    /// How the windows are drawn while the mode is open, as last chosen
    /// (kept between openings), and the stage's drawing it is applied to.
    chosen: Model<Drawing>,
    drawing: Model<Drawing>,
    /// For the options' tooltips.
    env: Env,
    look: Model<Look>,
    dock: View<DockView>,
    live: Model<Live>,
    /// The emulated resolution and scale, as chosen (0: the real one's).
    emulate: [Model<Option<usize>>; 2],
    screen: [View<Select>; 2],
}

impl ViewportBar {
    pub(super) fn new(
        app: &mut App,
        env: &Env,
        live: Model<Live>,
        look: Model<Look>,
        dock: View<DockView>,
        drawing: Model<Drawing>,
    ) -> Self {
        let emulate = [app.new_model(Some(0_usize)), app.new_model(Some(0_usize))];
        let resolutions = std::iter::once("This screen".to_owned()).chain(
            crate::screen::PRESETS
                .iter()
                .map(|(w, h)| format!("{w} x {h}")),
        );
        let scales = std::iter::once("Its scale".to_owned())
            .chain(crate::screen::SCALES.iter().map(|s| format!("{s}x")));
        let screen = [
            app.new_view(
                Select::new(env, emulate[0], resolutions)
                    .label("Emulated resolution")
                    .width(132.0)
                    .name("debug-resolution"),
            ),
            app.new_view(
                Select::new(env, emulate[1], scales)
                    .label("Emulated scale")
                    .width(104.0)
                    .name("debug-scale"),
            ),
        ];
        for model in emulate {
            app.observe(model.id(), move |app| emulate_screen(app, live, emulate));
        }
        ViewportBar {
            options: app.new_model(ViewportOptions::default()),
            chosen: app.new_model(Drawing::default()),
            drawing,
            env: env.clone(),
            look,
            dock,
            live,
            emulate,
            screen,
        }
    }

    /// The options' model.
    pub(super) fn options(&self) -> Model<ViewportOptions> {
        self.options
    }

    /// The mode opened: the windows drawn as last chosen.
    pub(super) fn opened(&self, app: &mut App) {
        let chosen = *self.chosen.read(app);
        set_drawing(app, self.drawing, chosen);
    }

    /// The mode closed: every option and lock off, the real screen back,
    /// the windows drawn in full (the choice is kept for the next opening).
    pub(super) fn closed(&self, app: &mut App) {
        set_drawing(app, self.drawing, Drawing::default());
        self.options.update(app, |options, cx| {
            if *options != ViewportOptions::default() {
                *options = ViewportOptions::default();
                cx.notify();
            }
        });
        self.live.update(app, |live, cx| {
            if live.desktop().layout_locked() || live.keys_locked() {
                live.set_layout_locked(false);
                live.set_keys_locked(false);
                cx.notify();
            }
        });
        for model in self.emulate {
            model.update(app, |chosen, cx| {
                if *chosen != Some(0) {
                    *chosen = Some(0);
                    cx.notify();
                }
            });
        }
    }

    /// An option's toggle: the outline icon while off, the filled one on
    /// a lighter pill while on; its label is the tooltip.
    fn toggle(&self, setting: Setting, on: bool, theme: &Theme) -> Element {
        let (options, live) = (self.options, self.live);
        self.icon_toggle(setting.icon(), setting.label(), on)
            .on_click(move |_, cx| setting.flip(cx, options, live))
            .render(theme)
    }

    /// How windows are drawn: one of four, and labels on or off.
    fn drawing_toggles(&self, chosen: Drawing, theme: &Theme) -> Vec<Element> {
        let (store, shown) = (self.chosen, self.drawing);
        let choose = move |app: &mut App, f: &dyn Fn(&mut Drawing)| {
            let mut next = *store.read(app);
            f(&mut next);
            tracing::info!(drawing = ?next, "debug window drawing changed");
            store.update(app, |d, cx| {
                *d = next;
                cx.notify();
            });
            set_drawing(app, shown, next);
        };
        let choose = std::rc::Rc::new(choose);
        let mut toggles: Vec<Element> = Windows::ALL
            .into_iter()
            .map(|windows| {
                let (icon, label) = match windows {
                    Windows::Full => ("bx-window", "Windows in full"),
                    Windows::Content => ("bx-image", "Window content only"),
                    Windows::Outlines => ("bx-border-outer", "Window outlines"),
                    Windows::Hidden => ("bx-eye-slash", "Windows hidden"),
                };
                let choose = choose.clone();
                self.icon_toggle(icon, label, chosen.windows == windows)
                    .on_click(move |_, cx| choose(cx, &|d| d.windows = windows))
                    .render(theme)
            })
            .collect();
        toggles.push(
            self.icon_toggle("bx-tag", "Window labels", chosen.labels)
                .on_click(move |_, cx| choose(cx, &|d| d.labels = !d.labels))
                .render(theme),
        );
        toggles
    }

    /// An icon toggle: the outline icon off, the filled one on, its label
    /// the tooltip.
    fn icon_toggle(&self, icon: &str, label: &'static str, on: bool) -> IconButton {
        IconButton::new(format!("basic/{icon}"), label)
            .toggled_icon(format!("filled/{icon}"))
            .toggle(on)
            .tooltip(&self.env)
    }

    /// How far the canvas is zoomed, with Fit and 100%.
    fn zoom(&self, cx: &mut ViewContext<'_, Self>, theme: &Theme) -> Element {
        let framing = self.look.read(cx).framing;
        let viewport = cx.viewport();
        let area = canvas::area(cx, self.dock, viewport);
        let percent = (framing.zoom(area, stage(cx, self.live)) * 100.0).round();
        let (look, dock, live) = (self.look, self.dock, self.live);
        div()
            .name("debug-zoom")
            .flex_row()
            .items_center()
            .gap(4.0)
            .child(
                text(format!("{percent}%"))
                    .name("debug-zoom-level")
                    .font_size(12.0)
                    .text_color(theme.colors().text_secondary),
            )
            .child(
                Button::new("Fit")
                    .ghost()
                    .disabled(framing == Framing::Fit)
                    .on_click(move |_, cx| {
                        let stage = stage(cx, live);
                        canvas::change(cx, look, dock, stage, false, |f, _, _| {
                            *f = Framing::Fit;
                        });
                    })
                    .render(theme)
                    .name("debug-fit"),
            )
            .child(
                Button::new("100%")
                    .ghost()
                    .on_click(move |_, cx| {
                        let stage = stage(cx, live);
                        canvas::change(cx, look, dock, stage, false, |f, area, stage| {
                            f.actual_size(area, stage);
                        });
                    })
                    .render(theme)
                    .name("debug-actual"),
            )
    }
}

impl Render for ViewportBar {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let options = *self.options.read(cx);
        let chosen = *self.chosen.read(cx);
        let colors = *theme.colors();
        let divider = || div().w(1.0).h(18.0).bg(colors.edge_unfocused);
        let live = self.live.read(cx);
        let on = Setting::ALL.map(|s| (s, s.get(options, live)));
        div()
            .name("debug-viewport-bar")
            .w_full()
            .h_full()
            .flex_row()
            .items_center()
            .gap(4.0)
            .px(12.0)
            .children(on.map(|(s, on)| self.toggle(s, on, &theme)))
            .child(divider())
            .children(self.drawing_toggles(chosen, &theme))
            .child(divider())
            .child(Element::view(&self.screen[0]))
            .child(Element::view(&self.screen[1]))
            .child(div().grow())
            .child(self.zoom(cx, &theme))
    }
}

/// The desktop's screen, logical: the stage's size on the canvas.
pub(super) fn stage(app: &App, live: Model<Live>) -> livspeil_ui_layout::Size {
    live.read(app).screen(app.viewport(), app.scale_factor()).0
}

/// Lay the desktop out for the resolution and scale chosen (index 0 of
/// each: the real screen's).
fn emulate_screen(app: &mut App, live: Model<Live>, chosen: [Model<Option<usize>>; 2]) {
    let pick = |model: Model<Option<usize>>, app: &App| {
        (*model.read(app)).filter(|&i| i > 0).map(|i| i - 1)
    };
    let emulated = crate::screen::Emulated {
        resolution: pick(chosen[0], app).and_then(|i| crate::screen::PRESETS.get(i).copied()),
        scale: pick(chosen[1], app).and_then(|i| crate::screen::SCALES.get(i).copied()),
    };
    live.update(app, |live, cx| {
        let before = live.emulated();
        live.set_emulated(Some(emulated));
        if live.emulated() != before {
            cx.notify();
        }
    });
}

/// Draw the stage's windows as `drawing` says (unchanged: no redraw).
fn set_drawing(app: &mut App, model: Model<Drawing>, drawing: Drawing) {
    model.update(app, |d, cx| {
        if *d != drawing {
            *d = drawing;
            cx.notify();
        }
    });
}
