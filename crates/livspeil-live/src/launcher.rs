// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The app launcher (desk spec, slice S1): mod+Space opens a search over
//! the installed apps ([`crate::apps`]) floating near the top of the
//! desktop, above the windows.
//!
//! Typing filters at once ([`rank`]); with nothing typed, the apps opened
//! last come first ([`Recents`]). Up and Down move the selection, Enter
//! launches it, Escape, mod+Space or a press outside close it, and the
//! keyboard goes back to where it was. It is the widget [`Picker`] made
//! to float ([`Picker::float_at_top`]).
//!
//! Live does not start programs itself: whoever runs it sets a hook
//! ([`Launcher::set_hook`]) that is given the command. Nested Live starts
//! it as a client of its socket; augmented Live has no hook, so the
//! launcher lists apps but says that they start only in nested Live, and
//! launches nothing (a real app would open on the desktop Live runs in).

use std::cell::RefCell;
use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use livspeil_ui_core::{App, Model};
use livspeil_ui_widgets::{Env, Picker, PickerItem};

use crate::apps::AppEntry;
use crate::keys;
use crate::live::{Live, Notice, Topic};

/// The terminal a `Terminal=true` app runs in, with its argument before
/// the app's command.
pub const TERMINAL: [&str; 2] = ["alacritty", "-e"];

/// Rows shown at once; more scroll.
const ROWS: usize = 8;

/// How many recent apps are remembered.
const KEEP: usize = 32;

/// The largest recents file read.
const MAX_RECENTS_FILE: u64 = 256 * 1024;
/// A bounded retry keeps a hostile or abandoned name collision from making
/// launcher input block forever.
const RECENTS_TEMP_ATTEMPTS: u8 = 16;

/// Keep client-controlled command diagnostics useful without allowing a
/// malformed desktop entry to create an unbounded log record.
pub(crate) const MAX_COMMAND_LOG_BYTES: usize = 512;
const MAX_COMMAND_LOG_ARGS: usize = 64;

static NEXT_RECENTS_TEMP: AtomicU64 = AtomicU64::new(0);

/// What the launcher says when there is no hook.
const NOT_HERE: &str = "Apps start only in nested Live";

/// Starts a command: given the program and its arguments.
pub type LaunchHook = Rc<dyn Fn(&[String]) -> std::io::Result<()>>;

/// The command that starts `app`: its `Exec`, inside [`TERMINAL`] when it
/// runs in a terminal.
#[must_use]
pub fn command(app: &AppEntry) -> Vec<String> {
    let mut argv = Vec::with_capacity(app.exec.len() + 2);
    if app.terminal {
        argv.extend(TERMINAL.iter().map(|s| (*s).to_owned()));
    }
    argv.extend(app.exec.iter().cloned());
    argv
}

/// Bound arbitrary command text before it crosses the logging boundary.
pub(crate) fn bounded_log_text(text: &str) -> String {
    let mut result = String::new();
    let _ = append_log_text(&mut result, text, MAX_COMMAND_LOG_BYTES);
    result
}

/// Format an argv for diagnostics with both a byte and argument bound.
pub(crate) fn command_for_log(argv: &[String]) -> String {
    if argv.is_empty() {
        return "<empty>".to_owned();
    }
    let mut result = String::new();
    let mut truncated = false;
    for (index, argument) in argv.iter().enumerate().take(MAX_COMMAND_LOG_ARGS) {
        if index != 0 && append_log_text(&mut result, " ", MAX_COMMAND_LOG_BYTES) {
            truncated = true;
            break;
        }
        if append_log_text(&mut result, argument, MAX_COMMAND_LOG_BYTES) {
            truncated = true;
            break;
        }
    }
    if argv.len() > MAX_COMMAND_LOG_ARGS {
        truncated = true;
    }
    if truncated {
        mark_log_truncated(&mut result);
    }
    result
}

/// Append text without exceeding `limit`; return whether it was truncated.
fn append_log_text(output: &mut String, text: &str, limit: usize) -> bool {
    let remaining = limit.saturating_sub(output.len());
    if text.len() <= remaining {
        output.push_str(text);
        return false;
    }
    if remaining >= '…'.len_utf8() {
        let mut end = remaining - '…'.len_utf8();
        while !text.is_char_boundary(end) {
            end = end.saturating_sub(1);
        }
        output.push_str(&text[..end]);
        output.push('…');
    }
    true
}

