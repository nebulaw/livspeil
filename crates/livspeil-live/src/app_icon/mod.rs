// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Each app's own icon: the `Icon` of its desktop entry, found where apps
//! install theirs ([`find`]) and decoded ([`decode`]) on a thread of its
//! own, so neither the session's start nor the launcher waits for it.

mod decode;
mod find;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use livspeil_ui_core::ImageData;

use crate::apps::AppEntry;

/// The side of a decoded icon in pixels: twice the side the launcher shows
/// it at, so it is sharp at a scale of 2 and halves evenly at 1.
pub(crate) const ICON_PX: u32 = 56;

/// The icons of `apps` by app id, from the data folders `dirs` (those that
/// hold `applications` and `icons`, first first). An app whose icon is
/// missing or broken is left out.
#[must_use]
pub fn load(apps: &[AppEntry], dirs: &[PathBuf]) -> HashMap<String, ImageData> {
    let folders = find::Folders::read(dirs);
    let icon = |app: &AppEntry| {
        folders
            .candidates(app.icon.as_deref()?, ICON_PX)
            .iter()
            .find_map(|path| decode::decode(path, ICON_PX))
    };
    apps.iter()
        .filter_map(|app| Some((app.id.clone(), icon(app)?)))
        .collect()
}

/// The icons read so far, and the ones being read.
#[derive(Debug, Default)]
pub(crate) struct AppIcons {
    ready: HashMap<String, ImageData>,
    loading: Option<Receiver<HashMap<String, ImageData>>>,
}

impl AppIcons {
    /// Read the icons of `apps` on a thread; the old ones stay until then.
    pub(crate) fn reload(&mut self, apps: Vec<AppEntry>, dirs: Vec<PathBuf>) {
        let (tx, rx) = channel();
        let worker = std::thread::Builder::new()
            .name("app-icons".into())
            .spawn(move || {
                // No receiver: a newer reading replaced this one.
                let _ = tx.send(load(&apps, &dirs));
            });
        match worker {
            Ok(_) => self.loading = Some(rx),
            Err(e) => tracing::warn!(error = %e, "app icons are not read"),
        }
    }

    /// Use `icons` from now on.
    pub(crate) fn set(&mut self, icons: HashMap<String, ImageData>) {
        self.ready = icons;
        self.loading = None;
    }

    /// Take over what the thread has read, if it is done.
    pub(crate) fn poll(&mut self) {
        match self.loading.as_ref().map(Receiver::try_recv) {
            Some(Ok(icons)) => self.set(icons),
            Some(Err(TryRecvError::Disconnected)) => {
                tracing::warn!("reading app icons failed");
                self.loading = None;
            }
            Some(Err(TryRecvError::Empty)) | None => {}
        }
    }

    /// The icon of the app `id`.
    pub(crate) fn get(&self, id: &str) -> Option<&ImageData> {
        self.ready.get(id)
    }
}
