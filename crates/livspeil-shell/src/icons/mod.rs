// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Each app's own icon: the `Icon` of its desktop entry, found where apps
//! install theirs ([`find`]), decoded ([`decode`]) and laid on its tile's
//! canvas ([`place`]) on a thread of its own, so neither the shell's start
//! nor the launcher waits for it.

mod decode;
mod find;
mod place;

pub use place::IconLayout;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use livspeil_ui_core::ImageData;

use livspeil_apps::AppEntry;

/// The icons of `apps` by app id, from the data folders `dirs` (those that
/// hold `applications` and `icons`, first first), as `layout` lays them out.
/// An app whose icon is missing or broken is left out.
#[must_use]
pub fn load(apps: &[AppEntry], dirs: &[PathBuf], layout: IconLayout) -> HashMap<String, ImageData> {
    let folders = find::Folders::read(dirs);
    let px = layout.logo_px();
    let icon = |app: &AppEntry| {
        let logo = folders
            .candidates(app.icon.as_deref()?, px)
            .iter()
            .find_map(|path| decode::decode(path, px))?;
        place::on_tile(&logo, &layout)
    };
    apps.iter()
        .filter_map(|app| Some((app.id.clone(), icon(app)?)))
        .collect()
}

/// The icons read so far, and the ones being read.
#[derive(Debug, Default)]
pub(crate) struct Icons {
    ready: HashMap<String, ImageData>,
    /// How they were last asked for.
    layout: Option<IconLayout>,
    loading: Option<Receiver<HashMap<String, ImageData>>>,
}

impl Icons {
    /// How the icons were last read, if they were.
    pub(crate) fn layout(&self) -> Option<IconLayout> {
        self.layout
    }

    /// Read the icons of `apps` as `layout` lays them out, on a thread; the
    /// old ones stay until then.
    pub(crate) fn reload(&mut self, apps: Vec<AppEntry>, dirs: Vec<PathBuf>, layout: IconLayout) {
        self.layout = Some(layout);
        let (tx, rx) = channel();
        let worker = std::thread::Builder::new()
            .name("app-icons".into())
            .spawn(move || {
                // No receiver: a newer reading replaced this one.
                let _ = tx.send(load(&apps, &dirs, layout));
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