fn mark_log_truncated(output: &mut String) {
    if output.ends_with('…') {
        return;
    }
    while output.len() + '…'.len_utf8() > MAX_COMMAND_LOG_BYTES {
        if output.pop().is_none() {
            return;
        }
    }
    output.push('…');
}

/// How well `app` matches `query` (lower first), if it does. The query is
/// lowercased and trimmed, and not empty.
///
/// 0: the name is the query. 1: the name starts with it. 2: a word of the
/// name starts with it ("code" in "Visual Studio Code"). 3: the generic
/// name or a keyword starts with it, or a word of them does. 4: its
/// letters are in the name in order ("vsc", "frfx"). 5: they are in the
/// generic name in order.
fn tier(app: &AppEntry, query: &str) -> Option<u8> {
    let name = app.name.to_lowercase();
    if name == query {
        return Some(0);
    }
    if name.starts_with(query) {
        return Some(1);
    }
    if word_start(&name, query) {
        return Some(2);
    }
    let generic = app.generic_name.to_lowercase();
    let starts = |field: &str| field.starts_with(query) || word_start(field, query);
    if starts(&generic) || app.keywords.iter().any(|k| starts(&k.to_lowercase())) {
        return Some(3);
    }
    let letters: String = query.chars().filter(|c| !c.is_whitespace()).collect();
    if subsequence(&name, &letters) {
        return Some(4);
    }
    if subsequence(&generic, &letters) {
        return Some(5);
    }
    None
}

/// Whether `query` is in `text` where a word starts (after a character
/// that is not a letter or digit).
fn word_start(text: &str, query: &str) -> bool {
    text.match_indices(query).any(|(at, _)| {
        text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric())
    })
}

/// Whether the characters of `letters` are in `text` in order.
fn subsequence(text: &str, letters: &str) -> bool {
    let mut chars = text.chars();
    letters.chars().all(|l| chars.any(|c| c == l))
}

/// The indices of the `apps` that `query` finds, best first.
///
/// With an empty query: every app, the `recent` ones first (most recent
/// first), then the rest by name. Otherwise those that match (see the
/// tiers of the match), better tiers first; within a tier recent apps
/// first, then by name.
#[must_use]
pub fn rank(apps: &[AppEntry], query: &str, recent: &[String]) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let recency = |app: &AppEntry| {
        recent
            .iter()
            .position(|id| *id == app.id)
            .unwrap_or(usize::MAX)
    };
    let mut found: Vec<(u8, usize, String, usize)> = apps
        .iter()
        .enumerate()
        .filter_map(|(i, app)| {
            let tier = if query.is_empty() {
                0
            } else {
                tier(app, &query)?
            };
            Some((tier, recency(app), app.name.to_lowercase(), i))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(.., i)| i).collect()
}

/// The apps launched last, kept in a file between runs (best effort: a
/// file that is missing or cannot be read is no recents, one that cannot
/// be written is left as it was).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Recents {
    path: Option<PathBuf>,
    ids: Vec<String>,
}

impl Recents {
    /// Recents in memory only, most recent first.
    #[must_use]
    pub fn new(ids: Vec<String>) -> Self {
        let mut recents = Recents { path: None, ids };
        recents.normalize();
        recents
    }

    /// The recents kept in the file at `path` (see [`recents_path`]);
    /// launches are written back to it.
    #[must_use]
    pub fn load(path: PathBuf) -> Self {
        let ids = read_recents(&path).unwrap_or_default();
        Recents {
            path: Some(path),
            ids,
        }
    }

    /// The desktop file ids, most recent first.
    #[must_use]
    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    /// `id` was launched: it comes first, and the file is written.
    pub fn note(&mut self, id: &str) {
        if id.is_empty() {
            return;
        }
        self.ids.retain(|i| i != id);
        self.ids.insert(0, id.to_owned());
        self.normalize();
        if let Some(path) = &self.path
            && let Err(e) = write_recents(path, &self.ids)
        {
            tracing::warn!(path = %path.display(), error = %e, "cannot write launcher recents");
        }
    }

