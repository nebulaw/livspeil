// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reading and replacing small files whole: bounded reads, and writes that
//! a crash leaves either undone or done.

use std::fs;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::ReleaseError;
use crate::error::io;

/// A process-local component of temporary names.
///
/// The process id separates independent processes and this counter separates
/// concurrent operations in one process.  Temporary names are never reused by
/// a live process, so one operation cannot remove or overwrite another one's
/// staging object merely because both target the same release or metadata.
static TEMP_NONCE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn temporary_nonce() -> u64 {
    TEMP_NONCE.fetch_add(1, Ordering::Relaxed)
}

/// Read at most `max` bytes of `path` as text; a longer file is an error, and
/// so is anything but a regular file (reading a pipe would wait for ever).
pub(crate) fn read_limited(path: &Path, max: u64) -> Result<String, ReleaseError> {
    if !fs::metadata(path).map_err(io(path))?.is_file() {
        return Err(ReleaseError::Io {
            path: path.to_owned(),
            source: std::io::Error::other("not a regular file"),
        });
    }
    let file = fs::File::open(path).map_err(io(path))?;
    let mut text = String::new();
    file.take(max + 1)
        .read_to_string(&mut text)
        .map_err(io(path))?;
    if text.len() as u64 > max {
        return Err(ReleaseError::Io {
            path: path.to_owned(),
            source: std::io::Error::other(format!("larger than {max} bytes")),
        });
    }
    Ok(text)
}

/// Write `text` to `path` through a file beside it, renamed over it.
pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<(), ReleaseError> {
    let tmp = atomic_temp_path(path);
    write_atomic_at(path, text, &tmp)
}

pub(crate) fn atomic_temp_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    path.with_file_name(format!(
        ".{name}.{}-{}.tmp",
        std::process::id(),
        temporary_nonce()
    ))
}

pub(crate) fn write_atomic_at(path: &Path, text: &str, tmp: &Path) -> Result<(), ReleaseError> {
    validate_atomic_target(path)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(tmp)
        .map_err(io(tmp))?;
    if let Err(error) = file.write_all(text.as_bytes()) {
        let _ = fs::remove_file(tmp);
        return Err(io(tmp)(error));
    }
    if let Err(error) = file.sync_all() {
        let _ = fs::remove_file(tmp);
        return Err(io(tmp)(error));
    }
    drop(file);
    fs::rename(tmp, path).map_err(|e| {
        let _ = fs::remove_file(tmp);
        io(path)(e)
    })?;
    sync_parent(path)
}

/// An atomic rename never follows a target symlink, but replacing an object
/// that is not one of the store's regular metadata files would still be an
/// unsafe surprise. Validate before staging so callers fail before a release
/// publication has made progress.
pub(crate) fn validate_atomic_target(path: &Path) -> Result<(), ReleaseError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => Ok(()),
        Ok(_) => Err(ReleaseError::Refused {
            path: path.to_owned(),
            why: "is not a regular metadata file; move it away".into(),
        }),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io(path)(error)),
    }
}

#[cfg(test)]
thread_local! {
    static INJECTED_SYNC_PARENT_FAILURE: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn take_injected_sync_parent_failure(path: &Path) -> bool {
    INJECTED_SYNC_PARENT_FAILURE.with(|failure| {
        let mut failure = failure.borrow_mut();
        if failure.as_deref().is_some_and(|target| target == path) {
            *failure = None;
            true
        } else {
            false
        }
    })
}

#[cfg(test)]
pub(crate) fn fail_next_sync_parent(path: &Path) {
    INJECTED_SYNC_PARENT_FAILURE.with(|failure| {
        *failure.borrow_mut() = Some(path.to_owned());
    });
}

/// Persist a directory entry after an atomic rename. Linux and the other
/// Unix targets supported by the release store allow a directory to be
/// opened and synced like this; it closes the rename's crash-consistency
/// window without changing the store's public API.
pub(crate) fn sync_parent(path: &Path) -> Result<(), ReleaseError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    #[cfg(test)]
    if take_injected_sync_parent_failure(path) {
        return Err(ReleaseError::Io {
            path: parent.to_owned(),
            source: std::io::Error::other("injected directory sync failure"),
        });
    }
    fs::File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(io(parent))
}
