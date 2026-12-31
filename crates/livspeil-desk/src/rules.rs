// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Window rules (desk spec, section 7): `rules.toml`, read strictly, and
//! what the rules that match a window ask for.
//!
//! ```toml
//! arrange_menu_delay = 0.7   # seconds resting on arrange before its menu
//! remember_size = true       # a window opens at its app's last floating size
//! open_position = "centre"   # or "remembered": where its app's last floated
//!
//! [window]
//! buttons = "trailing"       # or "leading": the end of the bar with arrange and close
//!
//! [[rule]]
//! match = { app_id = "terminal" }
//! state = "tiled"
//! workspace = 2
//!
//! [[rule]]
//! match = { title = "Picture in picture*" }
//! state = "floating"
//! size = [480, 270]
//! ```

use std::fmt;
use std::ops::Range;
use std::time::Duration;

use serde::Deserialize;
use toml::Spanned;

use crate::desktop::limits;
use crate::geometry::Size;

/// The file name, in `~/.config/livspeil/desk/`.
pub const RULES_FILE: &str = "rules.toml";

/// How long the pointer rests on arrange before its menu opens, unless the
/// file says otherwise (D81; 0.7 s since the owner found 0.4 s too eager).
pub const ARRANGE_MENU_DELAY: Duration = Duration::from_millis(700);

/// The largest size a rule may ask for, per side.
const MAX_SIDE: f64 = 16_384.0;
/// The longest delay the file may set, in seconds.
const MAX_DELAY: f64 = 10.0;
/// Rules in one file: matching runs on every title change.
const MAX_RULES: usize = 256;

/// Why `rules.toml` could not be read. The previous rules stay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RulesError {
    /// 1-based line, or 0 when unknown.
    pub line: usize,
    /// 1-based column, or 0 when unknown.
    pub column: usize,
    /// What is wrong.
    pub message: String,
}

impl RulesError {
    fn at(source: &str, span: Option<Range<usize>>, message: impl Into<String>) -> Self {
        let (line, column) = span.map_or((0, 0), |s| line_col(source, s.start));
        RulesError {
            line,
            column,
            message: message.into(),
        }
    }
}

impl fmt::Display for RulesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            write!(f, "{RULES_FILE}: {}", self.message)
        } else {
            write!(
                f,
                "{RULES_FILE}:{}:{}: {}",
                self.line, self.column, self.message
            )
        }
    }
}

impl std::error::Error for RulesError {}

fn line_col(source: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(source.len());
    let before = source.get(..offset).unwrap_or(source);
    let line = before.matches('\n').count() + 1;
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    let column = before.get(start..).map_or(0, |s| s.chars().count()) + 1;
    (line, column)
}

/// A text pattern: `*` stands for any run of characters, `?` for one;
/// everything else matches itself, case and all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern(String);

impl Pattern {
    /// The pattern `text`.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Pattern(text.into())
    }

    /// Whether `text` matches.
    #[must_use]
    pub fn matches(&self, text: &str) -> bool {
        let p: Vec<char> = self.0.chars().collect();
        let t: Vec<char> = text.chars().collect();
        // Greedy matching with one backtrack point per `*`: linear in
        // practice and never exponential.
        let (mut i, mut j) = (0, 0);
        let mut star: Option<(usize, usize)> = None;
        while j < t.len() {
            if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
                i += 1;
                j += 1;
            } else if i < p.len() && p[i] == '*' {
                star = Some((i, j));
                i += 1;
            } else if let Some((si, sj)) = star {
                i = si + 1;
                j = sj + 1;
                star = Some((si, sj + 1));
            } else {
                return false;
            }
        }
        p[i..].iter().all(|&c| c == '*')
    }
}

/// Where a window opens when it floats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenPosition {
    /// Centred on the workspace (each next one a step down and right).
    #[default]
    #[serde(alias = "center")]
    Centre,
    /// Where its app's last window floated, if one did; else centred.
    Remembered,
}

/// Which end of a window's bar the desktop's buttons (arrange and close)
/// sit at, for every style that has them (D126).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowButtons {
    /// At the end, after the title: the right in a left-to-right script.
    #[default]
    Trailing,
    /// At the start, before the title.
    Leading,
}

/// How a rule places a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Placement {
    /// Floating, whatever its workspace's layout.
    Floating,
    /// A tile, on a workspace that tiles.
    Tiled,
    /// Filling the workspace.
    Filled,
}

/// What windows a rule is for. Every key given must match.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Match {
    /// The application id.
    pub app_id: Option<Pattern>,
    /// The title.
    pub title: Option<Pattern>,
}

impl Match {
    /// Whether a window with this application id and title matches.
    #[must_use]
    pub fn matches(&self, app_id: &str, title: &str) -> bool {
        self.app_id.as_ref().is_none_or(|p| p.matches(app_id))
            && self.title.as_ref().is_none_or(|p| p.matches(title))
    }
}

/// What a rule, or several rules together, ask for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Actions {
    /// How the window is placed.
    pub state: Option<Placement>,
    /// Its size, frame included.
    pub size: Option<Size>,
    /// The workspace's position (0 is the first); missing ones are made.
    pub workspace: Option<usize>,
    /// The name of the window layer it goes in.
    pub layer: Option<String>,
}

impl Actions {
    /// These actions with `later`'s set ones taking over.
    #[must_use]
    pub fn then(mut self, later: &Actions) -> Actions {
        if later.state.is_some() {
            self.state = later.state;
        }
        if later.size.is_some() {
            self.size = later.size;
        }
        if later.workspace.is_some() {
            self.workspace = later.workspace;
        }
        if later.layer.is_some() {
            self.layer.clone_from(&later.layer);
        }
        self
    }
}

