// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Livspeil's settings files, watched and applied the same way by every
//! host (D100, A39).
//!
//! The files live under `$XDG_CONFIG_HOME/livspeil/`: the UI kit's
//! `theme.toml`, `motion.toml` and `keymap.toml` in `ui/`, the desk's
//! `rules.toml` and `seat.toml` in `desk/`. [`ConfigFiles::watcher`] watches
//! all of them; its first poll reports each one that exists, so the same
//! path loads them at start and applies every later save. A mistake keeps
//! the last good settings and shows a notice naming the file, cleared when
//! the file is right again ([`settings_changed`]). The UI kit's files are
//! applied by the host's `apply_config_event`, `seat.toml` by the seat's
//! host (the session host), the rest here.

use std::path::PathBuf;
use std::rc::Rc;

use livspeil_ui_core::{App, KEYMAP_FILE, Keymap, Model};
use livspeil_ui_text::FamilyProblem;
use livspeil_ui_theme::{
    ConfigEvent, ConfigKind, ConfigWatcher, FontRole, THEME_FILE, Theme, Typography, config_dir,
};
use livspeil_ui_widgets::Env;

use crate::live::{Live, Notice, Topic};
use crate::seat::{SEAT_FILE, seat_path};
use crate::{RULES_TAG, rules_path};

/// The tag `seat.toml` is watched under.
pub const SEAT_TAG: &str = "desk-seat";

/// Where the settings files are. A path that is `None` is not watched.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigFiles {
    /// The UI kit's folder (`theme.toml`, `motion.toml`, `keymap.toml`).
    pub ui: Option<PathBuf>,
    /// `rules.toml`.
    pub rules: Option<PathBuf>,
    /// `seat.toml`.
    pub seat: Option<PathBuf>,
}

impl ConfigFiles {
    /// The files of this user (`$XDG_CONFIG_HOME`, else `~/.config`).
    #[must_use]
    pub fn from_env() -> Self {
        ConfigFiles {
            ui: config_dir(),
            rules: rules_path(),
            seat: seat_path(),
        }
    }

    /// A watcher on every file; a host applies the events it is given (a
    /// window has no seat, so its host leaves `seat.toml`'s alone). A
    /// folder that does not exist yet is watched too: a file made in it
    /// later is applied when it appears.
    #[must_use]
    pub fn watcher(&self) -> ConfigWatcher {
        let mut watcher = ConfigWatcher::new();
        if let Some(ui) = &self.ui {
            watcher.watch_dir(ui);
            watcher.watch(ui.join(KEYMAP_FILE), ConfigKind::Raw("keymap"));
        }
        if let Some(rules) = &self.rules {
            tracing::info!(path = %rules.display(), "watching window rules");
            watcher.watch(rules.clone(), ConfigKind::Raw(RULES_TAG));
        }
        if let Some(seat) = &self.seat {
            tracing::info!(path = %seat.display(), "watching the seat's settings");
            watcher.watch(seat.clone(), ConfigKind::Raw(SEAT_TAG));
        }
        watcher
    }
}

/// The part of a settings change that is the desktop's, the same in every
/// host: `rules.toml` is applied, and a file that cannot apply is shown in
/// a notice (cleared by its next good version). Called with every event
/// before the host applies the UI kit's files itself.
pub fn settings_changed(app: &mut App, live: Model<Live>, event: &ConfigEvent) {
    crate::rules_changed(app, live, event);
    // What shows settings reads them again.
    if let Some(read) = live.read(app).settings_read() {
        app.notify(read);
    }
    let notice = match event {
        ConfigEvent::Error { kind, error } => {
            let Some(file) = file_of(kind) else {
                return;
            };
            tracing::warn!(file, error = %error, "settings could not be applied");
            Some(settings_notice(file, &error.to_string()))
        }
        ConfigEvent::Raw {
            tag: "keymap",
            contents,
        } => match contents.as_deref().map(Keymap::parse) {
            Some(Err(error)) => {
                tracing::warn!(file = KEYMAP_FILE, error = %error, "keymap could not be applied");
                Some(settings_notice(KEYMAP_FILE, &error.to_string()))
            }
            _ => Some(applied(KEYMAP_FILE)),
        },
        ConfigEvent::Motion(_) => Some(applied("motion.toml")),
        ConfigEvent::Theme(theme) => Some(
            live.read(app)
                .family_check()
                .and_then(|check| type_notice(theme, check.as_ref()))
                .unwrap_or_else(|| applied(THEME_FILE)),
        ),
        ConfigEvent::Raw { .. } => None,
    };
    if let Some(notice) = notice {
        notify(app, live, notice);
    }
}

/// Whether a font family can draw, and if not, why.
pub type FamilyCheck = Rc<dyn Fn(&str) -> Option<FamilyProblem>>;

/// The check of the fonts of `env`, those Live measures and draws with.
pub(crate) fn family_check(env: &Env) -> FamilyCheck {
    let env = env.clone();
    Rc::new(move |family| env.fonts().family_problem(family))
}