    /// Restore the bounded, newest-first identity invariant at every public
    /// input boundary. Desktop-file IDs are untrusted data when loaded from
    /// disk or supplied by an embedding host.
    fn normalize(&mut self) {
        let mut unique = Vec::with_capacity(self.ids.len().min(KEEP));
        for id in self.ids.drain(..) {
            if !id.is_empty() && !unique.iter().any(|seen| seen == &id) {
                unique.push(id);
            }
            if unique.len() == KEEP {
                break;
            }
        }
        self.ids = unique;
    }
}

/// Where the recents are kept: `livspeil/launcher.toml` under
/// `$XDG_STATE_HOME` (default `~/.local/state`). `env` reads an
/// environment variable.
pub fn recents_path(env: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let absolute = |p: String| {
        let p = PathBuf::from(p);
        p.is_absolute().then_some(p)
    };
    let state = env("XDG_STATE_HOME").and_then(absolute).or_else(|| {
        env("HOME")
            .and_then(absolute)
            .map(|h| h.join(".local/state"))
    })?;
    Some(state.join("livspeil").join("launcher.toml"))
}

/// The ids in a recents file: `recent = ["foot.desktop", ...]`.
fn read_recents(path: &Path) -> Option<Vec<String>> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_RECENTS_FILE + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_RECENTS_FILE {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    let table: toml::Table = text.parse().ok()?;
    let list = table.get("recent")?.as_array()?;
    let mut ids: Vec<String> = Vec::new();
    for id in list.iter().filter_map(toml::Value::as_str) {
        if !id.is_empty() && !ids.iter().any(|i| i == id) {
            ids.push(id.to_owned());
        }
    }
    ids.truncate(KEEP);
    Some(ids)
}

/// Write the recents file through a uniquely named sibling so a crash never
/// leaves half of one and concurrent launchers never share a staging path.
/// `create_new` is important here: it also prevents a pre-existing symlink
/// from redirecting the temporary write.
fn write_recents(path: &Path, ids: &[String]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut text =
        String::from("# Apps opened from Live's launcher, most recent first.\nrecent = [\n");
    for id in ids {
        text.push_str("  \"");
        text.push_str(&toml_escape(id));
        text.push_str("\",\n");
    }
    text.push_str("]\n");
    let name = path
        .file_name()
        .unwrap_or_else(|| OsStr::new("launcher.toml"))
        .to_string_lossy();
    for _ in 0..RECENTS_TEMP_ATTEMPTS {
        let sequence = NEXT_RECENTS_TEMP.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".{name}.{}.{}.tmp", std::process::id(), sequence));
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let write = file
            .write_all(text.as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = write {
            let _ = std::fs::remove_file(&tmp);
            return Err(error);
        }
        return match std::fs::rename(&tmp, path) {
            Ok(()) => sync_directory(dir),
            Err(error) => {
                let _ = std::fs::remove_file(&tmp);
                Err(error)
            }
        };
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate a unique launcher recents temporary file",
    ))
}

/// Persist the directory entry created by the atomic rename where the
/// platform exposes directory fsync. Without this, a power loss can leave a
/// fully-synced temporary file but lose the new `launcher.toml` name.
fn sync_directory(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// `s` as the inside of a TOML basic string.
fn toml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out
}

/// What the launcher offers, shared with the picker's callbacks.
#[derive(Default)]
struct Catalog {
    apps: Vec<AppEntry>,
    recents: Recents,
    hook: Option<LaunchHook>,
    /// The apps last offered, as indices into `apps`, in order.
    shown: Vec<usize>,
}

/// The row of `app`: its name, and its generic name (or its program).
fn item(app: &AppEntry) -> PickerItem {
    let detail = if app.generic_name.is_empty() {
        app.exec.first().cloned().unwrap_or_default()
    } else {
        app.generic_name.clone()
    };
    PickerItem::new(app.name.clone(), detail)
}

/// The launcher's state, held in a model so [`Launcher`] stays a handle.
struct State {
    catalog: Rc<RefCell<Catalog>>,
}

/// The app launcher of a mounted desktop ([`crate::Mounted::launcher`]).
/// It starts with no apps and no hook: [`Launcher::set_apps`],
/// [`Launcher::set_recents`] and [`Launcher::set_hook`] give it them.
///
/// Its query field is named `launcher-query`, its rows
/// `launcher:<name>`, the line under them `launcher-note`.
#[derive(Clone, Copy, Debug)]
pub struct Launcher {
    picker: Picker,
    state: Model<State>,
}

