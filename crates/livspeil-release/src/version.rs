// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a release is called (D108): a [`Version`], the [`StageName`] of its
//! stage, and the two together, a [`Product`] ("Eden 0.1.2").

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// A version, `MAJOR.MINOR.PATCH`. Nothing else is one: no pre-release, no
/// build metadata, no leading zeros, so each version is written one way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version {
    /// 0 until Livspeil is done enough to promise stability.
    pub major: u32,
    /// The stage of the plan, something people can feel.
    pub minor: u32,
    /// Fixes and cleanup within the stage.
    pub patch: u32,
}

impl Version {
    /// The Git tag of this version once it is approved: `v0.1.2`.
    #[must_use]
    pub fn tag(self) -> String {
        format!("v{self}")
    }

    /// The version `tag` stands for, if it is one of [`Version::tag`]'s.
    #[must_use]
    pub fn from_tag(tag: &str) -> Option<Version> {
        tag.strip_prefix('v')?.parse().ok()
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl FromStr for Version {
    type Err = String;

    fn from_str(s: &str) -> Result<Version, String> {
        let number = |part: &str| {
            let plain = !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_digit())
                && (part == "0" || !part.starts_with('0'));
            plain.then(|| part.parse().ok()).flatten()
        };
        let parts: Option<Vec<u32>> = s.split('.').map(number).collect();
        match parts.as_deref() {
            Some(&[major, minor, patch]) => Ok(Version {
                major,
                minor,
                patch,
            }),
            _ => Err(format!("{s:?} is not a version (MAJOR.MINOR.PATCH)")),
        }
    }
}

impl TryFrom<String> for Version {
    type Error = String;

    fn try_from(s: String) -> Result<Version, String> {
        s.parse()
    }
}

impl From<Version> for String {
    fn from(version: Version) -> String {
        version.to_string()
    }
}

/// The name of a stage, such as "Eden": 1 to 40 letters, digits, spaces and
/// hyphens, starting with a letter and not ending in a space. So it is never
/// an option, a path or something a terminal acts on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct StageName(String);

impl StageName {
    /// The name as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for StageName {
    /// What a release made before stages had names is called.
    fn default() -> StageName {
        StageName("Livspeil".to_owned())
    }
}

impl fmt::Display for StageName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for StageName {
    type Err = String;

    fn from_str(s: &str) -> Result<StageName, String> {
        let good = s.chars().count() <= 40
            && s.starts_with(char::is_alphabetic)
            && !s.ends_with(' ')
            && s.chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-'));
        if good {
            Ok(StageName(s.to_owned()))
        } else {
            Err(format!(
                "{s:?} is not a name (1 to 40 letters, digits, spaces and hyphens, a letter first)"
            ))
        }
    }
}

impl TryFrom<String> for StageName {
    type Error = String;

    fn try_from(s: String) -> Result<StageName, String> {
        s.parse()
    }
}

impl From<StageName> for String {
    fn from(name: StageName) -> String {
        name.0
    }
}

/// A named version; as text, "Eden 0.1.2".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Product {
    /// Its stage's name.
    pub name: StageName,
    /// Its version.
    pub version: Version,
}

impl Product {
    /// The name and version a workspace's `Cargo.toml` gives Livspeil, as
    /// the release commands read them: what a build of it is.
    ///
    /// # Errors
    ///
    /// The text is not TOML, or does not have both.
    pub fn of_workspace(cargo_toml: &str) -> Result<Product, String> {
        crate::cargo_files::product(cargo_toml)
    }
}

impl fmt::Display for Product {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.name, self.version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_written_one_way() {
        let v: Version = "0.1.2".parse().unwrap();
        assert_eq!((v.major, v.minor, v.patch), (0, 1, 2));
        assert_eq!(v.to_string(), "0.1.2");
        assert_eq!(v.tag(), "v0.1.2");
        assert_eq!(Version::from_tag("v0.1.2"), Some(v));
        assert!("0.10.0".parse::<Version>().unwrap() > "0.9.9".parse().unwrap());
        for bad in [
            "",
            "1",
            "0.1",
            "0.1.2.3",
            "v0.1.2",
            "0.1.2-rc1",
            "0.1.2+b",
            "0.01.2",
            "-1.0.0",
            "+1.0.0",
            "0.1.",
            " 0.1.2",
            "0.1.2\n",
            "0.1.\u{1b}[31m",
            "../0.1",
            "0.1.4294967296",
        ] {
            assert!(bad.parse::<Version>().is_err(), "{bad:?}");
        }
        for bad in ["0.1.2", "v0.1", "6-dec-morning", "v0.1.2\n", "vv0.1.2"] {
            assert_eq!(Version::from_tag(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn names_are_plain_words() {
        for good in ["Eden", "Sun and Lamp", "Ünïque-2"] {
            assert_eq!(good.parse::<StageName>().unwrap().as_str(), good);
        }
        let long = "a".repeat(41);
        for bad in [
            "",
            " Eden",
            "Eden ",
            "-m",
            "--amend",
            "2nd",
            "../x",
            "a/b",
            "a\nb",
            "a\u{1b}[31m",
            "a\u{202e}b",
            "$(id)",
            "a;b",
            "a\"b",
            long.as_str(),
        ] {
            let error = bad.parse::<StageName>().unwrap_err();
            assert!(!error.chars().any(char::is_control), "{error:?}");
        }
    }
}
