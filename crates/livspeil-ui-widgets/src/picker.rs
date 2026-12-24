// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`Picker`]: choose one of many by typing part of its name.

use std::rc::Rc;
use std::time::Duration;

use livspeil_ui_core::{
    Animated, App, DOUBLE_PRESS_TIME, Element, ImageData, Key, Model, MouseButton, NamedKey, Phase,
    PointerKind, Render, SharedString, View, ViewContext, div, icon, image, text,
};
use livspeil_ui_layout::style::length;
use livspeil_ui_layout::{Rect, Vec2};
use livspeil_ui_theme::{Color, MotionSpec, PickerStyle, PropertyKind, Theme};

use crate::dialog::{CURVE, Dialog, FLOAT_SCOPE};
use crate::env::Env;
use crate::scroll::ScrollView;
use crate::semantics::{Role, Semantics};
use crate::style::{self, metrics};
use crate::text_field::{FieldSize, TextField};

/// Width of a picker in a dialog; one that floats has the launcher's.
const WIDTH: f32 = 680.0;
/// Rows a picker in a dialog shows at once, unless [`Picker::set_rows`]
/// says otherwise.
const ROWS: usize = 9;
/// Height of the hairline between the query and the results.
const SEPARATOR: f32 = 1.0;
/// How long the results block takes to resize to its rows.
const HEIGHT_TIME: Duration = Duration::from_millis(180);

/// What stands before a [`PickerItem`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerIcon {
    /// An icon of the embedded set, by name, in the text's color.
    Glyph(SharedString),
    /// A picture in its own colors, such as an app's logo.
    Image(ImageData),
}

/// One thing a [`Picker`] offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerItem {
    /// What it is called.
    pub label: SharedString,
    /// What it is, shown under the label and searched too.
    pub detail: SharedString,
    /// What stands before it, if anything.
    pub icon: Option<PickerIcon>,
}

impl PickerItem {
    /// An item called `label`, described by `detail`.
    #[must_use]
    pub fn new(label: impl Into<SharedString>, detail: impl Into<SharedString>) -> Self {
        PickerItem {
            label: label.into(),
            detail: detail.into(),
            icon: None,
        }
    }

    /// Show the icon `name` (a Boxicons name) before the label.
    #[must_use]
    pub fn icon(mut self, name: impl Into<SharedString>) -> Self {
        self.icon = Some(PickerIcon::Glyph(name.into()));
        self
    }

    /// Show the picture `data` before the label.
    #[must_use]
    pub fn image(mut self, data: ImageData) -> Self {
        self.icon = Some(PickerIcon::Image(data));
        self
    }
}

/// The indices of the `items` that `query` finds, best first.
///
/// Every word of the query must be in the label or the detail, whatever the
/// case. A label that is the query comes first, then labels starting with
/// it, then labels holding every word, then the rest; each group keeps the
/// order of `items`.
#[must_use]
pub fn search(items: &[PickerItem], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut found: Vec<(u8, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| {
            let label = item.label.to_lowercase();
            let detail = item.detail.to_lowercase();
            let all = words
                .iter()
                .all(|w| label.contains(w) || detail.contains(w));
            let rank = if words.is_empty() || label == query {
                0
            } else if label.starts_with(&query) {
                1
            } else if words.iter().all(|w| label.contains(w)) {
                2
            } else {
                3
            };
            all.then_some((rank, i))
        })
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, i)| i).collect()
}

/// A source offering those of `items` that [`search`] finds.
pub fn searching(items: Vec<PickerItem>) -> impl Fn(&str) -> Vec<PickerItem> {
    move |query| {
        search(&items, query)
            .into_iter()
            .filter_map(|i| items.get(i).cloned())
            .collect()
    }
}

type SourceFn = Rc<dyn Fn(&str) -> Vec<PickerItem>>;
type PickFn = Rc<dyn Fn(&PickerItem, &mut App)>;

struct State {
    source: SourceFn,
    on_pick: PickFn,
    /// What the source offers for the query.
    matches: Vec<PickerItem>,
    /// Index into `matches`.
    highlight: usize,
    /// The match pressed last, and when.
    pressed: Option<(usize, Duration)>,
    /// Whether that press was the second of a double click.
    doubled: bool,
    /// Shown when there is no match.
    nothing: SharedString,
    /// Rows shown at once; the style's unless set.
    rows: Option<usize>,
    /// A line under the list (none when empty).
    note: SharedString,
    /// An action that closes the picker too (the key that opened it).
    close_on: Option<&'static str>,
    /// How many rows the results block has room for, tweened towards what
    /// the matches want; it counts only while it moves.
    room: Animated<f32>,
}

