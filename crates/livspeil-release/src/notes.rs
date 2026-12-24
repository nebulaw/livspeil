// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a version changes, in the words of the people who use it. The notes are
//! the body of its tag, which GitHub shows; there is no file of them. The
//! headings are those of Keep a Changelog 1.1.0 (<https://keepachangelog.com>),
//! as plain text, because a tag's message is not Markdown.
//!
//! ```text
//! Added
//! - Apps get time to save when you leave the desktop.
//!
//! Fixed
//! - Menus opened with a key stay open.
//! ```

use std::fmt;
use std::str::FromStr;

use crate::text::one_line;

/// The headings, in the order they stand in; each is left out when it has
/// nothing to say.
pub const HEADINGS: [&str; 6] = [
    "Added",
    "Changed",
    "Deprecated",
    "Removed",
    "Fixed",
    "Security",
];

/// The longest point, in characters: a sentence or two.
pub const MAX_POINT: usize = 200;

/// The notes of one version: at least one heading of [`HEADINGS`], in that
/// order, each with at least one point of one line and nothing a terminal acts
/// on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notes(Vec<(&'static str, Vec<String>)>);

impl FromStr for Notes {
    type Err = String;

    fn from_str(s: &str) -> Result<Notes, String> {
        let mut sections: Vec<(&'static str, Vec<String>)> = Vec::new();
        let mut next = 0;
        for line in s.lines().map(one_line).filter(|line| !line.is_empty()) {
            if let Some(point) = line.strip_prefix("- ") {
                let (_, points) = sections
                    .last_mut()
                    .ok_or_else(|| format!("{line:?} stands under no heading"))?;
                if point.chars().count() > MAX_POINT {
                    return Err(format!("longer than {MAX_POINT} characters: {line:?}"));
                }
                points.push(point.trim().to_owned());
                continue;
            }
            let at = HEADINGS.iter().position(|heading| *heading == line);
            let at = at.ok_or_else(|| {
                format!(
                    "{line:?} is neither a point (\"- ...\") nor a heading ({})",
                    HEADINGS.join(", ")
                )
            })?;
            if at < next {
                return Err(format!(
                    "{line:?} stands twice or out of order ({})",
                    HEADINGS.join(", ")
                ));
            }
            next = at + 1;
            sections.push((HEADINGS[at], Vec::new()));
        }
        if let Some((heading, _)) = sections.iter().find(|(_, points)| points.is_empty()) {
            return Err(format!("{heading:?} has no point; leave it out"));
        }
        if sections.is_empty() {
            return Err("they are empty".to_owned());
        }
        Ok(Notes(sections))
    }
}

impl fmt::Display for Notes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, (heading, points)) in self.0.iter().enumerate() {
            f.write_str(if i == 0 { "" } else { "\n\n" })?;
            f.write_str(heading)?;
            for point in points {
                write!(f, "\n- {point}")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_kept_in_one_form() {
        let read: Notes = "\nAdded\n\n-  A menu.\r\n- Another\u{1b}[31m.\nFixed\n- One record.\n"
            .parse()
            .unwrap();
        let shown = "Added\n- A menu.\n- Another [31m.\n\nFixed\n- One record.";
        assert_eq!(read.to_string(), shown);
        assert_eq!(shown.parse(), Ok(read), "what is shown reads the same");
    }

    #[test]
    fn what_is_not_the_format_is_refused_and_says_why() {
        let long = format!("Added\n- {}", "a".repeat(MAX_POINT + 1));
        for (bad, why) in [
            ("", "empty"),
            ("- A menu.", "no heading"),
            ("Added", "no point"),
            ("Added\nFixed\n- A menu.", "no point"),
            ("Fixed\n- A.\nAdded\n- B.", "out of order"),
            ("Added\n- A.\nAdded\n- B.", "twice"),
            ("New\n- A.", "neither"),
            ("Added\n- A.\nand more of it", "neither"),
            (&long, "longer"),
        ] {
            let error = bad.parse::<Notes>().unwrap_err();
            assert!(error.contains(why), "{bad:?}: {error}");
        }
    }
}
