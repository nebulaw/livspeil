// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `livspeil releases | update | rollback | release [ID]`: the local
//! releases of D93 (`livspeil-release`). `cargo xtask release` (`make
//! release`) installs them.
//!
//! The store is the one this program is part of when it runs from a
//! release, else `$XDG_DATA_HOME/livspeil` (default
//! `~/.local/share/livspeil`).

use std::process::ExitCode;

use livspeil_release::{Release, Standing, Store, short_date};

use crate::usage;

/// The release this program is part of, with its store; none for a cargo
/// build.
fn own_release() -> Option<(Store, Release)> {
    let exe = std::env::current_exe().ok()?;
    Store::of_executable(&exe)
}

/// What there is to say about a release besides its name: whether it is
/// current or running, and what the owner decided.
fn notes(store: &Store, release: &Release) -> Vec<String> {
    let mut notes = Vec::new();
    if store.current().as_deref() == Some(release.id()) {
        notes.push("current".to_owned());
    }
    if store.running_live().iter().any(|id| id == release.id()) {
        notes.push("running".to_owned());
    }
    match store.standing(release) {
        Standing::Candidate => {}
        Standing::Approved => notes.push("approved".to_owned()),
        Standing::Rejected(reason) => notes.push(format!("rejected: {reason}")),
        Standing::Unreadable(why) => notes.push(format!("its verdict does not read: {why}")),
    }
    notes
}

/// A release on one line: "Eden 0.1.2, candidate 1 (current, approved)".
fn headline(store: &Store, release: &Release) -> String {
    let (title, notes) = (release.manifest.title(), notes(store, release));
    if notes.is_empty() {
        title
    } else {
        format!("{title} ({})", notes.join(", "))
    }
}

/// Release `id` by name and id, for saying what changed.
pub fn called(store: &Store, id: &str) -> String {
    match store.release(id) {
        Some(release) => format!("{} ({id})", release.manifest.title()),
        None => id.to_owned(),
    }
}

/// After going back to release `id`, say so if nobody knows that it works.
pub fn warn_if_never_started(store: &Store, id: &str) {
    if store.release(id).is_some_and(|r| !store.was_used(&r)) {
        println!("No session has started from it yet, so it is untried.");
    }
}

/// What a cargo build says it is.
fn print_development_build() {
    println!(
        "Livspeil {} (development tree; no installed release changes)",
        crate::VERSION
    );
}

/// The short output of invoking `livspeil` without a subcommand.
pub fn status() -> ExitCode {
    match own_release() {
        Some((store, release)) => println!("{}", headline(&store, &release)),
        None => print_development_build(),
    }
    println!("Commands: wake, try, logs, doctor, version, releases, update, rollback");
    println!("Room tools: validate, fmt, cook, diff, assets, run");
    println!("Developer: release bump, release approve, release reject");
    ExitCode::SUCCESS
}

/// `livspeil version`: identify the running release and its changes.
pub fn version(args: impl Iterator<Item = String>) -> ExitCode {
    if let Err(code) = no_args("version", args) {
        return code;
    }
    let Some((store, release)) = own_release() else {
        print_development_build();
        return ExitCode::SUCCESS;
    };
    let manifest = &release.manifest;
    println!("{}", headline(&store, &release));
    println!("Release {}", manifest.id);
    println!("Commit {}", manifest.commit);
    println!("Built {}", short_date(&manifest.date));
    if manifest.changes.is_empty() {
        println!("Changes: none recorded");
    } else {
        println!("Changes:");
        for change in &manifest.changes {
            println!("  {change}");
        }
    }
    ExitCode::SUCCESS
}

/// The store, and the release this program is part of (if any).
pub fn store() -> Result<(Store, Option<Release>), ExitCode> {
    if let Some((store, release)) = own_release() {
        return Ok((store, Some(release)));
    }
    match Store::from_env(|k| std::env::var(k).ok()) {
        Some(store) => Ok((store, None)),
        None => {
            eprintln!("livspeil: no release store: HOME (or XDG_DATA_HOME) is not set");
            Err(ExitCode::FAILURE)
        }
    }
}

fn no_args(command: &str, args: impl Iterator<Item = String>) -> Result<(), ExitCode> {
    match args.collect::<Vec<_>>().as_slice() {
        [] => Ok(()),
        [flag] if flag == "-h" || flag == "--help" => {
            print!("{}", crate::HELP);
            Err(ExitCode::SUCCESS)
        }
        [other, ..] => Err(usage(&format!("{command}: unexpected '{other}'"))),
    }
}

fn changes(n: usize) -> String {
    if n == 1 {
        "1 change".to_owned()
    } else {
        format!("{n} changes")
    }
}

/// `livspeil releases`: every release, oldest first, with which is
/// current, which a running Live is from and what the owner decided.
pub fn list(args: impl Iterator<Item = String>) -> ExitCode {
    if let Err(code) = no_args("releases", args) {
        return code;
    }
    let (store, _) = match store() {
        Ok(s) => s,
        Err(code) => return code,
    };
    let releases = store.releases();
    if releases.is_empty() {
        println!(
            "No releases in {}. `make release` installs one.",
            store.root().display()
        );
        return ExitCode::SUCCESS;
    }
    let titles: Vec<String> = releases.iter().map(|r| r.manifest.title()).collect();
    let title_width = titles.iter().map(|t| t.chars().count()).max().unwrap_or(0);
    let id_width = releases.iter().map(|r| r.id().len()).max().unwrap_or(0);
    for (r, title) in releases.iter().zip(&titles) {
        let line = format!(
            "{title:<title_width$}  {:<id_width$}  {}  {:>12}  {}",
            r.id(),
            short_date(&r.manifest.date),
            changes(r.manifest.changes.len()),
            notes(&store, r).join(", ")
        );
        println!("{}", line.trim_end());
    }
    if let Some(next) = store.newest_offered()
        && store.current().as_deref() != Some(next.id())
    {
        println!("`livspeil update` makes {} current.", next.manifest.title());
    }
    ExitCode::SUCCESS
}