impl State {
    fn filter(&mut self, query: &str) {
        self.matches = (self.source)(query);
        self.highlight = 0;
        self.pressed = None;
        self.doubled = false;
    }

    /// Highlight the match at `at`, pressed at `time`; a second press on it
    /// soon after makes a double click.
    fn press(&mut self, at: usize, time: Duration) {
        self.doubled = self
            .pressed
            .is_some_and(|(was, t)| was == at && time.saturating_sub(t) <= DOUBLE_PRESS_TIME);
        self.pressed = Some((at, time));
        self.highlight = at;
    }

    /// The rows the results block wants room for: every match, up to
    /// `most`; never less than one, the empty state's.
    #[allow(clippy::cast_precision_loss)]
    fn want_room(&self, most: usize) -> f32 {
        self.matches.len().clamp(1, most.max(1)) as f32
    }
}

/// How the pickers of `theme` look.
fn look(theme: &Theme) -> &PickerStyle {
    &theme.tokens.components.picker
}

/// The distance from the start of one row to the start of the next.
fn pitch(look: &PickerStyle) -> f32 {
    look.row_height + look.row_gap
}

/// The query's size, as high as the search row: never less than a line of
/// its text.
fn query_size(theme: &Theme) -> FieldSize {
    let search = look(theme).search;
    FieldSize {
        font: search.text_size,
        height: search.height.max((search.text_size * 1.35).ceil()),
        caret: search.caret_width,
    }
}

/// The height of the note's line for the font size `font`.
fn note_height(font: f32) -> f32 {
    ((font - 1.0) * 1.35).ceil()
}

/// A modal list narrowed by typing: a query field over what its source
/// offers for it.
///
/// - Opens as a [`Dialog`] with the keyboard in the query field.
/// - The results block's height follows the matches, tweened on the
///   picker's motion scope (`[overrides.picker]` in motion.toml); the
///   opening itself is never height-animated.
/// - Up/Down and Page Up/Down move the highlight, Enter or a click chooses
///   it, Escape closes. Choosing closes the picker, returns focus to what
///   had it, then calls the callback with the item.
/// - The source is asked again at every change of the query and every time
///   the picker opens, in the order the items are shown. [`searching`] is
///   the source of a fixed list.
/// - [`Picker::float`] makes it a search panel near the top (a
///   launcher); [`Picker::set_rows`], [`Picker::set_note`] and
///   [`Picker::close_on`] change how many rows show, add a line under
///   them, and let the key that opened it close it.
///
/// The query field is named `<name>-query`, rows `<name>:<label>` and the
/// note `<name>-note`.
#[derive(Debug, Clone, Copy)]
pub struct Picker {
    parts: Parts,
    field: View<TextField>,
    name: &'static str,
}

/// What the query field's callbacks use: the state, the dialog and the list
/// it grows.
#[derive(Debug, Clone, Copy)]
struct Parts {
    state: Model<State>,
    dialog: View<Dialog>,
    list: View<ScrollView>,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("State")
            .field("matches", &self.matches.len())
            .field("highlight", &self.highlight)
            .finish_non_exhaustive()
    }
}

/// The query field over the list.
struct Body {
    picker: Picker,
}

/// The rows, rendered again when the matches or the highlight change.
struct Rows {
    picker: Picker,
}

