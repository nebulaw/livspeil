// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`SearchList`]: a query field over what a source offers for it. It is a
//! part, without a box of its own: a [`Picker`](crate::Picker) puts one in a
//! dialog, and anything else can put one where it wants it.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use livspeil_ui_core::{
    Animated, App, Element, EntityId, ImageData, Key, Model, NamedKey, Phase, Render, SharedString,
    View, ViewContext, div, icon, text,
};
use livspeil_ui_layout::style::length;
use livspeil_ui_layout::{Rect, Vec2};
use livspeil_ui_theme::{Color, MotionSpec, PickerStyle, PropertyKind, Theme};

use crate::dialog::{CURVE, FLOAT_SCOPE};
use crate::env::Env;
use crate::scroll::ScrollView;
use crate::semantics::{Role, Semantics};
use crate::style::{self, metrics};
use crate::text_field::{FieldSize, TextField};

/// Rows a list in a dialog shows at once, unless [`SearchList::set_rows`]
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
    /// An app: its tile with its picture on it, or with a window on it
    /// when it has none ([`app_tile`](crate::app_tile)).
    App(Option<ImageData>),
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
    /// The family its label is drawn in, when not the interface's (a font
    /// shown in itself).
    pub family: Option<SharedString>,
}

impl PickerItem {
    /// An item called `label`, described by `detail`.
    #[must_use]
    pub fn new(label: impl Into<SharedString>, detail: impl Into<SharedString>) -> Self {
        PickerItem {
            label: label.into(),
            detail: detail.into(),
            icon: None,
            family: None,
        }
    }

    /// Draw the label in `family` (where it is installed).
    #[must_use]
    pub fn in_family(mut self, family: impl Into<SharedString>) -> Self {
        self.family = Some(family.into());
        self
    }

    /// Show the icon `name` (a Boxicons name) before the label.
    #[must_use]
    pub fn icon(mut self, name: impl Into<SharedString>) -> Self {
        self.icon = Some(PickerIcon::Glyph(name.into()));
        self
    }

    /// Show an app's tile before the label, with its `picture` on it.
    #[must_use]
    pub fn app(mut self, picture: Option<ImageData>) -> Self {
        self.icon = Some(PickerIcon::App(picture));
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

/// What a list is part of, which decides its colours and the space around it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListLook {
    /// Of a dialog, which has space of its own at the sides and below. The
    /// highlighted row has the neutral overlay.
    #[default]
    Dialog,
    /// Of a panel that it reaches the edges of, such as a launcher
    /// (`[components.launcher]`). The highlighted row is filled with the
    /// accent, and the pointer passing over a row changes nothing.
    Panel,
    /// Of a pop-up menu: the query is set as a menu's text, not as a
    /// search panel's, and the rows look as a dialog's.
    Menu,
}

struct State {
    source: SourceFn,
    on_pick: PickFn,
    look: ListLook,
    /// The look, for the query field's size, which is asked of the theme
    /// alone.
    look_of_query: Rc<Cell<ListLook>>,
    /// What the source offers for the query.
    matches: Vec<PickerItem>,
    /// Index into `matches`.
    highlight: usize,
    /// Shown when there is no match.
    nothing: SharedString,
    /// Rows shown at once; the look's unless set.
    rows: Option<usize>,
    /// The height of all of it, whatever it shows; with what it shows unless
    /// set.
    height: Option<f32>,
    /// A line under the list (none when empty).
    note: SharedString,
    /// How many rows the results block has room for, tweened towards what
    /// the matches want; it counts only while it moves.
    room: Animated<f32>,
}

impl State {
    fn filter(&mut self, query: &str) {
        self.matches = (self.source)(query);
        self.highlight = 0;
    }

    /// The rows the results block wants room for: every match, up to
    /// `most`; never less than one, the empty state's.
    #[allow(clippy::cast_precision_loss)]
    fn want_room(&self, most: usize) -> f32 {
        self.matches.len().clamp(1, most.max(1)) as f32
    }
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("State")
            .field("matches", &self.matches.len())
            .field("highlight", &self.highlight)
            .finish_non_exhaustive()
    }
}