/// `livspeil update`: the newest release becomes current.
pub fn update(args: impl Iterator<Item = String>) -> ExitCode {
    if let Err(code) = no_args("update", args) {
        return code;
    }
    let (store, _) = match store() {
        Ok(s) => s,
        Err(code) => return code,
    };
    match store.update() {
        Ok(s) if !s.changed() => {
            println!(
                "{} is current already (the newest not rejected).",
                called(&store, &s.to)
            );
            ExitCode::SUCCESS
        }
        Ok(s) => {
            println!("Current: {}.", called(&store, &s.to));
            if let Some(from) = s.from {
                println!("Before: {}.", called(&store, &from));
            }
            println!("Live starts it the next time it starts (livspeil wake).");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("livspeil: update: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `livspeil rollback`: the release before the current one becomes
/// current, and the one left is not offered again.
pub fn rollback(args: impl Iterator<Item = String>) -> ExitCode {
    if let Err(code) = no_args("rollback", args) {
        return code;
    }
    let (store, _) = match store() {
        Ok(s) => s,
        Err(code) => return code,
    };
    match store.rollback() {
        Ok(s) => {
            let from = s.from.unwrap_or_default();
            println!("Current: {}.", called(&store, &s.to));
            println!(
                "Live starts it the next time it starts; {} is not offered again. \
                 `livspeil update` goes back to the newest.",
                called(&store, &from)
            );
            warn_if_never_started(&store, &s.to);
            if store
                .release(&s.to)
                .is_some_and(|release| !release.has_fonts())
            {
                println!(
                    "{} was made before the fonts were shipped: if a font link exists, it \
                     points at nothing until a newer release is current, and text falls \
                     back to system fonts.",
                    s.to
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("livspeil: rollback: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `livspeil release [ID]`: the release this program is from (or
/// release `ID`), with its changes, and the one a running Live is from.
pub fn show(args: &[String]) -> ExitCode {
    let (store, own) = match store() {
        Ok(s) => s,
        Err(code) => return code,
    };
    let release = match args {
        [] => match own {
            Some(r) => r,
            None => {
                let exe = std::env::current_exe()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                println!("Not a release: this livspeil runs from {exe} (a build of the tree).");
                if let Some(current) = store.current() {
                    println!("Current release: {}.", called(&store, &current));
                }
                print_running(&store);
                return ExitCode::SUCCESS;
            }
        },
        [flag] if flag == "-h" || flag == "--help" => {
            print!("{}", crate::HELP);
            return ExitCode::SUCCESS;
        }
        [id] if !id.starts_with('-') => match store.release(id) {
            Some(r) => r,
            None => {
                eprintln!(
                    "livspeil: release: no release {id} in {}",
                    store.root().display()
                );
                return ExitCode::FAILURE;
            }
        },
        _ => return usage("release takes at most one release id"),
    };
    let m = &release.manifest;
    println!("{}", headline(&store, &release));
    println!("Release {}", m.id);
    if let Some(tag) = &m.tag {
        println!("Tag     {tag}");
    }
    println!("Built   {}", short_date(&m.date));
    println!(
        "Commit  {}{}",
        m.commit,
        if m.dirty {
            " with changes not committed"
        } else {
            ""
        }
    );
    match &m.previous {
        Some(p) => println!("Since   {p}: {}", changes(m.changes.len())),
        None => println!("The first release"),
    }
    for c in &m.changes {
        println!("  {c}");
    }
    print_running(&store);
    ExitCode::SUCCESS
}

fn print_running(store: &Store) {
    let running = store.running_live();
    if !running.is_empty() {
        let details = running
            .iter()
            .map(|id| running_detail(id, store.release(id).as_ref()))
            .collect::<Vec<_>>();
        println!("Live runs {}.", details.join(", "));
    }
}

fn running_detail(id: &str, release: Option<&Release>) -> String {
    match release {
        Some(release) => format!("{id} (commit {})", release.manifest.commit),
        None => format!("{id} (manifest unavailable)"),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use livspeil_release::Manifest;

    use super::*;

    #[test]
    fn running_diagnostics_include_exact_commit_or_explain_missing_manifest() {
        let release = Release {
            manifest: Manifest {
                id: "20261207-0700-abcdef0".into(),
                commit: "abcdef0123456789abcdef0123456789abcdef01".into(),
                version: None,
                name: None,
                candidate: None,
                source: None,
                tag: Some("v0.1.0".into()),
                date: "2026-12-07T07:00:00+04:00".into(),
                previous: None,
                dirty: false,
                changes: Vec::new(),
            },
            dir: PathBuf::new(),
        };
        assert_eq!(
            running_detail(release.id(), Some(&release)),
            "20261207-0700-abcdef0 (commit abcdef0123456789abcdef0123456789abcdef01)"
        );
        assert_eq!(
            running_detail("unknown", None),
            "unknown (manifest unavailable)"
        );
    }
}