impl Picker {
    /// A picker titled `title` over what `source` offers; `on_pick` gets the
    /// chosen item. `name` prefixes its element names.
    pub fn new(
        app: &mut App,
        env: &Env,
        name: &'static str,
        title: impl Into<SharedString>,
        source: impl Fn(&str) -> Vec<PickerItem> + 'static,
        on_pick: impl Fn(&PickerItem, &mut App) + 'static,
    ) -> Picker {
        let state = app.new_model(State {
            source: Rc::new(source),
            on_pick: Rc::new(on_pick),
            matches: Vec::new(),
            highlight: 0,
            nothing: "Nothing matches".into(),
            rows: None,
            note: SharedString::default(),
            close_on: None,
            pressed: None,
            doubled: false,
            room: Animated::new(1.0),
        });
        let list = app.new_view(
            ScrollView::new(env, |_, _| div())
                .name(format!("{name}-list"))
                .label("Results")
                .focusable(false),
        );
        let dialog = app.new_view(Dialog::new(env, title).width(WIDTH).dismiss_on_scrim(true));
        let parts = Parts {
            state,
            dialog,
            list,
        };
        let field = app.new_view(
            TextField::new(env, "")
                .sized_by(query_size)
                .tracking(-0.015)
                .bare()
                .fill()
                .name(format!("{name}-query"))
                .label("Search")
                .placeholder("Type to search")
                .on_change(move |query, app| {
                    state.update(app, |s, cx| {
                        s.filter(query);
                        cx.notify();
                    });
                    parts.reveal(app);
                    parts.grow(app);
                })
                .on_submit(move |_, app| {
                    let highlight = state.read(app).highlight;
                    parts.choose(app, highlight);
                }),
        );
        let picker = Picker { parts, field, name };
        let rows = app.new_view(Rows { picker });
        list.update(app, |s, _| {
            s.set_content(move |_, _| Element::view(&rows));
        });
        let body = app.new_view(Body { picker });
        dialog.update(app, |d, _| {
            let height = move |app: &App| parts.content_height(app);
            d.set_content(height, move |_| Element::view(&body).key("body"));
        });
        // Releasing the dialog releases the whole picker.
        app.own(dialog.id(), state.id());
        for view in [field.id(), list.id(), rows.id(), body.id()] {
            app.own(dialog.id(), view);
        }
        picker
    }

    /// What the empty query field says, and what the list says when there
    /// is nothing in it.
    pub fn set_hints(
        self,
        app: &mut App,
        placeholder: impl Into<SharedString>,
        nothing: impl Into<SharedString>,
    ) {
        let (placeholder, nothing) = (placeholder.into(), nothing.into());
        self.field.update(app, |f, cx| {
            f.set_placeholder(placeholder);
            cx.notify();
        });
        self.parts.state.update(app, |s, cx| {
            s.nothing = nothing;
            cx.notify();
        });
    }

    /// Float near the top of the window, as a launcher does
    /// ([`Dialog::floating`]): no title drawn, a dimmed scrim (a press on it
    /// closes the picker), a short fade and scale. Its look is the theme's
    /// `[components.launcher]`. The highlighted row is filled with the
    /// accent, the pointer passing over a row changes nothing, a click
    /// highlights a row and a double click chooses it.
    pub fn float(self, app: &mut App) {
        self.parts.dialog.update(app, |d, cx| {
            d.set_floating();
            cx.notify();
        });
    }

    /// Show `rows` rows at once (at least one; unless set, 9 in a dialog and
    /// the theme's when it floats); more scroll.
    pub fn set_rows(self, app: &mut App, rows: usize) {
        self.parts.state.update(app, |s, cx| {
            s.rows = Some(rows.max(1));
            cx.notify();
        });
        self.parts.grow(app);
    }

    /// A line of secondary text under the list (`""`: none).
    pub fn set_note(self, app: &mut App, note: impl Into<SharedString>) {
        let note = note.into();
        if self.parts.state.read(app).note == note {
            return;
        }
        self.parts.state.update(app, |s, cx| {
            s.note = note;
            cx.notify();
        });
    }

    /// The action `action` closes the picker too while it has the
    /// keyboard: bind it to the key that opens it, and that key toggles.
    pub fn close_on(self, app: &mut App, action: &'static str) {
        self.parts.state.update(app, |s, cx| {
            s.close_on = Some(action);
            cx.notify();
        });
    }

    /// Open with an empty query and the keyboard in it.
    pub fn open(self, app: &mut App) {
        self.field.update(app, |f, cx| {
            f.set_text("");
            cx.notify();
        });
        let Parts {
            state,
            dialog,
            list,
            ..
        } = self.parts;
        let most = self.parts.most_rows(app);
        state.update(app, |s, cx| {
            s.filter("");
            // The panel opens at its full height: the height tween is for
            // changes while open, never for the opening itself.
            let target = s.want_room(most);
            s.room.animate_to(target, MotionSpec::Instant);
            cx.notify();
        });
        ScrollView::jump_to(list, app, Vec2::ZERO);
        Dialog::open(dialog, app, None);
        Dialog::focus_content(dialog, app, TextField::element_name(&self.field, app));
    }

    /// Close without choosing.
    pub fn close(self, app: &mut App) {
        Dialog::close(self.parts.dialog, app);
    }

