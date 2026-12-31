// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Installed apps, read from their desktop entries (the XDG Desktop Entry
//! specification, version 1.5): what the launcher offers and starts, and the
//! name of the app behind a window. A [`Catalog`] holds them as last read.
//!
//! Entries are read from `applications/` under `$XDG_DATA_HOME` (default
//! `~/.local/share`) and then under each of `$XDG_DATA_DIRS` (default
//! `/usr/local/share:/usr/share`), subfolders included. A desktop file id
//! (`org.gnome.Nautilus.desktop`, or `kde-foo.desktop` for `kde/foo.desktop`)
//! is taken from the first folder that has it, even when that entry is
//! hidden or cannot be read: that is how a person hides or overrides a
//! system entry.
//!
//! An app is shown when its entry is `Type=Application`, has a `Name` and
//! an `Exec`, is neither `Hidden` nor `NoDisplay`, its `TryExec` (if any)
//! is installed, and `OnlyShowIn` / `NotShowIn` (if any) allow the desktop
//! named [`DESKTOP`]. Localised keys (`Name[de]`) are not read yet.
//!
//! The files are untrusted: a file that is not UTF-8, too large, or whose
//! `Exec` cannot be read is skipped, never a panic.

#![forbid(unsafe_code)]

mod catalog;

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

pub use catalog::Catalog;

/// The desktop's name for `OnlyShowIn` and `NotShowIn`.
pub const DESKTOP: &str = "Livspeil";

/// The id of Livspeil's Settings app, which is built into the desktop
/// rather than installed: the launcher, the dock and the manta's menu start
/// it by this id.
pub const SETTINGS: &str = "livspeil.settings.desktop";

/// The largest desktop file read; larger ones are skipped.
const MAX_FILE: u64 = 64 * 1024;
/// How deep subfolders of an `applications` folder are read.
const MAX_DEPTH: usize = 4;
/// How many files are looked at in all, so a huge folder cannot stall
/// the launcher.
const MAX_FILES: usize = 8192;

/// An app the launcher offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    /// Its desktop file id, such as `foot.desktop`.
    pub id: String,
    /// `Name`.
    pub name: String,
    /// `GenericName` (empty when there is none), such as "Web Browser".
    pub generic_name: String,
    /// `Keywords`.
    pub keywords: Vec<String>,
    /// `Categories`: the freedesktop menu categories it is in, such as
    /// `TerminalEmulator`.
    pub categories: Vec<String>,
    /// `Icon`: the name of its icon in the icon folders, or a path.
    pub icon: Option<String>,
    /// `Exec` as a program and its arguments, field codes removed.
    pub exec: Vec<String>,
    /// `Terminal`: it runs in a terminal.
    pub terminal: bool,
    /// `TryExec`: the program that must be installed for it to be shown.
    pub try_exec: Option<String>,
    /// `StartupWMClass`: what its windows call themselves, when that is not
    /// its id.
    pub window_class: Option<String>,
}

impl AppEntry {
    /// Whether a window that calls its app `app_id` is this app's: by its
    /// desktop file id, as Wayland apps do, or by its window class. X11 apps
    /// are not careful with capitals.
    #[must_use]
    pub fn is_of(&self, app_id: &str) -> bool {
        let class = self.window_class.as_deref();
        !app_id.is_empty()
            && (self.has_id(app_id)
                || class.is_some_and(|class| class.eq_ignore_ascii_case(app_id)))
    }

    fn has_id(&self, app_id: &str) -> bool {
        let id = self.id.strip_suffix(".desktop").unwrap_or(&self.id);
        id.eq_ignore_ascii_case(app_id)
    }
}

/// The entry of the app whose windows say `app_id`: the one with that id, and
/// only then one with it as its window class, which a shortcut to a page
/// shares with its browser.
#[must_use]
pub fn app_of<'a>(entries: &'a [AppEntry], app_id: &str) -> Option<&'a AppEntry> {
    let mut its = entries.iter().filter(|e| e.is_of(app_id));
    let first = its.clone().next();
    its.find(|e| e.has_id(app_id)).or(first)
}

