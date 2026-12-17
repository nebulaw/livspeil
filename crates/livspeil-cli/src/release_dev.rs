// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `livspeil release <command>`: the developer's side of releases (D108).
//! `bump` raises the version in the source repository, `approve` and
//! `reject` decide about a candidate. The rules are `livspeil-release`'s;
//! this reads the arguments and says what happened.

use std::process::ExitCode;

use livspeil_release::{
    AfterRejection, Checkout, Git, Manifest, Raise, Reason, Release, ReleaseError, Store,
    shown_path, utc_now,
};

use crate::{releases, usage};

/// `livspeil release [ID]` and its subcommands.
pub fn release(args: impl Iterator<Item = String>) -> ExitCode {
    let args: Vec<String> = args.collect();
    let Some((command, rest)) = args.split_first() else {
        return releases::show(&args);
    };
    if rest.iter().any(|arg| arg == "-h" || arg == "--help") {
        print!("{}", crate::HELP);
        return ExitCode::SUCCESS;
    }
    match command.as_str() {
        "bump" => bump(rest),
        "approve" => approve(rest),
        "reject" => reject(rest),
        _ => releases::show(&args),
    }
}

/// What `bump`'s arguments ask for.
fn raise(args: &[String]) -> Result<Raise, String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["patch"] => Ok(Raise::Patch),
        ["minor"] => Ok(Raise::Minor),
        ["major", "--name", name] | ["--name", name, "major"] => name.parse().map(Raise::Major),
        ["major"] => Err("a major version needs a name of its own (--name NAME)".to_owned()),
        ["patch" | "minor", "--name", ..] => Err("only a major version gets a new name".to_owned()),
        _ => Err("which level? patch, minor, or major --name NAME".to_owned()),
    }
}

/// `livspeil release bump LEVEL`.
fn bump(args: &[String]) -> ExitCode {
    let raise = match raise(args) {
        Ok(raise) => raise,
        Err(why) => return usage(&format!("release bump: {why}")),
    };
    // The release this command is part of, else the one in use, knows where
    // it was built.
    let (store, own) = match releases::store() {
        Ok(found) => found,
        Err(code) => return code,
    };
    let release = own.or_else(|| store.release(&store.current()?));
    let bumped = checkout(release.as_ref().map(|release| &release.manifest))
        .and_then(|checkout| Ok((checkout.bump(&raise)?, checkout)));
    match bumped {
        Ok((bump, checkout)) => {
            println!("{} is now {}.", bump.from, bump.to);
            println!(
                "Committed as {} in {}.",
                short(&bump.commit),
                shown_path(checkout.root())
            );
            println!("`make release` builds its first candidate.");
            ExitCode::SUCCESS
        }
        Err(error) => failed("bump", &error),
    }
}

/// The release `id`, else the current one.
fn release_or_current(store: &Store, id: Option<&str>) -> Result<Release, ReleaseError> {
    let id = match id {
        Some(id) => id.to_owned(),
        None => store.current().ok_or(ReleaseError::NoCurrent)?,
    };
    store.release(&id).ok_or(ReleaseError::Unknown(id))
}

/// `livspeil release approve [ID]`.
fn approve(args: &[String]) -> ExitCode {
    let id = match args {
        [] => None,
        [id] if !id.starts_with('-') => Some(id.as_str()),
        _ => return usage("release approve takes at most one release id"),
    };
    let (store, _) = match releases::store() {
        Ok(found) => found,
        Err(code) => return code,
    };
    let approved = release_or_current(&store, id).and_then(|release| {
        let checkout = checkout(Some(&release.manifest))?;
        store.approve(release.id(), &checkout, &utc_now())
    });
    match approved {
        Ok(approval) => {
            let already = if approval.recorded { "" } else { " already" };
            println!(
                "{} is approved{already}.",
                approval.release.manifest.title()
            );
            let tag = approval.product.version.tag();
            println!(
                "The tag {tag} {} on {}.",
                if approval.made_tag { "is now" } else { "was" },
                short(&approval.release.manifest.commit)
            );
            println!("Nothing was pushed (git push origin {tag}).");
            ExitCode::SUCCESS
        }
        Err(error) => failed("approve", &error),
    }
}

