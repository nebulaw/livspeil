// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `cargo xtask sweep`: delete the build cache's compiled units that no
//! build has touched for a while.
//!
//! Cargo keeps each compiled unit in `target/<profile>/build/<package>/
//! <hash>/` and never removes one: a new hash appears whenever the flags,
//! the features (a `-p` run, the workspace run, clippy), a dependency or
//! the toolchain change, and the old one stays. Test binaries are hundreds
//! of megabytes, so the cache grew past 130 GB and filled the disk. The
//! sweep bounds it by age: a unit last written more than the given number
//! of days ago is deleted, and rebuilt if it is ever needed again. The
//! same goes for `target/<profile>/incremental/<crate>/` session caches.
//!
//! Only directories at exactly those depths are touched, and symbolic
//! links are never followed.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// What `cargo xtask check` sweeps: three days of disuse.
pub const CHECK_DAYS: u64 = 3;

/// What one sweep removed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Swept {
    pub units: usize,
    pub bytes: u64,
}

/// Sweep the workspace's target directory; prints what it removed.
pub fn run(days: u64) -> bool {
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"),
        PathBuf::from,
    );
    let cutoff = SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60);
    match sweep(&target, cutoff) {
        Ok(swept) => {
            println!(
                "sweep: removed {} build units unused for {days} days ({:.1} GB)",
                swept.units,
                swept.bytes as f64 / 1e9
            );
            true
        }
        Err(e) => {
            eprintln!("sweep: {}: {e}", target.display());
            false
        }
    }
}

/// Delete every unit under `target` last written before `cutoff`.
pub fn sweep(target: &Path, cutoff: SystemTime) -> io::Result<Swept> {
    let mut swept = Swept::default();
    if !is_dir(target) {
        return Ok(swept);
    }
    for profile in dirs(target)? {
        for package in dirs(&profile.join("build"))? {
            for unit in dirs(&package)? {
                remove_if_stale(&unit, cutoff, &mut swept)?;
            }
        }
        for unit in dirs(&profile.join("incremental"))? {
            remove_if_stale(&unit, cutoff, &mut swept)?;
        }
    }
    Ok(swept)
}

fn remove_if_stale(unit: &Path, cutoff: SystemTime, swept: &mut Swept) -> io::Result<()> {
    if last_written(unit)? >= cutoff {
        return Ok(());
    }
    let bytes = size(unit)?;
    fs::remove_dir_all(unit)?;
    swept.units += 1;
    swept.bytes += bytes;
    Ok(())
}

/// The newest modification time of `dir` and its direct entries: a
/// rebuild rewrites the unit's fingerprint and output, which moves it.
fn last_written(dir: &Path) -> io::Result<SystemTime> {
    let mut newest = fs::symlink_metadata(dir)?.modified()?;
    for entry in fs::read_dir(dir)? {
        newest = newest.max(entry?.metadata()?.modified()?);
    }
    Ok(newest)
}

/// The bytes of the files under `path`, without following links.
fn size(path: &Path) -> io::Result<u64> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Ok(meta.len());
    }
    let mut total = 0;
    for entry in fs::read_dir(path)? {
        total += size(&entry?.path())?;
    }
    Ok(total)
}

/// The real directories (not links) in `dir`; none if it does not exist.
fn dirs(dir: &Path) -> io::Result<Vec<PathBuf>> {
    if !is_dir(dir) {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            out.push(entry.path());
        }
    }
    Ok(out)
}

fn is_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    /// A unit directory with one file, all last written at `when`.
    fn unit(path: &Path, bytes: usize, when: SystemTime) {
        fs::create_dir_all(path).unwrap();
        let file = path.join("bin");
        fs::write(&file, vec![0_u8; bytes]).unwrap();
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(when)
            .unwrap();
        fs::File::open(path).unwrap().set_modified(when).unwrap();
    }

    #[test]
    fn removes_units_unused_since_the_cutoff_and_nothing_else() {
        let root = std::env::temp_dir().join(format!("xtask-sweep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let now = SystemTime::now();
        let old = now - 10 * DAY;
        unit(&root.join("debug/build/live/aaaa"), 100, old);
        unit(&root.join("debug/build/live/bbbb"), 10, now);
        unit(&root.join("release/build/floor/cccc"), 7, old);
        unit(&root.join("debug/incremental/live-1234"), 5, old);
        unit(&root.join("debug/incremental/live-5678"), 5, now);
        // Not a unit: a program at the profile's top is left alone.
        unit(&root.join("debug/examples"), 3, old);
        let swept = sweep(&root, now - 7 * DAY).unwrap();
        assert_eq!(
            swept,
            Swept {
                units: 3,
                bytes: 112
            }
        );
        assert!(!root.join("debug/build/live/aaaa").exists());
        assert!(root.join("debug/build/live/bbbb/bin").exists());
        assert!(!root.join("release/build/floor/cccc").exists());
        assert!(!root.join("debug/incremental/live-1234").exists());
        assert!(root.join("debug/incremental/live-5678").exists());
        assert!(root.join("debug/examples/bin").exists());
        // A unit whose output was just rewritten counts as used.
        unit(&root.join("debug/build/live/dddd"), 1, old);
        fs::File::options()
            .write(true)
            .open(root.join("debug/build/live/dddd/bin"))
            .unwrap()
            .set_modified(now)
            .unwrap();
        assert_eq!(sweep(&root, now - 7 * DAY).unwrap(), Swept::default());
        // A missing target is not an error.
        assert_eq!(sweep(&root.join("nothing"), now).unwrap(), Swept::default());
        fs::remove_dir_all(&root).unwrap();
    }
}