/// How the lists of `theme` look.
fn look(theme: &Theme) -> &PickerStyle {
    &theme.tokens.components.picker
}

/// The distance from the start of one row to the start of the next.
fn pitch(look: &PickerStyle) -> f32 {
    look.row_height + look.row_gap
}

/// The query's size, as high as the search row: never less than a line of
/// its text. A menu's is a menu's text and row.
fn query_size(theme: &Theme, within: ListLook) -> FieldSize {
    let search = look(theme).search;
    let (font, height) = match within {
        ListLook::Menu => (metrics(theme).font, metrics(theme).height),
        ListLook::Dialog | ListLook::Panel => (search.text_size, search.height),
    };
    FieldSize {
        font,
        height: height.max((font * 1.35).ceil()),
        caret: search.caret_width,
    }
}

/// The height of the note's line for the font size `font`.
fn note_height(font: f32) -> f32 {
    ((font - 1.0) * 1.35).ceil()
}

/// A query field over what its source offers for it.
///
/// - Up/Down and Page Up/Down move the highlight; Enter or a click chooses.
/// - The source is asked again at every change of the query and at every
///   [`SearchList::reset`], in the order the items are shown. [`searching`]
///   is the source of a fixed list.
/// - Its height follows the matches, tweened on the picker's motion scope
///   (`[overrides.picker]` in motion.toml), unless it is given one
///   ([`SearchList::set_height`]).
///
/// The query field is named `<name>-query`, rows `<name>:<label>` and the
/// note `<name>-note`.
#[derive(Debug, Clone, Copy)]
pub struct SearchList {
    state: Model<State>,
    list: View<ScrollView>,
    field: View<TextField>,
    body: View<Body>,
    name: &'static str,
}

/// The query field over the list.
struct Body {
    parts: Option<SearchList>,
}

/// The rows, rendered again when the matches or the highlight change.
struct Rows {
    parts: SearchList,
}

/// What the query field's callbacks use: the state and the list it grows.
#[derive(Clone, Copy)]
struct Typed {
    state: Model<State>,
    list: View<ScrollView>,
}

impl SearchList {
    /// A list of what `source` offers; `on_pick` gets the chosen item.
    /// `name` prefixes its element names. It lives as long as `owner`.
    pub fn new(
        app: &mut App,
        env: &Env,
        owner: EntityId,
        name: &'static str,
        source: impl Fn(&str) -> Vec<PickerItem> + 'static,
        on_pick: impl Fn(&PickerItem, &mut App) + 'static,
    ) -> SearchList {
        let look_of_query = Rc::new(Cell::new(ListLook::default()));
        let state = app.new_model(State {
            source: Rc::new(source),
            on_pick: Rc::new(on_pick),
            look: ListLook::default(),
            look_of_query: Rc::clone(&look_of_query),
            matches: Vec::new(),
            highlight: 0,
            nothing: "Nothing matches".into(),
            rows: None,
            height: None,
            note: SharedString::default(),
            room: Animated::new(1.0),
        });
        let list = app.new_view(
            ScrollView::new(env, |_, _| div())
                .name(format!("{name}-list"))
                .label("Results")
                .focusable(false),
        );
        let typed = Typed { state, list };
        let field = app.new_view(
            TextField::new(env, "")
                .sized_by(move |theme| query_size(theme, look_of_query.get()))
                .bare()
                .fill()
                .name(format!("{name}-query"))
                .label("Search")
                .placeholder("Type to search")
                .on_change(move |query, app| typed.filter(query, app))
                .on_submit(move |_, app| {
                    let highlight = state.read(app).highlight;
                    choose(state, app, highlight);
                }),
        );
        let body = app.new_view(Body { parts: None });
        let parts = SearchList {
            state,
            list,
            field,
            body,
            name,
        };
        body.update(app, |b, _| b.parts = Some(parts));
        let rows = app.new_view(Rows { parts });
        list.update(app, |s, _| {
            s.set_content(move |_, _| Element::view(&rows));
        });
        app.own(owner, state.id());
        for view in [field.id(), list.id(), rows.id(), body.id()] {
            app.own(owner, view);
        }
        parts
    }

