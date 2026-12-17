// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `manifest.toml`: what a release is.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::date::{date_seconds, stamp};
use crate::files::read_limited;
use crate::text::one_line;
use crate::{Product, ReleaseError, StageName, Version};

/// The largest manifest read; a bigger file is not a manifest.
pub const MAX_MANIFEST: u64 = 1024 * 1024;

/// The most change lines a manifest keeps (the newest first, as `git log`
/// gives them).
pub const MAX_CHANGES: usize = 1000;

/// What a release is, as `manifest.toml` in its folder says. It is written
/// once, when the release is built; what the owner decides about it later is
/// its [`Standing`](crate::Standing).
///
/// ```toml
/// id = "20261205-2140-6472ce2"
/// version = "0.1.2"
/// name = "Eden"
/// candidate = 1
/// commit = "6472ce2..."
/// source = "/home/owner/livspeil"
/// date = "2026-12-05T21:40:12+04:00"
/// previous = "20261204-1810-f1965f6"
/// dirty = false
/// changes = ["session: Live renders into the screen's buffers", "..."]
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// The release's id, also its folder's name ([`release_id`]).
    pub id: String,
    /// The full git commit it was built from.
    pub commit: String,
    /// Its version. Releases made before D108 have none, only a tag
    /// ([`Manifest::product`] reads both).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<Version>,
    /// The name of its stage, "Eden".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<StageName>,
    /// Which build of its version it is, from 1. [`crate::Store::install`]
    /// gives the number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<u32>,
    /// The checkout it was built from, for the commands that need the
    /// source; nothing trusts it to still be there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<PathBuf>,
    /// The Git tag a release made before D108 was built from. Later ones
    /// are tagged when they are approved, after they are built.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// When it was built: local time with its offset
    /// (`2026-12-05T21:40:12+04:00`).
    pub date: String,
    /// The release that was newest when this one was made, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
    /// Built from a tree with changes not committed.
    #[serde(default)]
    pub dirty: bool,
    /// The subjects of the commits since `previous`, newest first.
    #[serde(default)]
    pub changes: Vec<String>,
}

impl Manifest {
    /// Read a manifest from its text, checking that its id, commit, tag and
    /// date are well formed.
    ///
    /// # Errors
    ///
    /// A message for text that is not TOML, misses a field or has one
    /// that is not well formed.
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let mut m: Manifest = toml::from_str(text).map_err(|e| one_line(e.message()))?;
        if !is_valid_id(&m.id) {
            return Err(format!("id {:?} is not a release id", m.id));
        }
        if !is_commit(&m.commit) {
            return Err(format!("commit {:?} is not a git commit", m.commit));
        }
        if m.tag.as_deref().is_some_and(|tag| !is_valid_tag(tag)) {
            return Err("tag is not a valid Git tag name".to_owned());
        }
        if date_seconds(&m.date).is_none() {
            return Err(format!("date {:?} is not a date", m.date));
        }
        if m.previous.as_deref().is_some_and(|p| !is_valid_id(p)) {
            return Err("previous is not a release id".to_owned());
        }
        if m.candidate == Some(0) {
            return Err("candidates are numbered from 1".to_owned());
        }
        // Only a hint, so a bad one is dropped rather than losing the release.
        m.source = m.source.filter(|path| path.is_absolute());
        m.changes.truncate(MAX_CHANGES);
        for c in &mut m.changes {
            *c = one_line(c);
        }
        Ok(m)
    }

    /// Read `path` (at most [`MAX_MANIFEST`] bytes).
    ///
    /// # Errors
    ///
    /// The file cannot be read, or is not a manifest.
    pub fn read(path: &Path) -> Result<Manifest, ReleaseError> {
        let text = read_limited(path, MAX_MANIFEST)?;
        Manifest::parse(&text).map_err(|message| ReleaseError::Manifest {
            path: path.to_owned(),
            message,
        })
    }

    /// The manifest as TOML.
    #[must_use]
    pub fn to_toml(&self) -> String {
        // Strings and a list of strings always serialize.
        toml::to_string(self).unwrap_or_default()
    }

    /// Its version and name, if it has a version: its own, or for a release
    /// made before D108 the one its tag says.
    #[must_use]
    pub fn product(&self) -> Option<Product> {
        let tagged = || Version::from_tag(self.tag.as_deref()?);
        Some(Product {
            version: self.version.or_else(tagged)?,
            name: self.name.clone().unwrap_or_default(),
        })
    }

    /// What people call it: "Eden 0.1.2, candidate 1". Every place that
    /// shows a release uses this.
    #[must_use]
    pub fn title(&self) -> String {
        match (self.product(), self.candidate) {
            (Some(product), Some(n)) => format!("{product}, candidate {n}"),
            (Some(product), None) => product.to_string(),
            (None, _) => format!("{} {}", StageName::default(), self.id),
        }
    }

    /// When it was built, in seconds since the Unix epoch (0 if the date
    /// does not read, which [`Manifest::parse`] does not let through).
    #[must_use]
    pub fn seconds(&self) -> i64 {
        date_seconds(&self.date).unwrap_or(0)
    }
}