impl Launcher {
    /// The launcher of the desktop `live`.
    pub(crate) fn new(app: &mut App, env: &Env, live: Model<Live>) -> Launcher {
        let catalog = Rc::new(RefCell::new(Catalog::default()));
        let source = {
            let catalog = catalog.clone();
            move |query: &str| {
                let c = &mut *catalog.borrow_mut();
                c.shown = rank(&c.apps, query, c.recents.ids());
                c.shown.iter().map(|&i| item(&c.apps[i])).collect()
            }
        };
        let on_pick = {
            let catalog = catalog.clone();
            move |picked: &PickerItem, app: &mut App| {
                // Rows are made from the apps in order: the first one that
                // looks like the row is it.
                let found = {
                    let c = catalog.borrow();
                    c.shown
                        .iter()
                        .find(|&&i| item(&c.apps[i]) == *picked)
                        .map(|&i| c.apps[i].clone())
                };
                if let Some(entry) = found {
                    launch(&catalog, live, app, &entry);
                }
            }
        };
        let picker = Picker::new(app, env, "launcher", "Apps", source, on_pick);
        picker.set_hints(app, "Search apps", "No app matches");
        picker.set_rows(app, ROWS);
        picker.close_on(app, keys::LAUNCHER);
        let state = app.new_model(State { catalog });
        Launcher { picker, state }
    }

    /// Offer `apps` (see [`crate::apps::installed`]).
    pub fn set_apps(self, app: &App, apps: Vec<AppEntry>) {
        let mut c = self.state.read(app).catalog.borrow_mut();
        c.apps = apps;
        c.shown.clear();
    }

    /// Put the apps launched last first, and remember launches there.
    pub fn set_recents(self, app: &App, recents: Recents) {
        self.state.read(app).catalog.borrow_mut().recents = recents;
    }

    /// The apps launched last, most recent first.
    #[must_use]
    pub fn recents(self, app: &App) -> Vec<String> {
        self.state.read(app).catalog.borrow().recents.ids().to_vec()
    }

    /// Start chosen apps with `hook`, given the program and its arguments
    /// ([`command`]). Without a hook the launcher starts nothing.
    pub fn set_hook(self, app: &App, hook: impl Fn(&[String]) -> std::io::Result<()> + 'static) {
        self.state.read(app).catalog.borrow_mut().hook = Some(Rc::new(hook));
    }

    /// Open it with an empty query and the keyboard in it.
    pub fn open(self, app: &mut App) {
        let hooked = self.state.read(app).catalog.borrow().hook.is_some();
        self.picker
            .set_note(app, if hooked { "" } else { NOT_HERE });
        // Near the top, as a search panel: a fifth of the way down.
        let top = (app.viewport().height * 0.2).round().max(24.0);
        self.picker.float_at_top(app, top);
        self.picker.open(app);
    }

    /// Close it without launching anything.
    pub fn close(self, app: &mut App) {
        self.picker.close(app);
    }

    /// Whether it is open.
    #[must_use]
    pub fn is_open(self, app: &App) -> bool {
        self.picker.is_open(app)
    }
}

/// Launch `entry` through the hook, or say why it cannot be.
fn launch(catalog: &Rc<RefCell<Catalog>>, live: Model<Live>, app: &mut App, entry: &AppEntry) {
    let hook = catalog.borrow().hook.clone();
    let Some(hook) = hook else {
        tell(live, app, None, format!("{NOT_HERE} (make nested)"));
        return;
    };
    let argv = command(entry);
    match hook(&argv) {
        Ok(()) => {
            catalog.borrow_mut().recents.note(&entry.id);
            live.update(app, |l, cx| {
                l.notify(Notice::Clear(Topic::Launcher));
                cx.notify();
            });
        }
        Err(e) => {
            tracing::warn!(command = %command_for_log(&argv), error = %e, "cannot start application");
            tell(
                live,
                app,
                Some("App not started"),
                format!("{}: {e}", entry.name),
            );
        }
    }
}