    /// The list, as wide as what it is put in.
    #[must_use]
    pub fn element(self) -> Element {
        Element::view(&self.body)
    }

    /// Look as part of a `look`.
    pub fn set_look(self, app: &mut App, look: ListLook) {
        self.state.update(app, |s, cx| {
            s.look = look;
            s.look_of_query.set(look);
            cx.notify();
        });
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
        self.state.update(app, |s, cx| {
            s.nothing = nothing;
            cx.notify();
        });
    }

    /// Show `rows` rows at once (at least one; unless set, 9 in a dialog and
    /// the theme's in a panel); more scroll.
    pub fn set_rows(self, app: &mut App, rows: usize) {
        self.state.update(app, |s, cx| {
            s.rows = Some(rows.max(1));
            cx.notify();
        });
        self.typed().grow(app);
    }

    /// Be `height` high whatever it shows, or with `None` as high as that is.
    pub fn set_height(self, app: &mut App, height: Option<f32>) {
        if self.state.read(app).height == height {
            return;
        }
        self.state.update(app, |s, cx| {
            s.height = height;
            cx.notify();
        });
    }

    /// A line of secondary text under the list (`""`: none).
    pub fn set_note(self, app: &mut App, note: impl Into<SharedString>) {
        let note = note.into();
        if self.state.read(app).note == note {
            return;
        }
        self.state.update(app, |s, cx| {
            s.note = note;
            cx.notify();
        });
    }

    /// Begin again with `query`, at the top of what the source offers for it
    /// now, and at its height at once: only changes while it is seen are
    /// tweened.
    pub fn reset(self, app: &mut App, query: &str) {
        self.field.update(app, |f, cx| {
            f.set_text(query);
            cx.notify();
        });
        let most = self.typed().most_rows(app);
        self.state.update(app, |s, cx| {
            s.filter(query);
            let target = s.want_room(most);
            s.room.animate_to(target, MotionSpec::Instant);
            cx.notify();
        });
        ScrollView::jump_to(self.list, app, Vec2::ZERO);
    }

    /// The name of the query field, to give it the keyboard.
    #[must_use]
    pub fn query_name(self, app: &App) -> String {
        TextField::element_name(&self.field, app)
    }

    /// Its height as it stands this frame.
    #[must_use]
    pub fn height(self, app: &App) -> f32 {
        let s = self.state.read(app);
        s.height.unwrap_or_else(|| {
            let around = self.around(app);
            around + self.typed().rows_height(app)
        })
    }

    /// The height of all but the rows: the query field, the separator, the
    /// space around the rows and the note.
    fn around(self, app: &App) -> f32 {
        let theme = app.theme();
        let note = if self.state.read(app).note.is_empty() {
            0.0
        } else {
            2.0 * look(theme).note_gap + note_height(metrics(theme).font)
        };
        let pad = self.padding(app);
        let within = self.state.read(app).look;
        query_size(theme, within).height + SEPARATOR + pad.top + pad.bottom + note
    }

    fn typed(self) -> Typed {
        Typed {
            state: self.state,
            list: self.list,
        }
    }

    /// The space around the rows. A dialog has its own on the sides and
    /// below, so there only the separator is kept away.
    fn padding(self, app: &App) -> Padding {
        let styles = app.theme().tokens.components;
        match self.state.read(app).look {
            ListLook::Panel => Padding {
                x: styles.launcher.pad_x,
                top: styles.launcher.pad_y,
                bottom: styles.launcher.pad_y,
            },
            ListLook::Dialog | ListLook::Menu => Padding {
                x: 0.0,
                top: styles.picker.list_gap,
                bottom: 0.0,
            },
        }
    }
}