pub(crate) fn is_commit(s: &str) -> bool {
    (4..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_valid_tag(s: &str) -> bool {
    (1..=256).contains(&s.len()) && s.chars().all(|c| !c.is_control() && !c.is_whitespace())
}

/// Whether `id` can name a release: 1 to 80 of `A-Z a-z 0-9 . _ -`, not
/// starting with a dot or a dash (so it is never a hidden file, a path or
/// an option).
#[must_use]
pub fn is_valid_id(id: &str) -> bool {
    (1..=80).contains(&id.len())
        && !id.starts_with(['.', '-'])
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Whether `word` looks like someone naming a release, installed or not: an
/// id, also cut short or mistyped, a commit or a version. Nobody means such a
/// word as a sentence.
#[must_use]
pub fn looks_like_release(word: &str) -> bool {
    let word = word.trim();
    let digits = word.bytes().filter(u8::is_ascii_digit).count();
    let commit = word.len() >= 7 && digits > 0 && is_commit(word);
    let version = word.strip_prefix('v').unwrap_or(word);
    (is_valid_id(word) && digits >= 8) || commit || version.parse::<Version>().is_ok()
}

/// The id of a release built at `date` (local time, as manifests keep it)
/// from `commit` (its short form is taken, 7 characters):
/// `20261205-2140-6472ce2`, with `-dirty` after it for a tree with
/// changes not committed. `None` if `date` is not a date or `commit` not
/// a commit.
#[must_use]
pub fn release_id(date: &str, commit: &str, dirty: bool) -> Option<String> {
    if !is_commit(commit) {
        return None;
    }
    let short = &commit[..commit.len().min(7)];
    let mut id = format!("{}-{}", stamp(date)?, short.to_ascii_lowercase());
    if dirty {
        id.push_str("-dirty");
    }
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Manifest {
        Manifest {
            id: "20261205-2140-6472ce2".into(),
            version: Some("0.1.2".parse().unwrap()),
            name: Some("Eden".parse().unwrap()),
            candidate: Some(1),
            commit: "6472ce2a2b3c4d5e6f708192a3b4c5d6e7f80912".into(),
            source: Some("/home/owner/livspeil".into()),
            tag: None,
            date: "2026-12-05T21:40:12+04:00".into(),
            previous: Some("20261204-1810-f1965f6".into()),
            dirty: false,
            changes: vec![
                "session: Live renders into the screen's buffers; the Floor flips them (T1)".into(),
                "a \"quoted\" subject with a \\ and ünïcode".into(),
            ],
        }
    }

    #[test]
    fn r01_ids() {
        let commit = "6472ce2a2b3c4d5e6f708192a3b4c5d6e7f80912";
        assert_eq!(
            release_id("2026-12-05T21:40:12+04:00", commit, false).as_deref(),
            Some("20261205-2140-6472ce2")
        );
        assert_eq!(
            release_id("2026-12-05T21:40:12+04:00", commit, true).as_deref(),
            Some("20261205-2140-6472ce2-dirty")
        );
        assert_eq!(release_id("today", commit, false), None);
        assert_eq!(release_id("2026-12-05T21:40:12Z", "not hex", false), None);
        for good in ["20261205-2140-6472ce2", "a", "x.y_z-2"] {
            assert!(is_valid_id(good), "{good}");
        }
        let long = "a".repeat(81);
        for bad in ["", ".hidden", "-x", "a/b", "..", "a b", "ä", long.as_str()] {
            assert!(!is_valid_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn r02_manifest_round_trip() {
        let m = sample();
        let text = m.to_toml();
        assert_eq!(Manifest::parse(&text).unwrap(), m);
        let first = Manifest {
            previous: None,
            changes: Vec::new(),
            dirty: true,
            ..sample()
        };
        let text = first.to_toml();
        assert!(!text.contains("previous"), "{text}");
        assert_eq!(Manifest::parse(&text).unwrap(), first);
        // Fields a later version adds are no reason to refuse it.
        let later = format!("{}\nsigned_by = \"someone\"\n", sample().to_toml());
        assert_eq!(Manifest::parse(&later).unwrap(), sample());
    }

    #[test]
    fn r03_bad_manifests() {
        let good = sample().to_toml();
        for (bad, why) in [
            ("not toml at all [", "TOML"),
            ("id = \"x\"", "missing"),
            (&good.replace("20261205-2140-6472ce2", "../escape"), "id"),
            (&good.replace("6472ce2a2b", "zz72ce2a2b"), "commit"),
            (
                &good.replace("2026-12-05T21:40:12+04:00", "yesterday"),
                "date",
            ),
            (&good.replace("20261204-1810-f1965f6", "a/b"), "previous"),
            (&format!("{good}tag = \"bad tag\"\n"), "tag"),
            (&good.replace("0.1.2", "0.1.2\\u001b[31m"), "version"),
            (&good.replace("0.1.2", "../0.1.2"), "version"),
            (&good.replace("Eden", "--amend"), "name"),
            (&good.replace("Eden", "E\\u001b]0;x\\u0007"), "name"),
            (&good.replace("candidate = 1", "candidate = 0"), "candidate"),
            (
                &good.replace("candidate = 1", "candidate = -1"),
                "candidate",
            ),
        ] {
            let error = Manifest::parse(bad).expect_err(why);
            assert!(!error.chars().any(char::is_control), "{why}: {error:?}");
        }
        // Control characters in a subject become spaces.
        let odd = "id = \"a\"\ncommit = \"abcd\"\ndate = \"2026-12-05T21:40:12Z\"\n\
                   changes = [\"line\\nbreak\\u0007\"]\n";
        let m = Manifest::parse(odd).unwrap();
        assert_eq!(m.changes, ["line break"]);
    }
    #[test]
    fn a_source_that_is_not_absolute_is_no_source() {
        let good = sample().to_toml();
        for bad in ["../livspeil", "-C", "", "--upload-pack=id"] {
            let m = Manifest::parse(&good.replace("/home/owner/livspeil", bad)).unwrap();
            assert_eq!(m.source, None, "{bad:?}");
        }
    }

    #[test]
    fn a_release_is_called_by_its_version_and_candidate() {
        assert_eq!(sample().title(), "Eden 0.1.2, candidate 1");
        // Made before D108: a tag, no version.
        let before = Manifest {
            version: None,
            name: None,
            candidate: None,
            source: None,
            tag: Some("v0.1.1".into()),
            ..sample()
        };
        assert_eq!(before.title(), "Livspeil 0.1.1");
        let odd_tag = Manifest {
            tag: Some("6-dec-morning".into()),
            ..before
        };
        assert_eq!(odd_tag.product(), None);
        assert_eq!(odd_tag.title(), "Livspeil 20261205-2140-6472ce2");
    }
}