/// What `reject`'s arguments ask for: a release, if one is named, and why.
/// `is_release` says whether a word is the id of an installed release.
fn rejection(
    args: &[String],
    is_release: impl Fn(&str) -> bool,
) -> Result<(Option<&str>, Reason), String> {
    if let Some(option) = args.iter().find(|arg| arg.starts_with('-')) {
        return Err(format!("unexpected {option:?}"));
    }
    match args {
        // An id alone would otherwise reject the current release, with the
        // id as the reason.
        [id] if is_release(id) => Err(format!("say why {id} is rejected")),
        [reason] => Ok((None, reason.parse()?)),
        [id, reason] if is_release(id) => Ok((Some(id), reason.parse()?)),
        [id, _] => Err(format!(
            "{id:?} is not an installed release (a reason of several words needs quotes)"
        )),
        [] => Err("say why, in quotes".to_owned()),
        _ => Err("a reason of several words needs quotes".to_owned()),
    }
}

/// `livspeil release reject [ID] "reason"`.
fn reject(args: &[String]) -> ExitCode {
    let (store, _) = match releases::store() {
        Ok(found) => found,
        Err(code) => return code,
    };
    let (id, reason) = match rejection(args, |id| store.release(id).is_some()) {
        Ok(asked) => asked,
        Err(why) => return usage(&format!("release reject: {why}")),
    };
    let rejected = release_or_current(&store, id).and_then(|release| {
        // Only to notice an approval cut short; rejecting needs no source.
        let checkout = checkout(Some(&release.manifest)).ok();
        store.reject(release.id(), reason, checkout.as_ref(), &utc_now())
    });
    match rejected {
        Ok(rejection) => {
            let already = if rejection.recorded { "" } else { " already" };
            println!(
                "{} is rejected{already}: {}",
                rejection.release.manifest.title(),
                rejection.reason
            );
            match rejection.after {
                AfterRejection::Unchanged => {}
                AfterRejection::WentBack(switch) => {
                    let title = store.release(&switch.to).map(|r| r.manifest.title());
                    println!(
                        "Current: {} ({}). Live starts it the next time it starts.",
                        title.unwrap_or_default(),
                        switch.to
                    );
                }
                AfterRejection::NothingBefore => println!(
                    "It stays current: there is no release before it to go back to. \
                     `make release` builds the next one."
                ),
            }
            ExitCode::SUCCESS
        }
        Err(error) => failed("reject", &error),
    }
}

/// The start of a commit's id, as people use it.
fn short(commit: &str) -> &str {
    commit.get(..10).unwrap_or(commit)
}

/// The source repository to work on: the one this is run in, else the one
/// `release` was built from.
fn checkout(release: Option<&Manifest>) -> Result<Checkout, ReleaseError> {
    // Without a current folder only the recorded one is left to look in.
    let cwd = std::env::current_dir().unwrap_or_default();
    Checkout::find(&Git::default(), &cwd, release)
}

fn failed(command: &str, error: &ReleaseError) -> ExitCode {
    eprintln!("livspeil: release {command}: {error}");
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Result<Raise, String> {
        raise(&args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn a_level_is_chosen_and_only_a_major_one_is_named() {
        assert_eq!(read(&["patch"]), Ok(Raise::Patch));
        assert_eq!(read(&["minor"]), Ok(Raise::Minor));
        let garden = Raise::Major("Garden".parse().unwrap());
        assert_eq!(read(&["major", "--name", "Garden"]), Ok(garden.clone()));
        assert_eq!(read(&["--name", "Garden", "major"]), Ok(garden));
        for bad in [
            &[][..],
            &["major"],
            &["major", "--name"],
            &["major", "--name", "-m"],
            &["major", "--name", "a\u{1b}[31m"],
            &["patch", "--name", "Garden"],
            &["patch", "minor"],
            &["0.2.0"],
            &["--amend"],
        ] {
            let error = read(bad).unwrap_err();
            assert!(!error.chars().any(char::is_control), "{error:?}");
        }
    }

    #[test]
    fn a_rejection_has_a_reason_and_an_id_is_never_taken_for_one() {
        let installed = |id: &str| id == "20261217-0900-6472ce2";
        let read = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
            rejection(&args, installed)
                .map(|(id, reason)| (id.map(str::to_owned), reason.to_string()))
        };
        let id = "20261217-0900-6472ce2";
        assert_eq!(read(&["feh flickers"]), Ok((None, "feh flickers".into())));
        assert_eq!(read(&[id, "feh"]), Ok((Some(id.into()), "feh".into())));
        for bad in [
            &[][..],
            &[""],
            &[id],
            &[id, " "],
            &["feh", "flickers"],
            &[id, "feh", "flickers"],
            &["--force"],
            &["../x", "feh"],
            &["\u{1b}[31m", "feh"],
        ] {
            let error = read(bad).unwrap_err();
            assert!(!error.chars().any(char::is_control), "{error:?}");
        }
    }
}
