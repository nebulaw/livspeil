// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Each app's own icon: the `Icon` of its desktop entry, found where apps
//! install theirs ([`find`]) and decoded ([`decode`]) on a thread of its
//! own, so neither the shell's start nor the launcher waits for it.

mod decode;
mod find;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use livspeil_ui_core::ImageData;

use livspeil_apps::AppEntry;

/// The icons of `apps` by app id, from the data folders `dirs` (those that
/// hold `applications` and `icons`, first first), each `px` pixels a side.
/// An app whose icon is missing or broken is left out.
#[must_use]
pub fn load(apps: &[AppEntry], dirs: &[PathBuf], px: u32) -> HashMap<String, ImageData> {
    let folders = find::Folders::read(dirs);
    let icon = |app: &AppEntry| {
        folders
            .candidates(app.icon.as_deref()?, px)
            .iter()
            .find_map(|path| decode::decode(path, px))
    };
    apps.iter()
        .filter_map(|app| Some((app.id.clone(), icon(app)?)))
        .collect()
}

/// The icons read so far, and the ones being read.
#[derive(Debug, Default)]
pub(crate) struct Icons {
    ready: HashMap<String, ImageData>,
    /// The side in pixels they were last asked for.
    px: u32,
    loading: Option<Receiver<HashMap<String, ImageData>>>,
}

impl Icons {
    /// The side in pixels the icons were last read for.
    pub(crate) fn px(&self) -> u32 {
        self.px
    }

    /// Read the icons of `apps` for a side of `px` pixels on a thread; the
    /// old ones stay until then.
    pub(crate) fn reload(&mut self, apps: Vec<AppEntry>, dirs: Vec<PathBuf>, px: u32) {
        self.px = px;
        let (tx, rx) = channel();
        let worker = std::thread::Builder::new()
            .name("app-icons".into())
            .spawn(move || {
                // No receiver: a newer reading replaced this one.
                let _ = tx.send(load(&apps, &dirs, px));
            });
        match worker {
            Ok(_) => self.loading = Some(rx),
            Err(e) => tracing::warn!(error = %e, "app icons are not read"),
        }
    }

    pub(crate) fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    /// Use `icons` from now on.
    pub(crate) fn set(&mut self, icons: HashMap<String, ImageData>) {
        self.ready = icons;
        self.loading = None;
    }

    /// Take over what the thread has read, if it is done; whether it was.
    pub(crate) fn poll(&mut self) -> bool {
        match self.loading.as_ref().map(Receiver::try_recv) {
            Some(Ok(icons)) => {
                self.set(icons);
                return true;
            }
            Some(Err(TryRecvError::Disconnected)) => {
                tracing::warn!("reading app icons failed");
                self.loading = None;
            }
            Some(Err(TryRecvError::Empty)) | None => {}
        }
        false
    }

    /// The icon of the app `id`.
    pub(crate) fn get(&self, id: &str) -> Option<&ImageData> {
        self.ready.get(id)
    }
}
