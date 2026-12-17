// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A release store in a temporary folder, never the owner's.

#![allow(dead_code)] // Each test program uses a part of it.

pub mod repo;

use std::fs;
use std::path::{Path, PathBuf};

use livspeil_release::{
    COMMAND, Install, Installed, LIVE, Manifest, Product, Release, ReleaseError, Store,
    VERDICT_FILE, release_id,
};

pub const COMMIT: &str = "6472ce2a2b3c4d5e6f708192a3b4c5d6e7f80912";
pub const NOW: &str = "2026-12-18T09:00:00Z";

pub fn eden(version: &str) -> Product {
    Product {
        name: "Eden".parse().unwrap(),
        version: version.parse().unwrap(),
    }
}

/// A temporary folder with a store and the two programs to install.
pub struct Home {
    pub dir: tempfile::TempDir,
    pub store: Store,
}

impl Home {
    pub fn new() -> Home {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("share/livspeil"));
        for name in [COMMAND, LIVE] {
            fs::write(dir.path().join(name), name).unwrap();
        }
        Home { dir, store }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// What `make release` hands the store: a candidate of `product` built
    /// at `time` (HH:MM) from `commit`.
    pub fn candidate(&self, time: &str, product: &Product, commit: &str) -> Manifest {
        let date = format!("2026-12-17T{time}:00Z");
        Manifest {
            id: self
                .store
                .free_id(&release_id(&date, commit, false).unwrap()),
            version: Some(product.version),
            name: Some(product.name.clone()),
            candidate: None,
            source: None,
            commit: commit.into(),
            tag: None,
            date,
            previous: self.store.newest().map(|r| r.id().to_owned()),
            dirty: false,
            changes: vec!["a change".into()],
        }
    }

    pub fn install(&self, manifest: Manifest) -> Result<Installed, ReleaseError> {
        self.store.install(Install {
            manifest,
            binaries: vec![self.path().join(COMMAND), self.path().join(LIVE)],
            command_link: None,
            fonts: None,
        })
    }

    /// Install the next candidate of Eden `version`, built at `time`.
    pub fn build(&self, time: &str, version: &str) -> Release {
        self.install(self.candidate(time, &eden(version), COMMIT))
            .unwrap()
            .release
    }

    /// A release as v0.1.1's `make release` wrote it: the manifest's text
    /// as it was then, with a tag and no version.
    pub fn old_release(&self, time: &str, tag: &str) -> Release {
        let hhmm = time.replace(':', "");
        let id = format!("20261217-{hhmm}-a850ac5");
        let dir = self.store.root().join("releases").join(&id);
        fs::create_dir_all(dir.join("bin")).unwrap();
        for name in [COMMAND, LIVE] {
            fs::write(dir.join("bin").join(name), name).unwrap();
        }
        fs::write(
            dir.join("manifest.toml"),
            format!(
                "id = \"{id}\"\ncommit = \"a850ac5d3c1b2a4958675645342312010f0e0d0c\"\n\
                 tag = \"{tag}\"\ndate = \"2026-12-17T{time}:12+00:00\"\ndirty = false\n\
                 changes = [\"live: a fix\"]\n"
            ),
        )
        .unwrap();
        self.store.release(&id).expect("an old manifest reads")
    }

    pub fn write_verdict(&self, release: &Release, text: &str) -> PathBuf {
        let path = release.dir.join(VERDICT_FILE);
        fs::write(&path, text).unwrap();
        path
    }
}