/// Show a notice about launching.
fn tell(live: Model<Live>, app: &mut App, title: Option<&'static str>, text: String) {
    live.update(app, |l, cx| {
        l.notify(Notice::Show {
            topic: Topic::Launcher,
            title,
            text,
            sticky: false,
        });
        cx.notify();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str, generic: &str, keywords: &[&str]) -> AppEntry {
        AppEntry {
            id: id.to_owned(),
            name: name.to_owned(),
            generic_name: generic.to_owned(),
            keywords: keywords.iter().map(|k| (*k).to_owned()).collect(),
            exec: vec![name.to_lowercase()],
            terminal: false,
            try_exec: None,
        }
    }

    fn apps() -> Vec<AppEntry> {
        vec![
            app("alacritty.desktop", "Alacritty", "Terminal", &["shell"]),
            app(
                "code.desktop",
                "Visual Studio Code",
                "Text Editor",
                &["vscode"],
            ),
            app(
                "firefox.desktop",
                "Firefox",
                "Web Browser",
                &["internet", "www"],
            ),
            app("foot.desktop", "Foot", "Terminal", &["shell", "prompt"]),
            app("footclient.desktop", "Foot Client", "Terminal", &[]),
            app(
                "gimp.desktop",
                "GNU Image Manipulation Program",
                "Image Editor",
                &[],
            ),
            app("nautilus.desktop", "Files", "File Manager", &["folder"]),
        ]
    }

    #[test]
    fn command_diagnostics_are_bounded_by_bytes_and_arguments() {
        let argv = (0..128)
            .map(|i| format!("{i}-{}", "界".repeat(64)))
            .collect::<Vec<_>>();
        let log = command_for_log(&argv);

        assert!(log.len() <= MAX_COMMAND_LOG_BYTES);
        assert!(log.ends_with('…'));
        assert!(log.is_char_boundary(log.len()));
    }

    #[test]
    fn short_command_diagnostics_are_preserved() {
        let argv = vec!["alacritty".to_owned(), "-e".to_owned(), "sh".to_owned()];
        assert_eq!(command_for_log(&argv), "alacritty -e sh");
        assert_eq!(bounded_log_text("text/plain"), "text/plain");
    }

    fn names(query: &str, recent: &[&str]) -> Vec<String> {
        let apps = apps();
        let recent: Vec<String> = recent.iter().map(|s| (*s).to_owned()).collect();
        rank(&apps, query, &recent)
            .into_iter()
            .map(|i| apps[i].name.clone())
            .collect()
    }

    #[test]
    fn an_empty_query_puts_recent_apps_first() {
        assert_eq!(
            names("", &[]),
            [
                "Alacritty",
                "Files",
                "Firefox",
                "Foot",
                "Foot Client",
                "GNU Image Manipulation Program",
                "Visual Studio Code"
            ]
        );
        assert_eq!(
            names("  ", &["foot.desktop", "gone.desktop", "code.desktop"])[..3],
            ["Foot", "Visual Studio Code", "Alacritty"]
        );
    }

    #[test]
    fn names_before_words_before_other_fields_before_letters() {
        // Exact, then starts with.
        assert_eq!(names("foot", &[]), ["Foot", "Foot Client"]);
        // A name starting with it, a word of a name, a generic name.
        assert_eq!(names("fi", &[]), ["Files", "Firefox", "Foot Client"]);
        assert_eq!(names("client", &[]), ["Foot Client"]);
        assert_eq!(names("code", &[]), ["Visual Studio Code"]);
        // Generic names and keywords.
        assert_eq!(names("term", &[]), ["Alacritty", "Foot", "Foot Client"]);
        assert_eq!(names("www", &[]), ["Firefox"]);
        assert_eq!(names("web browser", &[]), ["Firefox"]);
        // Letters in order, in the name and then in the generic name.
        assert_eq!(names("vsc", &[]), ["Visual Studio Code"]);
        assert_eq!(names("frfx", &[]), ["Firefox"]);
        assert_eq!(names("imgedtr", &[]), ["GNU Image Manipulation Program"]);
        assert_eq!(names("zzz", &[]), Vec::<String>::new());
        // Case does not matter.
        assert_eq!(names("FIREFOX", &[]), ["Firefox"]);
    }

    #[test]
    fn the_better_match_wins_over_recency_but_recency_breaks_ties() {
        // "Files" starts with "f"; so do Firefox, Foot and Foot Client.
        assert_eq!(names("f", &[])[..2], ["Files", "Firefox"]);
        assert_eq!(names("f", &["foot.desktop"])[..2], ["Foot", "Files"]);
        // A recent app that only matches by its letters stays behind a
        // name that starts with the query.
        assert_eq!(
            names("fo", &["firefox.desktop"]),
            ["Foot", "Foot Client", "Files", "Firefox"]
        );
    }

    #[test]
    fn terminal_apps_run_in_alacritty() {
        let mut htop = app("htop.desktop", "htop", "Process Viewer", &[]);
        assert_eq!(command(&htop), ["htop"]);
        htop.terminal = true;
        htop.exec = vec!["htop".into(), "-d".into(), "10".into()];
        assert_eq!(command(&htop), ["alacritty", "-e", "htop", "-d", "10"]);
    }

    #[test]
    fn recents_are_kept_in_a_file() {
        let dir = std::env::temp_dir().join(format!("livspeil-recents-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("livspeil").join("launcher.toml");
        let mut in_memory = Recents::new(vec![
            "a.desktop".into(),
            "".into(),
            "a.desktop".into(),
            "b.desktop".into(),
        ]);
        assert_eq!(in_memory.ids(), ["a.desktop", "b.desktop"]);
        in_memory.note("");
        assert_eq!(in_memory.ids(), ["a.desktop", "b.desktop"]);
        // No file yet: no recents.
        let mut r = Recents::load(path.clone());
        assert!(r.ids().is_empty());
        r.note("foot.desktop");
        r.note("odd \"name\"\\\u{1}.desktop");
        r.note("foot.desktop");
        assert_eq!(r.ids(), ["foot.desktop", "odd \"name\"\\\u{1}.desktop"]);
        let again = Recents::load(path.clone());
        assert_eq!(again.ids(), r.ids());
        // At most KEEP, the oldest go.
        for n in 0..40 {
            r.note(&format!("{n}.desktop"));
        }
        assert_eq!(r.ids().len(), KEEP);
        assert_eq!(r.ids()[0], "39.desktop");
        // A bad file is no recents, and is replaced at the next launch.
        for bad in [
            "not toml [",
            "recent = 3",
            "recent = [1, \"\", \"a\", \"a\"]",
        ] {
            std::fs::write(&path, bad).unwrap();
            let mut r = Recents::load(path.clone());
            assert!(r.ids().len() <= 1, "{bad}");
            r.note("b.desktop");
            assert_eq!(Recents::load(path.clone()).ids()[0], "b.desktop");
        }
        let oversized = format!(
            "recent = [\"x.desktop\"]\n{}",
            " ".repeat(MAX_RECENTS_FILE as usize)
        );
        std::fs::write(&path, oversized).unwrap();
        assert!(Recents::load(path.clone()).ids().is_empty());
        // A stale legacy staging file must not be reused or overwritten.
        let legacy_tmp = path.with_extension("toml.tmp");
        std::fs::write(&legacy_tmp, "stale").unwrap();
        r.note("collision.desktop");
        assert_eq!(Recents::load(path.clone()).ids()[0], "collision.desktop");
        assert_eq!(std::fs::read_to_string(legacy_tmp).unwrap(), "stale");
        // A folder that cannot be made: nothing is written, nothing fails.
        let blocked = dir.join("file");
        std::fs::write(&blocked, "").unwrap();
        let mut r = Recents::load(blocked.join("launcher.toml"));
        r.note("a.desktop");
        assert_eq!(r.ids(), ["a.desktop"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_recents_file_follows_the_base_directory_specification() {
        let env = |vars: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                vars.iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        assert_eq!(
            recents_path(env(&[("HOME", "/home/a")])),
            Some(PathBuf::from("/home/a/.local/state/livspeil/launcher.toml"))
        );
        assert_eq!(
            recents_path(env(&[("HOME", "/home/a"), ("XDG_STATE_HOME", "/s")])),
            Some(PathBuf::from("/s/livspeil/launcher.toml"))
        );
        assert_eq!(
            recents_path(env(&[("HOME", "/home/a"), ("XDG_STATE_HOME", "s")])),
            Some(PathBuf::from("/home/a/.local/state/livspeil/launcher.toml"))
        );
        assert_eq!(recents_path(env(&[])), None);
    }
}