/// One rule.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    /// The windows it is for.
    pub matcher: Match,
    /// What it does to them.
    pub actions: Actions,
}

/// The rules, in file order, and the desktop settings of the same file.
#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    /// The rules; later ones take over where they say something else.
    pub rules: Vec<Rule>,
    /// How long the pointer rests on arrange before its menu opens.
    pub arrange_menu_delay: Duration,
    /// A window opens at the size its app's last window floated at.
    pub remember_size: bool,
    /// Where a window opens when it floats.
    pub open_position: OpenPosition,
    /// Which end of a window's bar has its buttons.
    pub window_buttons: WindowButtons,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            rules: Vec::new(),
            arrange_menu_delay: ARRANGE_MENU_DELAY,
            remember_size: true,
            open_position: OpenPosition::Centre,
            window_buttons: WindowButtons::Trailing,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    arrange_menu_delay: Option<Spanned<f64>>,
    remember_size: Option<bool>,
    open_position: Option<OpenPosition>,
    window: Option<RawWindow>,
    #[serde(default)]
    rule: Vec<RawRule>,
}

/// `[window]`: how windows are drawn.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWindow {
    buttons: Option<WindowButtons>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    #[serde(rename = "match")]
    matcher: Spanned<RawMatch>,
    state: Option<Placement>,
    size: Option<Spanned<Vec<f64>>>,
    workspace: Option<Spanned<i64>>,
    layer: Option<Spanned<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMatch {
    app_id: Option<Spanned<String>>,
    title: Option<Spanned<String>>,
}

impl Rules {
    /// Read `rules.toml` from `source`. Unknown keys, wrong types and
    /// values out of range are errors with a line and column.
    pub fn parse(source: &str) -> Result<Rules, RulesError> {
        let file: File = toml::from_str(source)
            .map_err(|e| RulesError::at(source, e.span(), e.message().trim()))?;
        let err = |span: Range<usize>, message: &str| RulesError::at(source, Some(span), message);
        let mut rules = Rules::default();
        if let Some(d) = file.arrange_menu_delay {
            let secs = *d.get_ref();
            if !(0.0..=MAX_DELAY).contains(&secs) {
                return Err(err(d.span(), "the delay is between 0 and 10 seconds"));
            }
            rules.arrange_menu_delay = Duration::from_secs_f64(secs);
        }
        if let Some(remember) = file.remember_size {
            rules.remember_size = remember;
        }
        if let Some(position) = file.open_position {
            rules.open_position = position;
        }
        if let Some(buttons) = file.window.and_then(|w| w.buttons) {
            rules.window_buttons = buttons;
        }
        if file.rule.len() > MAX_RULES {
            return Err(RulesError::at(source, None, "at most 256 rules"));
        }
        for raw in file.rule {
            let span = raw.matcher.span();
            let m = raw.matcher.into_inner();
            let text = |p: Option<Spanned<String>>| -> Result<Option<Pattern>, RulesError> {
                match p {
                    Some(p) if p.get_ref().len() > limits::TEXT => {
                        Err(err(p.span(), "the pattern is too long"))
                    }
                    Some(p) => Ok(Some(Pattern::new(p.into_inner()))),
                    None => Ok(None),
                }
            };
            let matcher = Match {
                app_id: text(m.app_id)?,
                title: text(m.title)?,
            };
            if matcher == Match::default() {
                return Err(err(span, "a match needs `app_id` or `title`"));
            }
            let size = match raw.size {
                Some(s) => {
                    let ok = |v: f64| v.is_finite() && v > 0.0 && v <= MAX_SIDE;
                    let &[w, h] = s.get_ref().as_slice() else {
                        return Err(err(s.span(), "a size is two numbers: [width, height]"));
                    };
                    if !(ok(w) && ok(h)) {
                        return Err(err(
                            s.span(),
                            "a size is two numbers above 0, at most 16384",
                        ));
                    }
                    #[allow(clippy::cast_possible_truncation)]
                    Some(Size::new(w as f32, h as f32))
                }
                None => None,
            };
            let workspace = match raw.workspace {
                Some(n) => {
                    let v = *n.get_ref();
                    let max = i64::try_from(limits::WORKSPACES).unwrap_or(i64::MAX);
                    if !(1..=max).contains(&v) {
                        return Err(err(n.span(), "workspaces are numbered from 1 to 32"));
                    }
                    usize::try_from(v - 1).ok()
                }
                None => None,
            };
            let layer = match raw.layer {
                Some(l) if l.get_ref().is_empty() || l.get_ref().len() > limits::TEXT => {
                    return Err(err(l.span(), "a layer name is 1 to 256 bytes"));
                }
                Some(l) => Some(l.into_inner()),
                None => None,
            };
            rules.rules.push(Rule {
                matcher,
                actions: Actions {
                    state: raw.state,
                    size,
                    workspace,
                    layer,
                },
            });
        }
        Ok(rules)
    }

    /// The positions of the rules a window with this application id and
    /// title matches, in order.
    #[must_use]
    pub fn matching(&self, app_id: &str, title: &str) -> Vec<usize> {
        self.rules
            .iter()
            .enumerate()
            .filter(|(_, r)| r.matcher.matches(app_id, title))
            .map(|(i, _)| i)
            .collect()
    }

    /// What the rules at `positions` ask for together, later ones winning.
    #[must_use]
    pub fn actions(&self, positions: &[usize]) -> Actions {
        positions
            .iter()
            .filter_map(|&i| self.rules.get(i))
            .fold(Actions::default(), |acc, r| acc.then(&r.actions))
    }
}
