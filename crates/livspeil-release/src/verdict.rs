// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the owner decided about a release (D108). The manifest says how a
//! release was built and never changes; the decision is a [`Verdict`] in a
//! file of its own beside it. One file holds it, so a release is never
//! approved and rejected at once, and it is replaced whole, so a crash
//! leaves the old one or the new one.

use std::fmt;
use std::io::ErrorKind;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::date::date_seconds;
use crate::files::{read_limited, write_atomic};
use crate::text::one_line;
use crate::{Release, ReleaseError, Store};

/// A release's verdict, in its folder.
pub const VERDICT_FILE: &str = "verdict.toml";

/// The file saying a session has started from a release, in its folder:
/// when the first one did.
pub const STARTED_FILE: &str = "started";

/// The largest verdict read.
const MAX_VERDICT: u64 = 16 * 1024;

/// The longest reason kept, in characters.
pub const MAX_REASON: usize = 500;

/// Why a release was rejected: one line, not empty, at most [`MAX_REASON`]
/// characters, with nothing a terminal acts on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Reason(String);

impl FromStr for Reason {
    type Err = String;

    fn from_str(s: &str) -> Result<Reason, String> {
        let text = one_line(s);
        if text.is_empty() {
            return Err("a reason is needed".to_owned());
        }
        if text.chars().count() > MAX_REASON {
            return Err(format!(
                "the reason is longer than {MAX_REASON} characters; put the rest on the board"
            ));
        }
        Ok(Reason(text))
    }
}

impl TryFrom<String> for Reason {
    type Error = String;

    fn try_from(s: String) -> Result<Reason, String> {
        s.parse()
    }
}

impl From<Reason> for String {
    fn from(reason: Reason) -> String {
        reason.0
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A decision, as [`VERDICT_FILE`] keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "lowercase")]
pub(crate) enum Verdict {
    Approved { date: String },
    Rejected { date: String, reason: Reason },
}

impl Verdict {
    fn parse(text: &str) -> Result<Verdict, String> {
        let verdict: Verdict = toml::from_str(text).map_err(|e| one_line(e.message()))?;
        let (Verdict::Approved { date } | Verdict::Rejected { date, .. }) = &verdict;
        if date_seconds(date).is_none() {
            return Err("its date is not a date".to_owned());
        }
        Ok(verdict)
    }
}

/// Where a release stands.
///
/// ```text
/// Candidate --approve--> Approved   (final)
///     \-----reject-----> Rejected   (final)
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    /// Built and not decided.
    Candidate,
    /// The owner approved it; its version is tagged. Also a release made
    /// before D108 from a Git tag.
    Approved,
    /// The owner rejected it: it is never offered again.
    Rejected(Reason),
    /// There is a verdict and it does not read, so nobody knows which: the
    /// release is neither offered nor decided until the file is put right.
    Unreadable(String),
}

impl Standing {
    /// Whether an update may lead to the release.
    #[must_use]
    pub fn may_be_offered(&self) -> bool {
        matches!(self, Standing::Candidate | Standing::Approved)
    }

    /// Whether a rollback may lead to it. Rolling back is the way out of a
    /// release that does not work, so only a known rejection closes it.
    #[must_use]
    pub fn may_be_returned_to(&self) -> bool {
        !matches!(self, Standing::Rejected(_))
    }
}

impl Store {
    /// Where `release` stands.
    #[must_use]
    pub fn standing(&self, release: &Release) -> Standing {
        let text = match read_limited(&release.dir.join(VERDICT_FILE), MAX_VERDICT) {
            Ok(text) => text,
            Err(ReleaseError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => {
                return if release.manifest.tag.is_some() {
                    Standing::Approved
                } else {
                    Standing::Candidate
                };
            }
            Err(error) => return Standing::Unreadable(error.to_string()),
        };
        match Verdict::parse(&text) {
            Ok(Verdict::Approved { .. }) => Standing::Approved,
            Ok(Verdict::Rejected { reason, .. }) => Standing::Rejected(reason),
            Err(why) => Standing::Unreadable(why),
        }
    }

    /// Record a decision. The caller holds the store's lock and has checked
    /// that the release is a candidate.
    pub(crate) fn decide(&self, release: &Release, verdict: &Verdict) -> Result<(), ReleaseError> {
        // A table of strings always serializes.
        let text = toml::to_string(verdict).unwrap_or_default();
        write_atomic(&release.dir.join(VERDICT_FILE), &text)
    }

    /// Whether a session has started from `release` ([`Store::record_start`]).
    #[must_use]
    pub fn has_started(&self, release: &Release) -> bool {
        read_limited(&release.dir.join(STARTED_FILE), MAX_VERDICT)
            .is_ok_and(|date| date_seconds(date.trim()).is_some())
    }

    /// Whether `release` is known to have worked: it is approved, or a
    /// session started from it.
    #[must_use]
    pub fn was_used(&self, release: &Release) -> bool {
        self.standing(release) == Standing::Approved || self.has_started(release)
    }

    /// Record that a session started from `release` at `date`; the first one
    /// is kept. It takes no lock, so it never waits for a release being
    /// installed: the file is replaced whole, and any start will do.
    ///
    /// # Errors
    ///
    /// The release's folder cannot be written.
    pub fn record_start(&self, release: &Release, date: &str) -> Result<(), ReleaseError> {
        if self.has_started(release) {
            return Ok(());
        }
        write_atomic(&release.dir.join(STARTED_FILE), &format!("{date}\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_are_one_safe_line() {
        let reason: Reason = " feh\u{1b}]0;x\u{7}\nstill flickers ".parse().unwrap();
        assert_eq!(reason.to_string(), "feh ]0;x  still flickers");
        assert_eq!("--force".parse::<Reason>().unwrap().to_string(), "--force");
        assert!("".parse::<Reason>().is_err());
        assert!("\u{1b}\n".parse::<Reason>().is_err());
        assert!("ü".repeat(MAX_REASON).parse::<Reason>().is_ok());
        assert!("ü".repeat(MAX_REASON + 1).parse::<Reason>().is_err());
    }

    #[test]
    fn verdicts_round_trip_and_bad_ones_are_refused() {
        let date = "2026-12-17T21:40:00Z".to_owned();
        for verdict in [
            Verdict::Approved { date: date.clone() },
            Verdict::Rejected {
                date,
                reason: "a \"quoted\" \\ reason".parse().unwrap(),
            },
        ] {
            let text = toml::to_string(&verdict).unwrap();
            assert_eq!(Verdict::parse(&text).unwrap(), verdict, "{text}");
            let later = format!("{text}by = \"someone\"\n");
            assert_eq!(Verdict::parse(&later).unwrap(), verdict, "{later}");
            assert!(Verdict::parse(&text[..text.len() / 2]).is_err(), "{text}");
        }
        for bad in [
            "",
            "verdict = \"withdrawn\"\ndate = \"2026-12-17T21:40:00Z\"\n",
            "verdict = \"approved\"\n",
            "verdict = \"approved\"\ndate = \"soon\"\n",
            "verdict = \"rejected\"\ndate = \"2026-12-17T21:40:00Z\"\n",
            "verdict = \"rejected\"\ndate = \"2026-12-17T21:40:00Z\"\nreason = \" \"\n",
        ] {
            assert!(Verdict::parse(bad).is_err(), "{bad:?}");
        }
    }
}