/// Why a desktop entry is not offered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Skip {
    /// It has no `[Desktop Entry]` group.
    NoGroup,
    /// Its `Type` is not `Application` (a `Link`, a `Directory`).
    NotApplication,
    /// `Hidden=true`: it is deleted.
    Hidden,
    /// `NoDisplay=true`: not for menus.
    NoDisplay,
    /// `OnlyShowIn` or `NotShowIn` leave this desktop out.
    NotShownHere,
    /// It has no `Name`.
    NoName,
    /// It has no `Exec` (or nothing is left of it without field codes).
    NoExec,
    /// Its `Exec` cannot be read; the reason.
    BadExec(String),
}

impl std::fmt::Display for Skip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Skip::NoGroup => f.write_str("no [Desktop Entry] group"),
            Skip::NotApplication => f.write_str("not an application"),
            Skip::Hidden => f.write_str("hidden"),
            Skip::NoDisplay => f.write_str("not for menus (NoDisplay)"),
            Skip::NotShownHere => f.write_str("not shown on this desktop"),
            Skip::NoName => f.write_str("no Name"),
            Skip::NoExec => f.write_str("no Exec"),
            Skip::BadExec(why) => write!(f, "Exec: {why}"),
        }
    }
}

/// Read the desktop entry `text` of the desktop file id `id`.
///
/// # Errors
/// [`Skip`] says why the entry is not offered.
pub fn parse(id: &str, text: &str) -> Result<AppEntry, Skip> {
    let keys = group(text).ok_or(Skip::NoGroup)?;
    let get = |key: &str| {
        keys.iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.as_str())
    };
    let boolean = |key: &str| get(key).is_some_and(|v| v.trim() == "true");
    if get("Type").map(str::trim) != Some("Application") {
        return Err(Skip::NotApplication);
    }
    if boolean("Hidden") {
        return Err(Skip::Hidden);
    }
    if boolean("NoDisplay") {
        return Err(Skip::NoDisplay);
    }
    let names = |key: &str| get(key).map(list);
    if names("OnlyShowIn").is_some_and(|l| !l.iter().any(|d| d == DESKTOP))
        || names("NotShowIn").is_some_and(|l| l.iter().any(|d| d == DESKTOP))
    {
        return Err(Skip::NotShownHere);
    }
    let name = get("Name").map(unescape).unwrap_or_default();
    if name.trim().is_empty() {
        return Err(Skip::NoName);
    }
    let exec = get("Exec").map(unescape).ok_or(Skip::NoExec)?;
    let exec = split_exec(&exec).map_err(Skip::BadExec)?;
    if exec.is_empty() {
        return Err(Skip::NoExec);
    }
    let text = |key: &str| {
        let value = get(key).map(unescape)?.trim().to_owned();
        (!value.is_empty()).then_some(value)
    };
    Ok(AppEntry {
        id: id.to_owned(),
        name: name.trim().to_owned(),
        generic_name: get("GenericName")
            .map(unescape)
            .unwrap_or_default()
            .trim()
            .to_owned(),
        keywords: names("Keywords").unwrap_or_default(),
        categories: names("Categories").unwrap_or_default(),
        icon: text("Icon"),
        exec,
        terminal: boolean("Terminal"),
        try_exec: text("TryExec"),
        window_class: text("StartupWMClass"),
    })
}

/// The keys of the `[Desktop Entry]` group, unlocalised, as written (the
/// first of a key written twice); `None` when there is no such group.
fn group(text: &str) -> Option<Vec<(&str, String)>> {
    let mut keys: Vec<(&str, String)> = Vec::new();
    let mut inside = false;
    let mut found = false;
    for line in text.lines() {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            inside = line.trim_end() == "[Desktop Entry]";
            found |= inside;
            continue;
        }
        if !inside {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim_end();
        // Localised keys (`Name[de]`) and keys that are not keys.
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            continue;
        }
        if !keys.iter().any(|(k, _)| *k == key) {
            keys.push((key, value.trim_start().to_owned()));
        }
    }
    found.then_some(keys)
}

/// A string value with its escapes (`\s`, `\n`, `\t`, `\r`, `\\`) read; an
/// unknown escape is kept as written.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// A list value: items separated by `;` (`\;` is a `;` inside an item),
/// each unescaped; empty items are dropped.
fn list(value: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut item = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(';') => item.push(';'),
                Some(other) => {
                    item.push('\\');
                    item.push(other);
                }
                None => item.push('\\'),
            },
            ';' => items.push(std::mem::take(&mut item)),
            _ => item.push(c),
        }
    }
    items.push(item);
    items
        .iter()
        .map(|i| unescape(i).trim().to_owned())
        .filter(|i| !i.is_empty())
        .collect()
}