/// The notice for the families `theme` names that cannot draw: their text
/// is in Livspeil's default for the role, and the notice says which
/// setting and why, until the file names families that draw (D128).
pub(crate) fn type_notice(
    theme: &Theme,
    check: &dyn Fn(&str) -> Option<FamilyProblem>,
) -> Option<Notice> {
    let problems: Vec<String> = FontRole::ALL
        .into_iter()
        .filter_map(|role| {
            let family = &theme.tokens.typography.get(role).family;
            if *family == Typography::livspeil().get(role).family {
                return None;
            }
            let problem = check(family)?;
            Some(format!(
                "fonts.{}.family: \"{family}\" {problem}; Livspeil's default is used",
                role.key()
            ))
        })
        .collect();
    if problems.is_empty() {
        return None;
    }
    tracing::warn!(problems = ?problems, "a font family cannot draw");
    Some(Notice::Show {
        topic: Topic::Settings(THEME_FILE),
        title: Some("Font not available"),
        text: named(THEME_FILE, &problems.join("; ")),
        sticky: true,
    })
}

/// `file` reads: said in the log, so that a save that changed nothing can
/// be told from one that was not seen, and its mistake is cleared.
fn applied(file: &'static str) -> Notice {
    tracing::info!(file, "settings read");
    Notice::Clear(Topic::Settings(file))
}

/// Show `notice` on the desktop.
pub(crate) fn notify(app: &mut App, live: Model<Live>, notice: Notice) {
    live.update(app, |l, cx| {
        l.notify(notice);
        cx.notify();
    });
}

/// The notice for `file` that could not be applied: the last good
/// settings stay. Names the file once, whether `error` does or not.
pub(crate) fn settings_notice(file: &'static str, error: &str) -> Notice {
    let text = named(file, error);
    Notice::Show {
        topic: Topic::Settings(file),
        title: Some("Settings not applied"),
        text,
        sticky: true,
    }
}

/// A mistake in `file`, the file named once, whether `error` does or
/// not: the words of its notice, and of the Settings app's refusal.
pub(crate) fn named(file: &str, error: &str) -> String {
    if error.starts_with(file) {
        error.to_owned()
    } else {
        format!("{file}: {error}")
    }
}

/// The file an error event is about; `None` for the rules, which notice
/// their own.
fn file_of(kind: &ConfigKind) -> Option<&'static str> {
    match kind {
        ConfigKind::Motion => Some("motion.toml"),
        ConfigKind::Theme => Some("theme.toml"),
        ConfigKind::Raw("keymap") => Some(KEYMAP_FILE),
        ConfigKind::Raw(SEAT_TAG) => Some(SEAT_FILE),
        ConfigKind::Raw(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_is_watched_under_its_tag() {
        let files = ConfigFiles {
            ui: Some("/c/livspeil/ui".into()),
            rules: Some("/c/livspeil/desk/rules.toml".into()),
            seat: Some("/c/livspeil/desk/seat.toml".into()),
        };
        // Nothing exists: the first poll reports nothing (defaults).
        assert!(files.watcher().poll_now().is_empty());
        assert_eq!(file_of(&ConfigKind::Raw(SEAT_TAG)), Some(SEAT_FILE));
        assert_eq!(file_of(&ConfigKind::Raw(RULES_TAG)), None);
    }

    /// A family that cannot draw is noticed with its setting and why; one
    /// that draws, or Livspeil's own, is not.
    #[test]
    fn a_missing_family_is_noticed_by_its_setting() {
        let check = |family: &str| match family {
            "Gone Sans" => Some(FamilyProblem::NotInstalled),
            "Broken Mono" => Some(FamilyProblem::Unreadable),
            _ => None,
        };
        let theme = |source: &str| Theme::parse(source).unwrap();
        assert!(type_notice(&Theme::default(), &check).is_none());
        let present = theme("[fonts.sans]\nfamily = \"Here Sans\"\n");
        assert!(type_notice(&present, &check).is_none());
        let source =
            "[fonts.sans]\nfamily = \"Gone Sans\"\n[fonts.mono]\nfamily = \"Broken Mono\"\n";
        let Some(Notice::Show { topic, text, .. }) = type_notice(&theme(source), &check) else {
            panic!("a notice");
        };
        assert_eq!(topic, Topic::Settings(THEME_FILE));
        assert_eq!(
            text,
            "theme.toml: fonts.sans.family: \"Gone Sans\" is not installed; Livspeil's default \
             is used; fonts.mono.family: \"Broken Mono\" cannot be read; Livspeil's default is used"
        );
    }

    #[test]
    fn a_mistake_names_its_file_and_stays_until_cleared() {
        let Notice::Show {
            topic,
            text,
            sticky,
            ..
        } = settings_notice(
            SEAT_FILE,
            "vrr \"sometimes\": \"auto\", \"fullscreen\" or \"off\"",
        )
        else {
            panic!("a notice to show");
        };
        assert_eq!(topic, Topic::Settings(SEAT_FILE));
        assert!(text.starts_with("seat.toml: vrr"));
        assert!(sticky);
        let Notice::Show { text, .. } = settings_notice("theme.toml", "theme.toml:3:1: no") else {
            panic!("a notice to show");
        };
        assert_eq!(text, "theme.toml:3:1: no", "the file named once");
    }
}
