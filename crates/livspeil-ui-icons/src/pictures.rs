// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Livspeil's own pictures of apps (D124): drawn for the app tile, on the
//! icon's whole canvas, for an app that installs no picture of its own. They
//! are the files of `assets/icons/apps`; `assets/icons/catalogue.toml` lists
//! them with the freedesktop icon names and categories each answers to, and
//! its test holds this table to it.

/// A style of Livspeil's own pictures of apps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PictureStyle {
    /// One glass object, milky on the dark tile and smoked on the light one.
    #[default]
    SmokedGlass,
}

/// Whose tile a picture is drawn for: the light scheme's or the dark one's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Appearance {
    /// The light scheme's tile.
    Light,
    /// The dark scheme's tile.
    #[default]
    Dark,
}

/// An app Livspeil has pictures of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PicturedApp(&'static Pictured);

/// The PNG files of one app in one style and appearance, largest first.
type Sizes = [(u32, &'static [u8]); 4];

#[derive(Debug, PartialEq, Eq)]
struct Pictured {
    app: &'static str,
    names: &'static [&'static str],
    categories: &'static [&'static [&'static str]],
    light: Sizes,
    dark: Sizes,
}

/// The Smoked Glass pictures of `$app` in the folder `$look`.
macro_rules! smoked_glass {
    ($look:literal, $app:literal) => {
        [
            (512, smoked_glass!(@file $look, $app, "")),
            (96, smoked_glass!(@file $look, $app, "-96")),
            (48, smoked_glass!(@file $look, $app, "-48")),
            (24, smoked_glass!(@file $look, $app, "-24")),
        ]
    };
    (@file $look:literal, $app:literal, $size:literal) => {
        include_bytes!(concat!(
            "../../../assets/icons/apps/smoked-glass/",
            $look,
            "/",
            $app,
            $size,
            ".png"
        )) as &[u8]
    };
}

macro_rules! pictured {
    ($app:literal, names: $names:expr, categories: $categories:expr) => {
        Pictured {
            app: $app,
            names: &$names,
            categories: &$categories,
            light: smoked_glass!("light", $app),
            dark: smoked_glass!("dark", $app),
        }
    };
}

static PICTURED: [Pictured; 6] = [
    pictured!("browser", names: ["internet-web-browser"], categories: [&["WebBrowser"]]),
    pictured!("calculator", names: ["accessories-calculator"], categories: [&["Calculator"]]),
    pictured!("files", names: ["system-file-manager"], categories: [&["FileManager"]]),
    pictured!("music", names: [], categories: [&["Music"], &["Audio", "Player"]]),
    pictured!("settings", names: ["preferences-system"], categories: [&["Settings"]]),
    pictured!("terminal", names: ["utilities-terminal"], categories: [&["TerminalEmulator"]]),
];

impl PicturedApp {
    /// Every app Livspeil has pictures of.
    pub fn all() -> impl Iterator<Item = Self> {
        PICTURED.iter().map(PicturedApp)
    }

    /// The app whose pictures stand for one whose icon is called `icon`, or
    /// else that is in every category of one of its sets: by name first,
    /// then by category, each in the catalogue's order.
    #[must_use]
    pub fn find<S: AsRef<str>>(icon: Option<&str>, categories: &[S]) -> Option<Self> {
        let named = icon.and_then(|icon| Self::all().find(|p| p.0.names.contains(&icon)));
        let is_in = |set: &&[&str]| {
            set.iter()
                .all(|wanted| categories.iter().any(|c| c.as_ref() == *wanted))
        };
        named.or_else(|| Self::all().find(|p| p.0.categories.iter().any(is_in)))
    }

    /// What the catalogue calls it, such as `terminal`.
    #[must_use]
    pub fn name(self) -> &'static str {
        self.0.app
    }

    /// The freedesktop icon names it answers to.
    #[must_use]
    pub fn icon_names(self) -> &'static [&'static str] {
        self.0.names
    }

    /// The sets of freedesktop categories it answers to: an app in every
    /// category of one set.
    #[must_use]
    pub fn categories(self) -> &'static [&'static [&'static str]] {
        self.0.categories
    }

    /// Its pictures in `style` for `appearance`'s tile: each side in pixels
    /// and its PNG file (8-bit RGBA), largest first.
    #[must_use]
    pub fn sizes(self, style: PictureStyle, appearance: Appearance) -> &'static Sizes {
        match (style, appearance) {
            (PictureStyle::SmokedGlass, Appearance::Light) => &self.0.light,
            (PictureStyle::SmokedGlass, Appearance::Dark) => &self.0.dark,
        }
    }

    /// Its picture in `style` for `appearance`'s tile that is the smallest
    /// at least `px` pixels wide, or else the largest: its side and its PNG
    /// file. Each size is drawn for its size, so the nearest is the best.
    #[must_use]
    pub fn png(self, style: PictureStyle, appearance: Appearance, px: u32) -> (u32, &'static [u8]) {
        let sizes = self.sizes(style, appearance);
        let fits = sizes.iter().rev().find(|(side, _)| *side >= px);
        *fits.unwrap_or(&sizes[0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_is_found_by_its_icon_s_name_then_by_its_categories() {
        let find = |icon: Option<&str>, categories: &[&str]| {
            PicturedApp::find(icon, categories).map(PicturedApp::name)
        };
        assert_eq!(find(Some("utilities-terminal"), &[]), Some("terminal"));
        // The name wins over the categories.
        let named = find(Some("system-file-manager"), &["TerminalEmulator"]);
        assert_eq!(named, Some("files"));
        assert_eq!(
            find(Some("org.example.Term"), &["System", "TerminalEmulator"]),
            Some("terminal")
        );
        // Every category of a set, not one of them.
        assert_eq!(
            find(None, &["AudioVideo", "Audio", "Player"]),
            Some("music")
        );
        assert_eq!(find(None, &["AudioVideo", "Audio", "Mixer"]), None);
        assert_eq!(find(None, &["Player"]), None);
        assert_eq!(find(Some("firefox"), &["Network"]), None);
    }

    #[test]
    fn the_nearest_size_at_least_as_large_is_chosen() {
        let terminal = PicturedApp::find(Some("utilities-terminal"), &[""; 0]).unwrap();
        let side = |px| {
            terminal
                .png(PictureStyle::SmokedGlass, Appearance::Dark, px)
                .0
        };
        assert_eq!(
            [
                side(1),
                side(24),
                side(25),
                side(88),
                side(96),
                side(97),
                side(4000)
            ],
            [24, 24, 48, 96, 96, 512, 512]
        );
        let light = terminal
            .png(PictureStyle::SmokedGlass, Appearance::Light, 48)
            .1;
        let dark = terminal
            .png(PictureStyle::SmokedGlass, Appearance::Dark, 48)
            .1;
        assert_ne!(light, dark);
    }
}
