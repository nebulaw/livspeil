// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The vendored fonts are the upstream files, unmodified (D99): every file
//! under `assets/fonts` matches its line in `assets.lock`, every line has
//! its file, and every family carries its licence.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use sha2::{Digest, Sha256};

fn fonts_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts")
}

/// The value of `key="..."` or `key=...` in a lock line.
fn field<'a>(line: &'a str, key: &str) -> &'a str {
    let at = line
        .find(&format!(" {key}="))
        .unwrap_or_else(|| panic!("no {key} in {line}"));
    let rest = &line[at + key.len() + 2..];
    match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next().unwrap(),
        None => rest.split(' ').next().unwrap(),
    }
}

#[test]
fn every_vendored_font_file_matches_the_lock() {
    let dir = fonts_dir();
    let lock = fs::read_to_string(dir.join("assets.lock")).unwrap();
    let mut locked = BTreeSet::new();
    for line in lock.lines().map(str::trim) {
        let Some(rest) = line.strip_prefix("asset \"") else {
            continue;
        };
        let path = rest.split('"').next().unwrap();
        let data = fs::read(dir.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(field(line, "size"), data.len().to_string(), "{path}");
        let hash: String = Sha256::digest(&data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(field(line, "sha256"), hash, "{path}");
        assert_eq!(field(line, "license"), "OFL-1.1", "{path}");
        if path.ends_with("/OFL.txt") {
            // A licence is the upstream text byte for byte. `upstream-sha256`
            // is the hash measured from the download, not from this tree, so
            // regenerating the lock with an edited file still fails here.
            assert_eq!(
                field(line, "upstream-sha256"),
                field(line, "sha256"),
                "{path}: the licence differs from upstream"
            );
        }
        assert!(locked.insert(path.to_owned()), "{path} twice");
    }

    let mut present = BTreeSet::new();
    for family in fs::read_dir(&dir).unwrap().map(Result::unwrap) {
        if !family.file_type().unwrap().is_dir() {
            continue;
        }
        let name = family.file_name().into_string().unwrap();
        assert!(
            family.path().join("OFL.txt").is_file(),
            "{name}: no OFL.txt"
        );
        for file in fs::read_dir(family.path()).unwrap().map(Result::unwrap) {
            present.insert(format!(
                "{name}/{}",
                file.file_name().into_string().unwrap()
            ));
        }
    }
    assert_eq!(present, locked);
}
