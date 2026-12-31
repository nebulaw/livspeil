// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sheet that adds a window rule or changes one, in the Settings
//! window: which windows it is for (an app id or a title, as a pattern) and
//! how they open (floating, tiled or filled, a size only for a floating
//! window, a workspace, a layer).
//!
//! It is drawn over the window's content, which it holds inert, not over
//! the desktop: a rule belongs to this window. Its fields are views made
//! once, when the app starts, and filled each time it opens. Done writes
//! the whole list through the store, which checks it with `Rules::parse`
//! before anything is written; a refused rule keeps the sheet open with the
//! parser's words.

use livspeil_settings::{Setting, Value};
use livspeil_ui_core::{
    App, Element, EventCx, Key, KeyEvent, Model, NamedKey, Phase, View, div, text,
};
use livspeil_ui_layout::Rect;
use livspeil_ui_layout::style::{Dimension, JustifyContent, LengthPercentageAuto};
use livspeil_ui_theme::{Elevation, Theme};
use livspeil_ui_widgets::{Button, DISABLED_OPACITY, Env, SegmentedControl, Select, TextField};

use super::look::{note, sizes};
use super::rule::{Rule, STATES, side};
use super::shared::Shared;

/// The workspaces the menu offers besides the one shown.
const WORKSPACES: i64 = 9;

/// Width of the size's fields.
const SIDE: f32 = 72.0;

/// Width of the workspace's and the layer's menus.
const MENU: f32 = 208.0;

/// The layer a pinned window goes in, as `rules.toml` names it.
const PINNED: &str = "pinned";

/// What the sheet is changing while it is open.
#[derive(Debug)]
struct Draft {
    /// The list it is in.
    setting: &'static Setting,
    /// The rule's place in the list; `None` for a new one.
    index: Option<usize>,
    rule: Rule,
    /// The words that refused it last.
    refused: Option<String>,
    /// The workspaces the menu offers, in order (`None`: the one shown).
    workspaces: Vec<Option<i64>>,
    /// The layers the menu offers, in order (`None`: the windows').
    layers: Vec<Option<String>>,
    /// Whether "Not set" is offered for how it opens: only for a rule that
    /// does not say.
    unset_state: bool,
}

