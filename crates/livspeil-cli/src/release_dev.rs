// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `livspeil release <command>`: the developer's side of releases (D108).
//! `bump` raises the version in the source repository, `approve` and
//! `reject` decide about a candidate. The rules are `livspeil-release`'s;
//! this reads the arguments and says what happened.

use std::path::PathBuf;
use std::process::ExitCode;

use livspeil_release::{
    AfterRejection, Checkout, Git, Manifest, Notes, Raise, Reason, ReleaseError,
    looks_like_release, shown_path, utc_now,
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

/// What `approve`'s arguments ask for: a release, if one is named, and the notes
/// its tag carries.
fn approval(args: &[String]) -> Result<(Option<&str>, Option<Notes>), String> {
    let (mut id, mut notes) = (None, None);
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--notes" if notes.is_none() => {
                let text = args.next().ok_or("--notes needs the notes, in quotes")?;
                notes = Some(text.parse().map_err(|why| format!("the notes: {why}"))?);
            }
            _ if arg.starts_with('-') => return Err(format!("unexpected {arg:?}")),
            _ if id.is_none() => id = Some(arg),
            _ => return Err("takes at most one release id".to_owned()),
        }
    }
    Ok((id, notes))
}

/// `livspeil release approve [ID] --notes NOTES`.
fn approve(args: &[String]) -> ExitCode {
    let (id, notes) = match approval(args) {
        Ok(asked) => asked,
        Err(why) => return usage(&format!("release approve: {why}")),
    };
    let (store, _) = match releases::store() {
        Ok(found) => found,
        Err(code) => return code,
    };
    let approved = store.named_or_current(id).and_then(|release| {
        let checkout = checkout(Some(&release.manifest))?;
        store.approve(release.id(), &checkout, notes.as_ref(), &utc_now())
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
            if notes.is_some() && !approval.made_tag {
                println!("It keeps the notes it was made with.");
            }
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
        // An id alone, mistyped or not, would otherwise reject the current
        // release for good, with the id as the reason.
        [id] if is_release(id) => Err(format!("say why {id} is rejected (the reason is missing)")),
        [word] if looks_like_release(word) => Err(format!(
            "{word:?} is not the id of an installed release (livspeil releases lists them), \
             and a reason is missing"
        )),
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
    let rejected = store.named_or_current(id).and_then(|release| {
        // Only to notice an approval cut short; rejecting needs no source.
        let checkouts = Checkout::holding(&Git::default(), &cwd(), &release.manifest);
        store.reject(release.id(), reason, &checkouts, &utc_now())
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
                    println!("Current: {}.", releases::called(&store, &switch.to));
                    println!("Live starts it the next time it starts.");
                    releases::warn_if_never_started(&store, &switch.to);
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
    Checkout::find(&Git::default(), &cwd(), release)
}

/// The current folder; empty if it is gone, and then only the recorded one is
/// left to look in.
fn cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_default()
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