/// Split an `Exec` value (string escapes already read) into a program and
/// its arguments, as the specification quotes them: arguments are
/// separated by spaces; inside double quotes `\"`, `` \` ``, `\$` and
/// `\\` stand for the character. Field codes are removed, since the
/// launcher opens no file or URL: `%f %F %u %U %i %c %k` and the
/// deprecated `%d %D %n %N %v %m`; an argument that was only field codes
/// goes. `%%` is a `%`.
///
/// # Errors
/// An unknown field code or a quote that is not closed.
pub fn split_exec(exec: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut arg = String::new();
    // The argument has quotes (so it stays, even empty), or had a field
    // code (so it goes when empty).
    let (mut quoted, mut coded, mut started) = (false, false, false);
    let mut in_quotes = false;
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                quoted = true;
            }
            '\\' if in_quotes => match chars.next() {
                Some(e @ ('"' | '`' | '$' | '\\')) => arg.push(e),
                Some(other) => {
                    arg.push('\\');
                    arg.push(other);
                }
                None => return Err("a quote is not closed".to_owned()),
            },
            '%' => match chars.next() {
                Some('%') => arg.push('%'),
                Some(
                    'f' | 'F' | 'u' | 'U' | 'i' | 'c' | 'k' | 'd' | 'D' | 'n' | 'N' | 'v' | 'm',
                ) => {
                    coded = true;
                }
                Some(other) => return Err(format!("unknown field code %{other}")),
                None => return Err("a % ends it".to_owned()),
            },
            ' ' | '\t' | '\n' if !in_quotes => {
                if started {
                    if quoted || !(coded && arg.is_empty()) {
                        args.push(std::mem::take(&mut arg));
                    }
                    arg.clear();
                    (quoted, coded, started) = (false, false, false);
                }
                continue;
            }
            _ => arg.push(c),
        }
        started = true;
    }
    if in_quotes {
        return Err("a quote is not closed".to_owned());
    }
    if started && (quoted || !(coded && arg.is_empty())) {
        args.push(arg);
    }
    Ok(args)
}

