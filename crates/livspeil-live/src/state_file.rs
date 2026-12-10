// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Live's small state files (the launcher's recents, where windows
//! floated): where they live, read with a size bound, and written so a
//! crash never leaves half of one.

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A bounded retry keeps a hostile or abandoned name collision from
/// blocking forever.
const TEMP_ATTEMPTS: u8 = 16;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Where state file `name` is kept: `livspeil/<name>` under
/// `$XDG_STATE_HOME` (default `~/.local/state`; a relative one is not
/// used). `env` reads an environment variable.
pub(crate) fn state_path(env: impl Fn(&str) -> Option<String>, name: &str) -> Option<PathBuf> {
    let absolute = |p: String| {
        let p = PathBuf::from(p);
        p.is_absolute().then_some(p)
    };
    let state = env("XDG_STATE_HOME").and_then(absolute).or_else(|| {
        env("HOME")
            .and_then(absolute)
            .map(|h| h.join(".local/state"))
    })?;
    Some(state.join("livspeil").join(name))
}

/// The text of the file at `path`, if it is there, UTF-8 and at most `max`
/// bytes.
pub(crate) fn read_bounded(path: &Path, max: u64) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > max {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Write `text` to `path` through a uniquely named sibling, then rename it
/// over: a crash never leaves half a file, and concurrent writers never
/// share a staging path. `create_new` also keeps a symlink planted at the
/// staging name from redirecting the write.
pub(crate) fn write_atomically(path: &Path, text: &str) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .map_or_else(|| "state".into(), |n| n.to_string_lossy());
    for _ in 0..TEMP_ATTEMPTS {
        let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".{name}.{}.{}.tmp", std::process::id(), sequence));
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let write = file
            .write_all(text.as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = write {
            let _ = std::fs::remove_file(&tmp);
            return Err(error);
        }
        return match std::fs::rename(&tmp, path) {
            Ok(()) => sync_directory(dir),
            Err(error) => {
                let _ = std::fs::remove_file(&tmp);
                Err(error)
            }
        };
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate a unique temporary file",
    ))
}

/// Persist the directory entry the rename made where the platform exposes
/// directory fsync: without it a power loss can keep the synced temporary
/// file but lose the new name.
fn sync_directory(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}