    /// Whether it is open.
    #[must_use]
    pub fn is_open(self, app: &App) -> bool {
        self.parts.dialog.read(app).is_open()
    }

    /// `row`, the match at `at`, highlighted by a press and chosen by a
    /// double click, or at once by assistive technology. The press does not
    /// scroll the row into view: it would move from under the second one.
    /// It gives the keyboard back to the query, which it was taken from.
    fn double_click(self, row: Element, at: usize) -> Element {
        let state = self.parts.state;
        row.on_pointer_down(move |ev, cx| {
            if ev.kind == PointerKind::Down(MouseButton::Left) {
                state.update(cx, |s, cx| {
                    s.press(at, ev.time);
                    cx.notify();
                });
                let query = TextField::element_name(&self.field, cx);
                Dialog::focus_content(self.parts.dialog, cx, query);
            }
        })
        .on_click(move |ev, cx| {
            if ev.keyboard || state.read(cx).doubled {
                self.parts.choose(cx, at);
            }
        })
    }
}

/// The space around the rows of a picker.
#[derive(Debug, Clone, Copy)]
struct Padding {
    x: f32,
    top: f32,
    bottom: f32,
}

impl Parts {
    /// The space around the rows. A dialog has its own on the sides and
    /// below, so there only the separator is kept away.
    fn padding(self, app: &App) -> Padding {
        let styles = app.theme().tokens.components;
        if self.dialog.read(app).is_floating() {
            Padding {
                x: styles.launcher.pad_x,
                top: styles.launcher.pad_y,
                bottom: styles.launcher.pad_y,
            }
        } else {
            Padding {
                x: 0.0,
                top: styles.picker.list_gap,
                bottom: 0.0,
            }
        }
    }

    /// The most rows shown at once.
    fn most_rows(self, app: &App) -> usize {
        self.state.read(app).rows.unwrap_or_else(|| {
            if self.dialog.read(app).is_floating() {
                app.theme().tokens.components.launcher.rows
            } else {
                ROWS
            }
        })
    }

    /// The height of the rows shown, as it stands this frame. It comes from
    /// the theme every time, so a new row height reaches an open picker.
    fn rows_height(self, app: &App) -> f32 {
        let s = self.state.read(app);
        let room = if s.room.is_animating() {
            s.room.value()
        } else {
            s.want_room(self.most_rows(app))
        };
        let look = look(app.theme());
        room * pitch(look) - look.row_gap
    }

    /// The dialog's content height: the query field, the separator, the
    /// results block as it stands this frame, and the note.
    fn content_height(self, app: &App) -> f32 {
        let theme = app.theme();
        let note = if self.state.read(app).note.is_empty() {
            0.0
        } else {
            2.0 * look(theme).note_gap + note_height(metrics(theme).font)
        };
        let pad = self.padding(app);
        let results = self.rows_height(app) + pad.top + pad.bottom;
        query_size(theme).height + SEPARATOR + results + note
    }

    /// Resize the results block to its matches, tweening the height. The
    /// dialog asks for the height at every frame of the tween.
    fn grow(self, app: &mut App) {
        let most = self.most_rows(app);
        let spec = app.motion().tween(
            Some(FLOAT_SCOPE),
            HEIGHT_TIME,
            CURVE,
            PropertyKind::Movement,
        );
        let moving = self.state.update(app, |s, cx| {
            let target = s.want_room(most);
            cx.notify();
            s.room.animate_to(target, spec)
        });
        if !moving {
            return;
        }
        app.animate(self.state.id(), "picker-height", move |app, dt| {
            self.state.update(app, |s, cx| {
                cx.notify();
                s.room.step(dt)
            })
        });
    }

    /// Choose the match at `at`.
    fn choose(self, app: &mut App, at: usize) {
        if !self.dialog.read(app).is_open() {
            return;
        }
        let state = self.state.read(app);
        let Some(item) = state.matches.get(at).cloned() else {
            return;
        };
        let on_pick = state.on_pick.clone();
        Dialog::close(self.dialog, app);
        on_pick(&item, app);
    }

    fn step(self, app: &mut App, by: isize) {
        self.state.update(app, |s, cx| {
            let last = s.matches.len().saturating_sub(1);
            let to = s.highlight.saturating_add_signed(by).min(last);
            if to != s.highlight {
                s.highlight = to;
                cx.notify();
            }
        });
        self.reveal(app);
    }