/// A rule as typed: its list, its place, the rule.
type Typed = (&'static Setting, Option<usize>, Rule);

/// The sheet: its draft, and its fields, made once.
#[derive(Clone, Copy)]
pub(super) struct RuleSheet {
    draft: Model<Option<Draft>>,
    pattern: View<TextField>,
    width: View<TextField>,
    height: View<TextField>,
    workspace: View<Select>,
    workspace_pick: Model<Option<usize>>,
    layer: View<Select>,
    layer_pick: Model<Option<usize>>,
}

impl RuleSheet {
    /// The sheet's views, closed.
    pub(super) fn make(app: &mut App, env: &Env) -> RuleSheet {
        let field = |name: &str, label: &str| TextField::new(env, "").name(name).label(label);
        let pattern = app.new_view(field("rule-pattern", "Pattern").fill());
        let side = |name: &str, label: &str| field(name, label).placeholder(label).width(SIDE);
        let width = app.new_view(side("rule-width", "Width"));
        let height = app.new_view(side("rule-height", "Height"));
        let workspace_pick = app.new_model(None);
        let layer_pick = app.new_model(None);
        let workspace = app.new_view(Select::new(env, workspace_pick, ["The one shown"]));
        let layer = app.new_view(Select::new(env, layer_pick, ["Windows"]));
        RuleSheet {
            draft: app.new_model(None),
            pattern,
            width,
            height,
            workspace,
            workspace_pick,
            layer,
            layer_pick,
        }
    }

    /// Its entities, to own with the app.
    pub(super) fn entities(self) -> [livspeil_ui_core::EntityId; 8] {
        [
            self.draft.id(),
            self.pattern.id(),
            self.width.id(),
            self.height.id(),
            self.workspace.id(),
            self.workspace_pick.id(),
            self.layer.id(),
            self.layer_pick.id(),
        ]
    }

    /// Return in a field is Done: given what the sheet does, once it
    /// exists.
    pub(super) fn connect(self, app: &mut App, shared: &Shared) {
        for field in [self.pattern, self.width, self.height] {
            let shared = shared.clone();
            field.update(app, |field, _| {
                let built = std::mem::replace(field, TextField::new(&shared.env, ""));
                *field = built.on_submit(move |_, app| self.done(app, &shared));
            });
        }
    }

    /// Whether it is open.
    pub(super) fn is_open(self, app: &App) -> bool {
        self.draft.read(app).is_some()
    }

    /// Open it on the rule at `index` of `setting`'s list, or on a new
    /// rule.
    pub(super) fn open(
        self,
        app: &mut App,
        shared: &Shared,
        setting: &'static Setting,
        index: Option<usize>,
    ) {
        let entries = entries(&shared.values.read(app).get(setting));
        let rule = match index.and_then(|i| entries.get(i)) {
            Some(entry) => Rule::read(entry),
            None => Rule::new(),
        };
        let index = index.filter(|i| *i < entries.len());
        let mut workspaces: Vec<Option<i64>> =
            (0..=WORKSPACES).map(|n| (n > 0).then_some(n)).collect();
        if !workspaces.contains(&rule.workspace) {
            workspaces.push(rule.workspace);
        }
        let mut layers = vec![None, Some(PINNED.to_owned())];
        if !layers.contains(&rule.layer) {
            layers.push(rule.layer.clone());
        }
        let size = rule.size.map(|(w, h)| (side(w), side(h)));
        let (w, h) = size.unwrap_or_default();
        set_text(app, self.pattern, &rule.pattern);
        set_text(app, self.width, &w);
        set_text(app, self.height, &h);
        let env = shared.env.clone();
        let workspace_at = workspaces.iter().position(|w| *w == rule.workspace);
        let labels: Vec<String> = workspaces.iter().map(|w| workspace_words(*w)).collect();
        rebuild(
            app,
            self.workspace,
            self.workspace_pick,
            workspace_at,
            |pick| {
                Select::new(&env, pick, labels)
                    .label("Workspace")
                    .width(MENU)
            },
        );
        let layer_at = layers.iter().position(|l| *l == rule.layer);
        let labels: Vec<String> = layers.iter().map(|l| layer_words(l.as_deref())).collect();
        rebuild(app, self.layer, self.layer_pick, layer_at, |pick| {
            Select::new(&env, pick, labels).label("Layer").width(MENU)
        });
        let unset_state = rule.state.is_none();
        self.draft.update(app, |draft, cx| {
            *draft = Some(Draft {
                setting,
                index,
                rule,
                refused: None,
                workspaces,
                layers,
                unset_state,
            });
            cx.notify();
        });
        self.size_follows(app, &env);
        let (field, env) = (self.pattern, shared.env.clone());
        app.after_layout(move |app| {
            if let Some(element) = app.find(&TextField::element_name(&field, app)) {
                env.focus(app, element);
            }
        });
    }

    /// Close it without writing.
    pub(super) fn cancel(self, app: &mut App, shared: &Shared) {
        self.close(app, shared, None);
    }

    /// Write the rule: close if the store takes it, else keep it open with
    /// the words that refused it.
    pub(super) fn done(self, app: &mut App, shared: &Shared) {
        let (setting, index, rule) = match self.typed(app) {
            None => return,
            Some(Err(words)) => return self.refuse(app, words),
            Some(Ok(typed)) => typed,
        };
        let mut entries = entries(&shared.values.read(app).get(setting));
        let at = match index {
            Some(i) if i < entries.len() => {
                entries[i] = rule.entry();
                i
            }
            _ => {
                entries.push(rule.entry());
                entries.len() - 1
            }
        };
        let list = Value::List(entries);
        if shared.values.read(app).get(setting).as_ref() != Some(&list) {
            shared.set(app, setting, list);
            if let Some(words) = shared.values.read(app).note(setting) {
                let words = words.to_owned();
                self.refuse(app, words);
                return;
            }
        }
        self.close(app, shared, Some(at));
    }

    /// The rule as the sheet has it now, with its place; the words for
    /// what cannot be a rule; `None` while it is closed.
    fn typed(self, app: &App) -> Option<Result<Typed, String>> {
        let draft = self.draft.read(app).as_ref()?;
        let mut rule = draft.rule.clone();
        rule.pattern = self.pattern.read(app).text().trim().to_owned();
        if rule.pattern.is_empty() {
            return Some(Err(
                "Type the app or the title to match, with * for any text.".to_owned(),
            ));
        }
        let number = |field: View<TextField>| field.read(app).text().trim().to_owned();
        rule.size = match (number(self.width).as_str(), number(self.height).as_str()) {
            ("", "") => None,
            (w, h) => match (w.parse::<f64>(), h.parse::<f64>()) {
                (Ok(w), Ok(h)) => Some((w, h)),
                _ => {
                    return Some(Err(
                        "Type the width and the height in pixels, or neither.".to_owned()
                    ));
                }
            },
        };
        let picked = |pick: Model<Option<usize>>| *pick.read(app);
        if let Some(w) = picked(self.workspace_pick).and_then(|i| draft.workspaces.get(i)) {
            rule.workspace = *w;
        }
        if let Some(l) = picked(self.layer_pick).and_then(|i| draft.layers.get(i)) {
            rule.layer.clone_from(l);
        }
        Some(Ok((draft.setting, draft.index, rule)))
    }

    /// Keep it open, saying `words`.
    fn refuse(self, app: &mut App, words: String) {
        self.draft.update(app, |draft, cx| {
            if let Some(draft) = draft {
                draft.refused = Some(words);
                cx.notify();
            }
        });
    }

    /// Close it; select the rule at `selected`, if one was written, and
    /// give the list the keyboard.
    fn close(self, app: &mut App, shared: &Shared, selected: Option<usize>) {
        self.draft.update(app, |draft, cx| {
            *draft = None;
            cx.notify();
        });
        if let Some(at) = selected {
            shared.rules.select(app, Some(at));
        }
        let (rules, env) = (shared.rules, shared.env.clone());
        app.after_layout(move |app| rules.focus_selected(app, &env));
    }

    /// Change the draft's rule with `change`.
    fn change(self, app: &mut App, env: &Env, change: impl FnOnce(&mut Rule)) {
        self.draft.update(app, |draft, cx| {
            if let Some(draft) = draft {
                change(&mut draft.rule);
                draft.refused = None;
                cx.notify();
            }
        });
        self.size_follows(app, env);
    }

    /// The size's fields take keys only for a floating window.
    fn size_follows(self, app: &mut App, env: &Env) {
        let floats = self
            .draft
            .read(app)
            .as_ref()
            .is_some_and(|d| d.rule.floats());
        for field in [self.width, self.height] {
            field.update(app, |field, cx| {
                let built = std::mem::replace(field, TextField::new(env, ""));
                *field = built.disabled(!floats);
                cx.notify();
            });
        }
    }

    /// The sheet over the window's content, while it is open.
    pub(super) fn element(self, app: &App, shared: &Shared) -> Option<Element> {
        let draft = self.draft.read(app).as_ref()?;
        let theme = app.theme();
        let c = theme.colors();
        let look = sizes(theme);
        let new = draft.index.is_none();
        let title = if new {
            "Add a window rule"
        } else {
            "Change the rule"
        };
        let mut panel = div()
            .name("rule-sheet")
            .key("panel")
            .flex_col()
            .w(look.sheet_width)
            .p(20.0)
            .rounded(theme.tokens.radii.lg)
            .bg(c.surface[1])
            .border(1.0, c.edge_focused)
            .elevation(Elevation::E4)
            .focus_scope()
            .child(
                text(title)
                    .key("title")
                    .heading()
                    .font_size(15.0)
                    .font_weight(600.0)
                    .text_color(c.text_primary),
            )
            .child(
                note(
                    "Choose which windows it is for and how they open.",
                    c.text_secondary,
                    theme,
                )
                .style(|s| {
                    s.margin.top = LengthPercentageAuto::length(4.0);
                    s.margin.bottom = LengthPercentageAuto::length(4.0);
                }),
            );
        panel = panel.child(self.form_row(
            theme,
            "match",
            "Match",
            self.match_segments(draft, shared, theme),
        ));
        let mut matching = div()
            .flex_col()
            .gap(4.0)
            .grow()
            .child(Element::view(&self.pattern));
        if let Some(words) = &draft.refused {
            matching = matching.child(note(words.clone(), c.danger, theme).key("refused"));
        }
        panel = panel
            .child(self.form_row(theme, "matching", "Matching", matching))
            .child(self.form_row(
                theme,
                "open",
                "Open",
                self.state_segments(draft, shared, theme),
            ))
            .child(self.size_row(draft, theme))
            .child(self.form_row(
                theme,
                "workspace",
                "Workspace",
                Element::view(&self.workspace),
            ))
            .child(self.form_row(theme, "layer", "Layer", Element::view(&self.layer)))
            .child(self.actions(shared, theme, new));
        let keys = (self, shared.clone());
        let panel = panel.on_key(Phase::Bubble, move |ev, cx| sheet_key(&keys, ev, cx));
        Some(
            div()
                .key("sheet")
                .name("rule-sheet-scrim")
                .absolute(Rect::new(0.0, 0.0, 0.0, 0.0))
                .style(|s| {
                    s.size.width = Dimension::percent(1.0);
                    s.size.height = Dimension::percent(1.0);
                })
                .flex_col()
                .items_center()
                .justify_center()
                .bg(c.scrim)
                .on_click(|_, cx| cx.stop_propagation())
                .child(panel),
        )
    }

    /// A row of the form, keyed `key`: its label, right-aligned, then
    /// `control`.
    fn form_row(self, theme: &Theme, key: &str, label: &str, control: Element) -> Element {
        let c = theme.colors();
        div()
            .key(key.to_owned())
            .flex_row()
            .items_center()
            .gap(10.0)
            .w_full()
            .style(|s| {
                s.margin.top = LengthPercentageAuto::length(10.0);
            })
            .child(
                div()
                    .flex_row()
                    .style(|s| s.justify_content = JustifyContent::FLEX_END)
                    .w(sizes(theme).sheet_label_width)
                    .child(
                        text(label.to_owned())
                            .font_size(theme.metrics().body)
                            .text_color(c.text_secondary),
                    ),
            )
            .child(
                div()
                    .key("control")
                    .grow()
                    .flex_row()
                    .items_center()
                    .child(control),
            )
    }

    /// App or Title.
    fn match_segments(self, draft: &Draft, shared: &Shared, theme: &Theme) -> Element {
        let env = shared.env.clone();
        SegmentedControl::new(["App", "Title"], usize::from(draft.rule.by_title))
            .label("Match")
            .on_change(move |index, cx| self.change(cx, &env, |rule| rule.by_title = index == 1))
            .render(theme)
            .key("segments")
    }

    /// Floating, Tiled or Filled; Not set first, for a rule that does not
    /// say.
    fn state_segments(self, draft: &Draft, shared: &Shared, theme: &Theme) -> Element {
        let mut states: Vec<Option<&'static str>> = STATES.iter().map(|(s, _)| Some(*s)).collect();
        if draft.unset_state {
            states.insert(0, None);
        }
        let words = states.iter().map(|s| {
            s.and_then(|s| STATES.iter().find(|(k, _)| *k == s))
                .map_or("Not set", |(_, w)| *w)
        });
        let now = states
            .iter()
            .position(|s| *s == draft.rule.state.as_deref())
            .unwrap_or_default();
        let env = shared.env.clone();
        let words: Vec<&'static str> = words.collect();
        SegmentedControl::new(words, now)
            .label("Open")
            .on_change(move |index, cx| {
                let state = states.get(index).copied().flatten().map(str::to_owned);
                self.change(cx, &env, |rule| rule.state = state);
            })
            .render(theme)
            .key("segments")
    }

    /// Width by height, frame included: only for a floating window.
    fn size_row(self, draft: &Draft, theme: &Theme) -> Element {
        let c = theme.colors();
        let sides = div()
            .flex_row()
            .items_center()
            .gap(6.0)
            .child(Element::view(&self.width))
            .child(note("\u{d7}", c.text_tertiary, theme))
            .child(Element::view(&self.height))
            .child(note("frame included", c.text_tertiary, theme));
        let row = self.form_row(theme, "size", "Size", sides);
        if draft.rule.floats() {
            row
        } else {
            row.opacity(DISABLED_OPACITY)
        }
    }

    /// Cancel, and Add Rule or Done.
    fn actions(self, shared: &Shared, theme: &Theme, new: bool) -> Element {
        let (cancel, done) = (shared.clone(), shared.clone());
        div()
            .key("actions")
            .flex_row()
            .style(|s| s.justify_content = JustifyContent::FLEX_END)
            .gap(8.0)
            .w_full()
            .style(|s| {
                s.margin.top = LengthPercentageAuto::length(18.0);
            })
            .child(
                Button::new("Cancel")
                    .on_click(move |_, cx| self.cancel(cx, &cancel))
                    .render(theme)
                    .key("cancel"),
            )
            .child(
                Button::new(if new { "Add Rule" } else { "Done" })
                    .primary()
                    .on_click(move |_, cx| self.done(cx, &done))
                    .render(theme)
                    .key("done"),
            )
    }
}

/// Escape cancels; Return, where nothing else takes it, is Done.
fn sheet_key((sheet, shared): &(RuleSheet, Shared), ev: &KeyEvent, cx: &mut EventCx<'_>) {
    if !ev.pressed {
        return;
    }
    match ev.key {
        Key::Named(NamedKey::Escape) => sheet.cancel(cx, shared),
        Key::Named(NamedKey::Enter) => sheet.done(cx, shared),
        _ => return,
    }
    cx.stop_propagation();
}

/// The entries of a list of tables' value.
pub(super) fn entries(value: &Option<Value>) -> Vec<Value> {
    match value {
        Some(Value::List(entries)) => entries.clone(),
        _ => Vec::new(),
    }
}

/// Put `words` in `field`.
fn set_text(app: &mut App, field: View<TextField>, words: &str) {
    field.update(app, |field, cx| {
        field.set_text(words);
        cx.notify();
    });
}

/// Make `select` anew with `make`, `pick` holding `at`.
fn rebuild(
    app: &mut App,
    select: View<Select>,
    pick: Model<Option<usize>>,
    at: Option<usize>,
    make: impl FnOnce(Model<Option<usize>>) -> Select,
) {
    pick.update(app, |p, cx| {
        *p = at;
        cx.notify();
    });
    select.update(app, |s, cx| {
        *s = make(pick);
        cx.notify();
    });
}

/// A workspace in the menu's words.
fn workspace_words(workspace: Option<i64>) -> String {
    workspace.map_or_else(|| "The one shown".to_owned(), |n| format!("Workspace {n}"))
}

/// A layer in the menu's words.
fn layer_words(layer: Option<&str>) -> String {
    match layer {
        None => "Windows".to_owned(),
        Some(PINNED) => "Pinned, above windows".to_owned(),
        Some(other) => other.to_owned(),
    }
}
