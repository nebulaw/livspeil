// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The version in `Cargo.toml` and `Cargo.lock`: read it, and write another
//! in its place with every other byte kept.

use std::ops::Range;

use serde::Deserialize;
use toml::Spanned;

use crate::text::one_line;
use crate::{Product, StageName, Version};

#[derive(Deserialize)]
struct CargoToml {
    workspace: Workspace,
}

#[derive(Deserialize)]
struct Workspace {
    package: Package,
    metadata: Option<Metadata>,
}

#[derive(Deserialize)]
struct Package {
    version: Spanned<Version>,
}

#[derive(Deserialize)]
struct Metadata {
    livspeil: Option<Stage>,
}

#[derive(Deserialize)]
struct Stage {
    name: Spanned<StageName>,
}

#[derive(Deserialize)]
struct CargoLock {
    #[serde(default)]
    package: Vec<LockedPackage>,
}

#[derive(Deserialize)]
struct LockedPackage {
    version: Spanned<String>,
    source: Option<String>,
}

/// The repository a workspace's `Cargo.toml` says it is.
pub(crate) fn repository(cargo_toml: &str) -> Option<String> {
    let table: toml::Table = toml::from_str(cargo_toml).ok()?;
    let repository = table.get("workspace")?.get("package")?.get("repository")?;
    Some(repository.as_str()?.to_owned())
}

fn version_and_name(cargo_toml: &str) -> Result<(Spanned<Version>, Spanned<StageName>), String> {
    let parsed: CargoToml = toml::from_str(cargo_toml).map_err(|e| one_line(e.message()))?;
    let stage = parsed.workspace.metadata.and_then(|m| m.livspeil);
    let stage = stage.ok_or("it has no [workspace.metadata.livspeil] name")?;
    Ok((parsed.workspace.package.version, stage.name))
}

/// The name and version `Cargo.toml` gives the workspace.
pub(crate) fn product(cargo_toml: &str) -> Result<Product, String> {
    let (version, name) = version_and_name(cargo_toml)?;
    Ok(Product {
        version: version.into_inner(),
        name: name.into_inner(),
    })
}

/// `Cargo.toml` with `to` as its version and name.
pub(crate) fn with_product(cargo_toml: &str, to: &Product) -> Result<String, String> {
    let (version, name) = version_and_name(cargo_toml)?;
    let mut edits = vec![(version.span(), to.version.to_string())];
    if name.get_ref() != &to.name {
        edits.push((name.span(), to.name.to_string()));
    }
    let text = replaced(cargo_toml, edits);
    if product(&text).as_ref() == Ok(to) {
        Ok(text)
    } else {
        Err("its version could not be replaced".to_owned())
    }
}

/// `Cargo.lock` with the workspace's own packages moved from `from` to `to`.
/// They are the ones without a source: a package of the registry that
/// happens to have the same version keeps it.
pub(crate) fn with_locked_version(
    cargo_lock: &str,
    from: Version,
    to: Version,
) -> Result<String, String> {
    let parsed: CargoLock = toml::from_str(cargo_lock).map_err(|e| one_line(e.message()))?;
    let from = from.to_string();
    let edits: Vec<_> = parsed
        .package
        .into_iter()
        .filter(|package| package.source.is_none() && package.version.get_ref() == &from)
        .map(|package| (package.version.span(), to.to_string()))
        .collect();
    if edits.is_empty() {
        return Err(format!(
            "none of its packages is at {from}; build once so Cargo brings it up to date"
        ));
    }
    Ok(replaced(cargo_lock, edits))
}