    /// Scroll the highlighted row into view.
    fn reveal(self, app: &mut App) {
        let look = look(app.theme());
        #[allow(clippy::cast_precision_loss)]
        let top = self.state.read(app).highlight as f32 * pitch(look);
        let row = Rect::new(0.0, top, 1.0, look.row_height);
        ScrollView::jump_into_view(self.list, app, row);
    }
}

/// The colors of a row.
struct RowPaint {
    fill: Option<Color>,
    label: Color,
    /// The detail's, and a glyph's.
    detail: Color,
}

impl RowPaint {
    /// A highlighted (`lit`) row has the accent in a launcher and the
    /// neutral overlay in a dialog.
    fn new(floating: bool, lit: bool, theme: &Theme) -> Self {
        let colors = theme.colors();
        if floating && lit {
            let fill = theme.accent();
            let on = style::on_color(fill);
            return RowPaint {
                fill: Some(fill),
                label: on,
                // Fainter than the label, and still 4.5:1 on the accent.
                detail: on.with_alpha(0.86),
            };
        }
        RowPaint {
            fill: lit.then(|| style::row_highlight(theme)),
            label: colors.text_primary,
            detail: colors.text_secondary,
        }
    }
}

/// The search icon before the query: decorative, the field has a label.
fn search_mark(theme: &Theme) -> Element {
    let side = look(theme).search.icon_size.min(query_size(theme).height);
    icon("basic/bx-search")
        .key("mark")
        .size(side, side)
        .style(|s| s.flex_shrink = 0.0)
        .text_color(theme.colors().text_secondary)
        .hit_test(false)
}

/// An icon of the column before the labels: decorative, the words beside
/// it say what it stands for.
fn mark(shown: PickerIcon, color: Color, theme: &Theme) -> Element {
    let look = look(theme);
    let side = look.icon_size.min(look.row_height);
    let glyph = theme.tokens.icons.0[2].min(side);
    let shown = match shown {
        PickerIcon::Glyph(name) => icon(name).size(glyph, glyph).text_color(color),
        PickerIcon::Image(data) => image(data).size(side, side),
    };
    div()
        .key("mark")
        .size(side, side)
        .style(|s| s.flex_shrink = 0.0)
        .flex_row()
        .items_center()
        .justify_center()
        .hit_test(false)
        .child(shown.key("icon").hit_test(false))
}

impl Render for Body {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let picker = self.picker;
        let theme = cx.theme().clone();
        let look = *look(&theme);
        let (note, close_on) = {
            let s = picker.parts.state.read(cx);
            (s.note.clone(), s.close_on)
        };
        let rows = picker.parts.most_rows(cx);
        let height = picker.parts.rows_height(cx);
        let pad = picker.parts.padding(cx);
        let mut body = div()
            .key("picker")
            .w_full()
            .flex_col()
            // Before the field sees them: it would move its caret.
            .on_key(Phase::Capture, move |ev, cx| {
                if !ev.pressed {
                    return;
                }
                #[allow(clippy::cast_possible_wrap)]
                let page = rows as isize;
                let by = match ev.key {
                    Key::Named(NamedKey::Up) => -1,
                    Key::Named(NamedKey::Down) => 1,
                    Key::Named(NamedKey::PageUp) => -page,
                    Key::Named(NamedKey::PageDown) => page,
                    _ => return,
                };
                picker.parts.step(cx, by);
                cx.stop_propagation();
            })
            .child(
                div()
                    .key("query-row")
                    .w_full()
                    .flex_row()
                    .items_center()
                    .px(pad.x + look.search.pad_x)
                    .gap(look.search.gap)
                    .child(search_mark(&theme))
                    .child(Element::view(&picker.field).key("query")),
            )
            .child(
                div()
                    .key("separator-row")
                    .w_full()
                    .px(pad.x)
                    .hit_test(false)
                    .child(
                        div()
                            .key("separator")
                            .w_full()
                            .h(SEPARATOR)
                            .bg(style::hairline(&theme))
                            .hit_test(false),
                    ),
            )
            .child(
                div()
                    .key("results")
                    .w_full()
                    .h(height + pad.top + pad.bottom)
                    .px(pad.x)
                    .style(move |s| {
                        s.padding.top = length(pad.top);
                        s.padding.bottom = length(pad.bottom);
                    })
                    .child(Element::view(&picker.parts.list)),
            );
        if !note.is_empty() {
            let font = metrics(&theme).font - 1.0;
            let icon = look.icon_size.min(look.row_height);
            body = body.child(
                text(note)
                    .key("note")
                    .name(format!("{}-note", picker.name))
                    .h(note_height(font + 1.0))
                    .font_size(font)
                    .text_color(theme.colors().text_secondary)
                    .style(move |s| {
                        s.margin.top = length(look.note_gap);
                        // Under the labels.
                        s.margin.left = length(pad.x + look.row_inset + icon + look.icon_gap);
                    })
                    .hit_test(false),
            );
        }
        if let Some(action) = close_on {
            body = body.on_action(action, move |cx| picker.close(cx));
        }
        body
    }
}

