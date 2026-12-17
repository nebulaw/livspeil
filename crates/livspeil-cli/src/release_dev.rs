// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `livspeil release <command>`: the developer's side of releases (D108).
//! `bump` raises the version in the source repository. The rules are
//! `livspeil-release`'s; this reads the arguments and says what happened.

use std::process::ExitCode;

use livspeil_release::{Checkout, Git, Manifest, Raise, ReleaseError, shown_path};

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
                &bump.commit[..bump.commit.len().min(10)],
                shown_path(checkout.root())
            );
            println!("`make release` builds its first candidate.");
            ExitCode::SUCCESS
        }
        Err(error) => failed("bump", &error),
    }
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
}