/// `text` with each span, a TOML string, replaced by the string `value`. The
/// values are versions and stage names, which need no escaping.
fn replaced(text: &str, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
    let mut text = text.to_owned();
    for (span, value) in edits {
        text.replace_range(span, &format!("\"{value}\""));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARGO_TOML: &str = "\
# version = \"0.1.1\" in a comment stays
[workspace]
members = [\"crates/*\"]

[workspace.metadata.livspeil]
name = 'Eden' # the stage

[workspace.package]
edition = \"2024\"
version   =   \"0.1.1\"   # raised by the tool
repository = \"https://example.org/x\"

[workspace.dependencies]
other = { version = \"0.1.1\" }
";
    const CARGO_LOCK: &str = "\
# generated
version = 4

[[package]]
name = \"livspeil-a\"
version = \"0.1.1\"
dependencies = [
 \"strict-num\",
]

[[package]]
name = \"strict-num\"
version = \"0.1.1\"
source = \"registry+https://github.com/rust-lang/crates.io-index\"
checksum = \"00\"

[[package]]
name = \"tool\"
version = \"3.0.0\"

[[package]]
name = \"xtask\"
version = \"0.1.1\"
";

    fn eden(version: &str) -> Product {
        Product {
            name: "Eden".parse().unwrap(),
            version: version.parse().unwrap(),
        }
    }

    #[test]
    fn only_the_version_changes_in_cargo_toml() {
        assert_eq!(product(CARGO_TOML).unwrap(), eden("0.1.1"));
        let text = with_product(CARGO_TOML, &eden("0.1.2")).unwrap();
        assert_eq!(
            text,
            CARGO_TOML.replace("version   =   \"0.1.1\"", "version   =   \"0.1.2\"")
        );
        let named = Product {
            name: "Garden".parse().unwrap(),
            version: "1.0.0".parse().unwrap(),
        };
        let text = with_product(CARGO_TOML, &named).unwrap();
        assert_eq!(product(&text).unwrap(), named);
        assert!(text.contains("name = \"Garden\" # the stage"), "{text}");
    }

    #[test]
    fn a_cargo_toml_without_a_plain_version_or_a_name_is_refused() {
        for bad in [
            "",
            "not toml [",
            "[package]\nversion = \"0.1.1\"\n",
            &CARGO_TOML.replace("'Eden'", "'-m'"),
            &CARGO_TOML.replace(
                "[workspace.metadata.livspeil]",
                "[workspace.metadata.other]",
            ),
            &CARGO_TOML.replace("=   \"0.1.1\"", "= \"0.1.1-rc1\""),
        ] {
            assert!(product(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_the_workspaces_packages_change_in_cargo_lock() {
        let (from, to) = ("0.1.1".parse().unwrap(), "0.1.2".parse().unwrap());
        let text = with_locked_version(CARGO_LOCK, from, to).unwrap();
        let expected = CARGO_LOCK
            .replace(
                "name = \"livspeil-a\"\nversion = \"0.1.1\"",
                "name = \"livspeil-a\"\nversion = \"0.1.2\"",
            )
            .replace(
                "name = \"xtask\"\nversion = \"0.1.1\"",
                "name = \"xtask\"\nversion = \"0.1.2\"",
            );
        assert_eq!(text, expected);
        assert!(
            with_locked_version(CARGO_LOCK, to, from).is_err(),
            "out of step"
        );
        assert!(with_locked_version("version = 4\n", from, to).is_err());
    }

    /// This workspace's own files can be raised, every crate with them.
    #[test]
    fn livspeils_own_files_can_be_raised() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");
        let read = |name| std::fs::read_to_string(format!("{root}{name}")).unwrap();
        let (cargo_toml, cargo_lock) = (read("Cargo.toml"), read("Cargo.lock"));
        assert_eq!(
            repository(&cargo_toml).as_deref(),
            Some(env!("CARGO_PKG_REPOSITORY"))
        );
        let now = product(&cargo_toml).unwrap();
        assert_eq!(now.version.to_string(), env!("CARGO_PKG_VERSION"));
        let next = now.raised(&crate::Raise::Minor).unwrap();
        assert_eq!(
            product(&with_product(&cargo_toml, &next).unwrap()),
            Ok(next.clone())
        );

        let raised = with_locked_version(&cargo_lock, now.version, next.version).unwrap();
        let changed = cargo_lock
            .lines()
            .zip(raised.lines())
            .filter(|(before, after)| before != after)
            .count();
        let crates = std::fs::read_dir(format!("{root}crates"))
            .unwrap()
            .filter(|entry| entry.as_ref().unwrap().path().join("Cargo.toml").exists())
            .count();
        assert_eq!(changed, crates + 1, "every crate and xtask");
    }
}