/// The `applications` folders to read, first first: under
/// `$XDG_DATA_HOME` (default `~/.local/share`), then under each of
/// `$XDG_DATA_DIRS` (default `/usr/local/share:/usr/share`). `env` reads
/// an environment variable; paths that are not absolute are ignored, as
/// the base directory specification says.
pub fn data_dirs(env: impl Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let absolute = |p: &str| {
        let p = PathBuf::from(p);
        p.is_absolute().then_some(p)
    };
    let home = env("XDG_DATA_HOME")
        .as_deref()
        .and_then(absolute)
        .or_else(|| {
            env("HOME")
                .as_deref()
                .and_then(absolute)
                .map(|h| h.join(".local/share"))
        });
    let system = env("XDG_DATA_DIRS")
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    let mut dirs: Vec<PathBuf> = Vec::new();
    for dir in home
        .into_iter()
        .chain(system.split(':').filter_map(absolute))
    {
        let dir = dir.join("applications");
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// The apps in `dirs` (first first, see [`data_dirs`]) that are offered,
/// ordered by name. `installed` says whether a `TryExec` program is
/// installed.
pub fn scan(dirs: &[PathBuf], installed: impl Fn(&str) -> bool) -> Vec<AppEntry> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    let mut budget = MAX_FILES;
    for dir in dirs {
        let mut files = Vec::new();
        walk(dir, "", 0, &mut files, &mut budget);
        // In a fixed order, whatever order the folder lists them in.
        files.sort();
        for (id, path) in files {
            if !seen.insert(id.clone()) {
                continue;
            }
            let Some(text) = read(&path) else {
                continue;
            };
            if let Ok(app) = parse(&id, &text)
                && app.try_exec.as_deref().is_none_or(&installed)
            {
                apps.push(app);
            }
        }
    }
    sort_by_name(&mut apps);
    apps
}

/// Order `apps` by name, ignoring case, then by id.
fn sort_by_name(apps: &mut [AppEntry]) {
    apps.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// The installed apps, read again when they change: an app installed or
/// removed while the session runs adds or removes its `.desktop` file,
/// which changes its folder's modification time.
#[derive(Clone, Debug)]
pub struct Installed {
    dirs: Vec<PathBuf>,
    path: Option<std::ffi::OsString>,
    /// The folders' modification times when the apps were last read.
    stamp: Vec<Option<std::time::SystemTime>>,
}

/// How many subfolders of an `applications` folder are watched (walked
/// ones are bounded the same way).
const MAX_WATCHED_SUBDIRS: usize = 64;

impl Installed {
    /// The folders of [`data_dirs`] and the `PATH` of this process's
    /// environment, not read yet.
    #[must_use]
    pub fn from_env() -> Self {
        Self::new(
            data_dirs(|k| std::env::var(k).ok()),
            std::env::var_os("PATH"),
        )
    }

    /// The apps in `dirs` (see [`data_dirs`]) whose `TryExec` is on `path`,
    /// not read yet.
    #[must_use]
    pub fn new(dirs: Vec<PathBuf>, path: Option<std::ffi::OsString>) -> Self {
        Installed {
            dirs,
            path,
            stamp: Vec::new(),
        }
    }

    /// The data folders the apps are in, which hold their icons too.
    #[must_use]
    pub fn data_dirs(&self) -> Vec<PathBuf> {
        self.dirs
            .iter()
            .filter_map(|dir| dir.parent().map(Path::to_owned))
            .collect()
    }

    /// Read the apps now, and remember the folders' times.
    #[must_use]
    pub fn scan(&mut self) -> Vec<AppEntry> {
        self.stamp = stamp(&self.dirs);
        let path = self.path.clone();
        scan(&self.dirs, |program| on_path(program, path.as_deref()))
    }

    /// The apps, if a folder changed since they were last read (or they
    /// never were): a few `stat` calls when nothing did.
    pub fn changed(&mut self) -> Option<Vec<AppEntry>> {
        (self.stamp.is_empty() || stamp(&self.dirs) != self.stamp).then(|| self.scan())
    }
}

/// The modification times of `dirs` and of their subfolders (missing ones
/// are `None`, so a folder made later is a change).
fn stamp(dirs: &[PathBuf]) -> Vec<Option<std::time::SystemTime>> {
    let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let mut out = Vec::with_capacity(dirs.len());
    for dir in dirs {
        out.push(mtime(dir));
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut subdirs: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .collect();
        subdirs.sort();
        subdirs.truncate(MAX_WATCHED_SUBDIRS);
        out.extend(subdirs.iter().map(|d| mtime(d)));
    }
    out
}

/// Collect the `.desktop` files under `dir` with their ids (`prefix` is
/// the id of the folder so far).
fn walk(
    dir: &Path,
    prefix: &str,
    depth: usize,
    out: &mut Vec<(String, PathBuf)>,
    budget: &mut usize,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        // Follow file links: entries are often links into a package. Do not
        // recurse through directory links, however. A user-controlled XDG
        // data directory must not turn a bounded scan into an implicit walk
        // of an unrelated tree (or a symlink loop).
        let Ok(link_meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if link_meta.is_dir() {
            if depth < MAX_DEPTH {
                walk(&path, &format!("{prefix}{name}-"), depth + 1, out, budget);
            }
        } else {
            let is_file = link_meta.is_file()
                || (link_meta.is_symlink()
                    && std::fs::metadata(&path).is_ok_and(|meta| meta.is_file()));
            if !is_file {
                continue;
            }
            let Some(stem) = name.strip_suffix(".desktop") else {
                continue;
            };
            if stem.is_empty() {
                continue;
            }
            out.push((format!("{prefix}{name}"), path));
        }
    }
}

/// The file at `path` as text, if it is UTF-8 and not too large.
fn read(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_FILE {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Whether `program` is installed: a path to an executable file, or the
/// name of one in a folder of `path` (`$PATH`).
pub fn on_path(program: &str, path: Option<&std::ffi::OsStr>) -> bool {
    let candidate = Path::new(program);
    if candidate.is_absolute() {
        return executable(candidate);
    }
    if program.contains('/') {
        return false;
    }
    path.is_some_and(|p| std::env::split_paths(p).any(|dir| executable(&dir.join(program))))
}

fn executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(body: &str) -> String {
        format!("[Desktop Entry]\nType=Application\n{body}")
    }

    #[test]
    fn an_app_installed_later_is_read_when_its_folder_changes() {
        let home = tempfile::tempdir().expect("temp dir");
        let dir = home.path().join("applications");
        std::fs::create_dir_all(&dir).expect("folder");
        std::fs::write(dir.join("foot.desktop"), entry("Name=Foot\nExec=foot\n")).expect("write");
        let mut installed = Installed::new(vec![dir.clone()], None);
        let first = installed.scan();
        assert_eq!(first.len(), 1);
        assert!(installed.changed().is_none(), "nothing changed");
        std::fs::write(
            dir.join("spotify.desktop"),
            entry("Name=Spotify\nExec=spotify\n"),
        )
        .expect("write");
        let now = installed.changed().expect("the new app is read");
        assert_eq!(
            now.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
            ["Foot", "Spotify"]
        );
        assert!(installed.changed().is_none());
    }

    #[test]
    fn a_plain_entry() {
        let text = "# A comment\n\n[Desktop Entry]\nType=Application\nName=Foot\n\
                    Name[de]=Fuß\nGenericName=Terminal\nKeywords=shell;prompt;command;\n\
                    Categories=System;TerminalEmulator;\n\
                    Exec=foot\nTerminal=false\n\n[Desktop Action server]\nName=Server\n\
                    Exec=foot --server\n";
        let app = parse("foot.desktop", text).unwrap();
        assert_eq!(app.id, "foot.desktop");
        assert_eq!(app.name, "Foot");
        assert_eq!(app.generic_name, "Terminal");
        assert_eq!(app.keywords, ["shell", "prompt", "command"]);
        assert_eq!(app.categories, ["System", "TerminalEmulator"]);
        assert_eq!(app.exec, ["foot"]);
        assert!(!app.terminal);
        assert_eq!(app.try_exec, None);
    }

    #[test]
    fn spaces_around_the_equals_sign_and_escapes() {
        let app = parse(
            "a.desktop",
            &entry("Name = A\\sB\\\\C \nKeywords=one\\;two;three\nExec = a\nTerminal = true\n"),
        )
        .unwrap();
        assert_eq!(app.name, "A B\\C");
        assert_eq!(app.keywords, ["one;two", "three"]);
        assert!(app.terminal);
    }

    #[test]
    fn what_is_not_offered() {
        let skip = |text: &str| parse("x.desktop", text).unwrap_err();
        assert_eq!(skip("Name=X\nExec=x\n"), Skip::NoGroup);
        assert_eq!(
            skip("[Desktop Entry]\nType=Link\nName=X\nURL=https://example.org\n"),
            Skip::NotApplication
        );
        assert_eq!(
            skip("[Desktop Entry]\nName=X\nExec=x\n"),
            Skip::NotApplication
        );
        assert_eq!(skip(&entry("Name=X\nExec=x\nHidden=true\n")), Skip::Hidden);
        assert_eq!(
            skip(&entry("Name=X\nExec=x\nNoDisplay=true\n")),
            Skip::NoDisplay
        );
        assert_eq!(
            skip(&entry("Name=X\nExec=x\nOnlyShowIn=GNOME;KDE;\n")),
            Skip::NotShownHere
        );
        assert_eq!(
            skip(&entry("Name=X\nExec=x\nNotShowIn=Livspeil;\n")),
            Skip::NotShownHere
        );
        assert_eq!(skip(&entry("Exec=x\n")), Skip::NoName);
        assert_eq!(skip(&entry("Name=  \nExec=x\n")), Skip::NoName);
        assert_eq!(skip(&entry("Name=X\n")), Skip::NoExec);
        assert_eq!(skip(&entry("Name=X\nExec=%U\n")), Skip::NoExec);
        assert!(matches!(
            skip(&entry("Name=X\nExec=x \"unclosed\n")),
            Skip::BadExec(_)
        ));
        assert!(matches!(
            skip(&entry("Name=X\nExec=x %z\n")),
            Skip::BadExec(_)
        ));
        // Shown when this desktop is named, or not left out.
        assert!(
            parse(
                "x.desktop",
                &entry("Name=X\nExec=x\nOnlyShowIn=Livspeil;\n")
            )
            .is_ok()
        );
        assert!(parse("x.desktop", &entry("Name=X\nExec=x\nNotShowIn=GNOME;\n")).is_ok());
        assert!(parse("x.desktop", &entry("Name=X\nExec=x\nNoDisplay=false\n")).is_ok());
    }

    #[test]
    fn broken_lines_and_garbage_are_survived() {
        let text = "[Desktop Entry\n=\n==\nType=Application\nName=X\nNo equals sign\n\
                    Bad Key=1\nExec=x\nName=Second\n[\n";
        let app = parse("x.desktop", text);
        // `[Desktop Entry` is no group header for it, so the keys after it
        // belong to no group.
        assert_eq!(app, Err(Skip::NoGroup));
        let text = "[Desktop Entry]\n=\n==\nType=Application\nName=X\nNo equals sign\n\
                    Bad Key=1\nExec=x\nName=Second\n";
        let app = parse("x.desktop", text).unwrap();
        // The first of a key written twice.
        assert_eq!(app.name, "X");
        for text in [
            "",
            "\0\0\0",
            "[",
            "[Desktop Entry]",
            "[Desktop Entry]\nExec=\"",
            "%",
        ] {
            let _ = parse("x.desktop", text);
        }
    }

    #[test]
    fn field_codes_go() {
        let split = |s: &str| split_exec(s).unwrap();
        assert_eq!(split("firefox %u"), ["firefox"]);
        assert_eq!(split("gimp-2.10 %U"), ["gimp-2.10"]);
        assert_eq!(split("app %f %F %i %c %k --x"), ["app", "--x"]);
        assert_eq!(split("app --file=%f"), ["app", "--file="]);
        assert_eq!(split("app 100%%"), ["app", "100%"]);
        assert_eq!(split("app %d %D %n %N %v %m"), ["app"]);
        assert_eq!(split("  app   -a\t-b  "), ["app", "-a", "-b"]);
        assert_eq!(split(""), Vec::<String>::new());
        assert!(split_exec("app %q").is_err());
        assert!(split_exec("app %").is_err());
    }

    #[test]
    fn quoting() {
        let split = |s: &str| split_exec(s).unwrap();
        assert_eq!(
            split(r#""/opt/My App/bin/app" --name "two words""#),
            ["/opt/My App/bin/app", "--name", "two words"]
        );
        assert_eq!(
            split(r#"sh -c "echo \"hi\" \$HOME \`x\` \\""#),
            ["sh", "-c", r#"echo "hi" $HOME `x` \"#]
        );
        // An empty quoted argument stays; quotes join with what is around.
        assert_eq!(split(r#"app "" a"b"c"#), ["app", "", "abc"]);
        assert!(split_exec(r#"app "open"#).is_err());
        assert!(split_exec(r#"app "ends with \"#).is_err());
        // Escapes of the file come first: `\\` in the file is one `\` for
        // the quoting.
        let app = parse(
            "q.desktop",
            &entry("Name=Q\nExec=sh -c \"echo \\\\\"hi\\\\\"\"\n"),
        )
        .unwrap();
        assert_eq!(app.exec, ["sh", "-c", "echo \"hi\""]);
    }

    #[test]
    fn data_dirs_follow_the_base_directory_specification() {
        let env = |vars: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                vars.iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        assert_eq!(
            data_dirs(env(&[("HOME", "/home/a")])),
            [
                PathBuf::from("/home/a/.local/share/applications"),
                PathBuf::from("/usr/local/share/applications"),
                PathBuf::from("/usr/share/applications"),
            ]
        );
        assert_eq!(
            data_dirs(env(&[
                ("HOME", "/home/a"),
                ("XDG_DATA_HOME", "/d"),
                ("XDG_DATA_DIRS", "/x:relative::/y:/x"),
            ])),
            [
                PathBuf::from("/d/applications"),
                PathBuf::from("/x/applications"),
                PathBuf::from("/y/applications"),
            ]
        );
        // A relative XDG_DATA_HOME is ignored.
        assert_eq!(
            data_dirs(env(&[("HOME", "/h"), ("XDG_DATA_HOME", "rel")]))[0],
            PathBuf::from("/h/.local/share/applications")
        );
    }

    /// A folder of its own under the system's temporary folder, removed
    /// when dropped.
    struct Tmp(PathBuf);

    impl Tmp {
        fn new(name: &str) -> Tmp {
            let dir =
                std::env::temp_dir().join(format!("livspeil-apps-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Tmp(dir)
        }

        fn write(&self, rel: &str, bytes: impl AsRef<[u8]>) {
            let path = self.0.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn earlier_folders_win_and_bad_files_are_skipped() {
        let tmp = Tmp::new("scan");
        let (user, system) = (tmp.0.join("user"), tmp.0.join("system"));
        let app = |name: &str, extra: &str| entry(&format!("Name={name}\nExec=x\n{extra}"));
        // The person's copy wins over the system's.
        tmp.write("user/foot.desktop", app("My Foot", ""));
        tmp.write("system/foot.desktop", app("Foot", ""));
        // A hidden entry hides the system's.
        tmp.write("user/htop.desktop", app("htop", "Hidden=true\n"));
        tmp.write("system/htop.desktop", app("Htop", ""));
        // Subfolders make the id.
        tmp.write("system/kde/konsole.desktop", app("Konsole", ""));
        // Broken files.
        tmp.write("system/binary.desktop", [0xff, 0xfe, 0x00, 0x41]);
        tmp.write("system/big.desktop", "#".repeat(70 * 1024));
        tmp.write(
            "system/bad-exec.desktop",
            app("Bad", "").replace("Exec=x", "Exec=\"x"),
        );
        tmp.write("system/.desktop", app("No id", ""));
        tmp.write("system/readme.txt", app("Not a desktop file", ""));
        tmp.write(
            "system/link.desktop",
            "[Desktop Entry]\nType=Link\nName=L\n",
        );
        // TryExec.
        tmp.write(
            "system/gone.desktop",
            app("Gone", "TryExec=not-installed\n"),
        );
        tmp.write("system/here.desktop", app("Here", "TryExec=installed\n"));
        #[cfg(unix)]
        {
            // A linked desktop file is valid and remains scannable, but a
            // linked directory must not expand the configured scan root.
            tmp.write("outside/leaked.desktop", app("Leaked", ""));
            std::os::unix::fs::symlink(tmp.0.join("outside"), tmp.0.join("system/linked")).unwrap();
        }

        let dirs = [user, system, tmp.0.join("missing")];
        let apps = scan(&dirs, |p| p == "installed");
        let ids: Vec<(&str, &str)> = apps
            .iter()
            .map(|a| (a.id.as_str(), a.name.as_str()))
            .collect();
        assert_eq!(
            ids,
            [
                ("here.desktop", "Here"),
                ("kde-konsole.desktop", "Konsole"),
                ("foot.desktop", "My Foot"),
            ]
        );
    }

    #[test]
    fn programs_on_the_path() {
        let tmp = Tmp::new("path");
        tmp.write("bin/tool", "#!/bin/sh\n");
        tmp.write("bin/data", "");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let tool = tmp.0.join("bin/tool");
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
            let path = std::env::join_paths([tmp.0.join("nothing"), tmp.0.join("bin")]).unwrap();
            assert!(on_path("tool", Some(&path)));
            assert!(on_path(tool.to_str().unwrap(), None));
            assert!(!on_path("data", Some(&path)));
            assert!(!on_path("missing", Some(&path)));
            assert!(!on_path("bin/tool", Some(&path)));
            assert!(!on_path("tool", None));
        }
    }

    #[test]
    fn a_window_finds_its_app() {
        let entry = |id: &str, class: &str| {
            let text = format!(
                "[Desktop Entry]\nType=Application\nName=A\nExec=a\nStartupWMClass={class}\n"
            );
            parse(id, &text).unwrap()
        };
        let firefox = entry("firefox.desktop", "");
        assert!(firefox.is_of("firefox") && firefox.is_of("Firefox"));
        assert!(!firefox.is_of("") && !firefox.is_of("firefox-esr"));
        let code = entry("visual-studio-code.desktop", "Code");
        assert!(code.is_of("code") && code.is_of("visual-studio-code"));
    }
}