impl Render for Rows {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let look = *look(&theme);
        let font = metrics(&theme).font;
        let picker = self.picker;
        let floating = picker.parts.dialog.read(cx).is_floating();
        let state = picker.parts.state.read(cx);
        let mut rows = div().key("rows").flex_col().gap(look.row_gap).w_full();
        if state.matches.is_empty() {
            // A quiet line, centred: never an empty panel.
            return rows
                .h(look.row_height)
                .items_center()
                .justify_center()
                .child(
                    text(state.nothing.clone())
                        .key("none")
                        .name(format!("{}-none", picker.name))
                        .font_size(font)
                        .text_color(colors.text_secondary),
                );
        }
        for (at, item) in state.matches.iter().enumerate() {
            let lit = at == state.highlight;
            let paint = RowPaint::new(floating, lit, &theme);
            let line = |content: SharedString, key: &str, size: f32, color| {
                text(content)
                    .key(key.to_owned())
                    .font_size(size)
                    .text_color(color)
                    .hit_test(false)
            };
            let words = div()
                .key("words")
                .grow()
                .style(|s| s.min_size.width = length(0.0))
                .h(look.row_height)
                .flex_col()
                .justify_center()
                .hit_test(false)
                .child(line(item.label.clone(), "label", font, paint.label))
                // One line, however long it is: what does not fit is cut off
                // rather than run into the next row.
                .child(
                    div()
                        .key("about")
                        .w_full()
                        .h(((font - 2.0) * 1.35).ceil())
                        .clip()
                        .hit_test(false)
                        .child(line(
                            item.detail.clone(),
                            "detail",
                            font - 2.0,
                            paint.detail,
                        )),
                );
            let mut row = div()
                .key(format!("item-{at}"))
                .name(format!("{}:{}", picker.name, item.label))
                .w_full()
                .h(look.row_height)
                .rounded(look.row_radius)
                .flex_row()
                .items_center()
                .px(look.row_inset)
                .gap(look.icon_gap)
                .children(
                    item.icon
                        .clone()
                        .map(|icon| mark(icon, paint.detail, &theme)),
                )
                .child(words);
            row = if floating {
                picker.double_click(row, at)
            } else {
                row.hover(|r| r.bg(style::row_highlight(&theme).with_alpha(0.05)))
                    .on_click(move |_, cx| picker.parts.choose(cx, at))
            };
            if let Some(fill) = paint.fill {
                row = row.bg(fill);
            }
            let semantics = Semantics::new(Role::ListBoxOption)
                .label(&*item.label)
                .selected(lit);
            rows = rows.child(semantics.apply(row));
        }
        Semantics::new(Role::ListBox).label("Results").apply(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<PickerItem> {
        [
            ("add", "core.math.add — Sum of two numbers"),
            ("compose3", "core.vector.compose3 — A vector from parts"),
            ("gradient", "core.color.gradient — Mix colors along stops"),
            ("mix", "core.color.mix — Mix two colors"),
        ]
        .into_iter()
        .map(|(l, d)| PickerItem::new(l, d))
        .collect()
    }

    #[test]
    fn labels_rank_before_details_and_every_word_must_match() {
        let items = items();
        assert_eq!(search(&items, ""), [0, 1, 2, 3]);
        assert_eq!(search(&items, "  "), [0, 1, 2, 3]);
        // The label "mix" before the detail that mentions mixing.
        assert_eq!(search(&items, "MIX"), [3, 2]);
        assert_eq!(search(&items, "color mix"), [2, 3]);
        assert_eq!(search(&items, "math sum"), [0]);
        assert_eq!(search(&items, "math colors"), Vec::<usize>::new());
        assert_eq!(search(&items, "comp"), [1]);
    }
}
