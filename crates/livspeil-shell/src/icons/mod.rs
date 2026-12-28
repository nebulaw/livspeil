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
use livspeil_ui_icons::{PictureStyle, PicturedApp};

use livspeil_apps::AppEntry;

/// The icons of `apps` by app id, from the data folders `dirs` (those that
/// hold `applications` and `icons`, first first), as `layout` lays them out:
/// an app's own, or else Livspeil's picture of an app of its kind (D124).
/// An app that has neither is left out.
#[must_use]
pub fn load(apps: &[AppEntry], dirs: &[PathBuf], layout: IconLayout) -> HashMap<String, ImageData> {
    let folders = find::Folders::read(dirs);
    let icon = |app: &AppEntry| own(app, &folders, &layout).or_else(|| livspeils(app, &layout));
    apps.iter()
        .filter_map(|app| Some((app.id.clone(), icon(app)?)))
        .collect()
}

/// The logo `app` installs, on its tile's canvas.
fn own(app: &AppEntry, folders: &find::Folders, layout: &IconLayout) -> Option<ImageData> {
    let px = layout.logo_px();
    let logo = folders
        .candidates(app.icon.as_deref()?, px)
        .iter()
        .find_map(|path| decode::decode(path, px))?;
    place::on_tile(&logo, layout)
}

/// Livspeil's picture of an app of `app`'s kind, by its icon's name or its
/// categories: drawn for the tile on its whole canvas, so laid as it is.
fn livspeils(app: &AppEntry, layout: &IconLayout) -> Option<ImageData> {
    let pictured = PicturedApp::find(app.icon.as_deref(), &app.categories)?;
    let (_, png) = pictured.png(PictureStyle::default(), layout.appearance, layout.px);
    let picture = decode::from_bytes(png, layout.px)?;
    ImageData::new(layout.px, layout.px, picture.take())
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

#[cfg(test)]
mod tests {
    use livspeil_ui_theme::{Scheme, Theme};

    use super::*;

    fn app(id: &str, icon: &str, categories: &str) -> AppEntry {
        let text = format!(
            "[Desktop Entry]\nType=Application\nName={id}\nExec={id}\nIcon={icon}\n\
             Categories={categories}\n"
        );
        livspeil_apps::parse(&format!("{id}.desktop"), &text).unwrap()
    }

    fn layout(scheme: Scheme) -> IconLayout {
        let theme = Theme {
            scheme,
            ..Theme::default()
        };
        IconLayout::new(24.0, 2.0, &theme)
    }

    #[test]
    fn an_app_without_a_picture_of_its_own_has_livspeil_s_for_its_kind() {
        let data = tempfile::tempdir().unwrap();
        let hicolor = data.path().join("icons/hicolor/scalable/apps");
        std::fs::create_dir_all(&hicolor).unwrap();
        let drawing = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><path fill="red" d="M0 0h8v8H0z"/></svg>"#;
        std::fs::write(hicolor.join("own.svg"), drawing).unwrap();
        let apps = [
            app("named", "utilities-terminal", "System;"),
            app("kind", "org.example.Term", "System;TerminalEmulator;"),
            app("owned", "own", "System;TerminalEmulator;"),
            app("unknown", "org.example.Thing", "Utility;"),
        ];
        let dirs = [data.path().to_owned()];
        let dark = load(&apps, &dirs, layout(Scheme::Dark));
        let light = load(&apps, &dirs, layout(Scheme::Light));
        // By its icon's name, or else by its categories: the same picture,
        // the one drawn for the scheme's tile, the icon's size.
        let named = &dark["named.desktop"];
        assert_eq!((named.width(), named.height()), (48, 48));
        assert_eq!(named.rgba(), dark["kind.desktop"].rgba());
        assert_ne!(named.rgba(), light["named.desktop"].rgba());
        // An app's own logo is kept; one of no known kind has none.
        assert_ne!(dark["owned.desktop"].rgba(), named.rgba());
        assert!(!dark.contains_key("unknown.desktop"));
    }
}