/// The space around the rows of a list.
#[derive(Debug, Clone, Copy)]
struct Padding {
    x: f32,
    top: f32,
    bottom: f32,
}

/// Choose the match at `at` of `state`.
fn choose(state: Model<State>, app: &mut App, at: usize) {
    let s = state.read(app);
    let Some(item) = s.matches.get(at).cloned() else {
        return;
    };
    let on_pick = s.on_pick.clone();
    on_pick(&item, app);
}

impl Typed {
    fn filter(self, query: &str, app: &mut App) {
        self.state.update(app, |s, cx| {
            s.filter(query);
            cx.notify();
        });
        self.reveal(app);
        self.grow(app);
    }

    /// The most rows shown at once.
    fn most_rows(self, app: &App) -> usize {
        let s = self.state.read(app);
        s.rows.unwrap_or_else(|| match s.look {
            ListLook::Panel => app.theme().tokens.components.launcher.rows,
            ListLook::Dialog | ListLook::Menu => ROWS,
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

    /// Resize the results block to its matches, tweening the height:
    /// who shows the list asks for it at every frame of the tween.
    fn grow(self, app: &mut App) {
        if self.state.read(app).height.is_some() {
            return;
        }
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
    /// A highlighted (`lit`) row has the accent in a panel and the neutral
    /// overlay in a dialog.
    fn new(look: ListLook, lit: bool, theme: &Theme) -> Self {
        let colors = theme.colors();
        if look == ListLook::Panel && lit {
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
fn search_mark(theme: &Theme, within: ListLook) -> Element {
    let query = query_size(theme, within);
    let icon_size = match within {
        ListLook::Menu => (query.font * 1.25).round(),
        ListLook::Dialog | ListLook::Panel => look(theme).search.icon_size,
    };
    let side = icon_size.min(query.height);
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
        PickerIcon::App(picture) => crate::app_tile(picture.as_ref(), side, theme),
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
        let Some(parts) = self.parts else {
            return div();
        };
        let theme = cx.theme().clone();
        let look = *look(&theme);
        let note = parts.state.read(cx).note.clone();
        let rows = parts.typed().most_rows(cx);
        let height = parts.height(cx) - parts.around(cx);
        let pad = parts.padding(cx);
        let mut body = div()
            .key("search-list")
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
                parts.typed().step(cx, by);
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
                    .child(search_mark(&theme, parts.state.read(cx).look))
                    .child(Element::view(&parts.field).key("query")),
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
                    .child(Element::view(&parts.list)),
            );
        if !note.is_empty() {
            let font = metrics(&theme).font - 1.0;
            let icon = look.icon_size.min(look.row_height);
            body = body.child(
                text(note)
                    .key("note")
                    .name(format!("{}-note", parts.name))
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
        body
    }
}

impl Render for Rows {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let look = *look(&theme);
        let font = metrics(&theme).font;
        let parts = self.parts;
        let state = parts.state.read(cx);
        let within = state.look;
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
                        .name(format!("{}-none", parts.name))
                        .font_size(font)
                        .text_color(colors.text_secondary),
                );
        }
        for (at, item) in state.matches.iter().enumerate() {
            let lit = at == state.highlight;
            let paint = RowPaint::new(within, lit, &theme);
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
                .h(look.row_height)
                .flex_col()
                .justify_center()
                .hit_test(false)
                .child({
                    let label = line(item.label.clone(), "label", font, paint.label);
                    match &item.family {
                        Some(family) => label.font_family(family),
                        None => label,
                    }
                })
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
                .name(format!("{}:{}", parts.name, item.label))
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
            row = row.on_click(move |_, cx| choose(parts.state, cx, at));
            if within != ListLook::Panel {
                row = row.hover(|r| r.bg(style::row_highlight(&theme).with_alpha(0.05)));
            }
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
