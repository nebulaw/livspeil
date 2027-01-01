// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Design tokens (UI spec section 7) and materials (section 8).

use crate::color::Color;
use crate::components::Components;
use crate::typography::Typography;

/// Light or dark color scheme. Dark is the default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Scheme {
    /// Dark-first default.
    #[default]
    Dark,
    /// Light scheme.
    Light,
}

/// Information density.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Density {
    /// Roomier: 13/15 body, 32 px rows.
    #[default]
    Simple,
    /// Denser tools: 12/13 body, 24 px rows.
    Pro,
}

/// Material quality tier (GPU budget).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub enum Tier {
    /// No blur: opaque tints.
    T0,
    /// Reduced blur, no saturation boost.
    T1,
    /// Full recipe.
    #[default]
    T2,
}

/// Spacing scale: 2, 4, 8, 12, 16, 24, 32.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spacing(pub [f32; 7]);

impl Spacing {
    /// Step `i` of the scale (clamped to the last step).
    #[must_use]
    pub fn step(&self, i: usize) -> f32 {
        self.0[i.min(self.0.len() - 1)]
    }
}

/// Corner radii (continuous corners).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Radii {
    /// 4
    pub xs: f32,
    /// 6
    pub sm: f32,
    /// 10
    pub md: f32,
    /// 14
    pub lg: f32,
    /// 12
    pub window: f32,
}

/// Type scale. Letter spacing and the weights drawn are the family's
/// profile's ([`Typography`], D128).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeScale {
    /// 11, 12, 13, 15, 17, 22, 28.
    pub sizes: [f32; 7],
    /// 400, 500, 600.
    pub weights: [u16; 3],
}

/// Metrics that depend on [`Density`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DensityMetrics {
    /// Body text size.
    pub body: f32,
    /// Emphasized body / control label size.
    pub body_large: f32,
    /// List, table and control row height.
    pub row_height: f32,
}

/// Icon sizes: 14, 16, 20, 24.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IconSizes(pub [f32; 4]);

/// Semantic color roles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorRoles {
    /// `surface.0..3`, from the window background up.
    pub surface: [Color; 4],
    /// High-emphasis text.
    pub text_primary: Color,
    /// 62% text.
    pub text_secondary: Color,
    /// 42% text.
    pub text_tertiary: Color,
    /// Accent before contrast clamping (see [`Theme::accent`]).
    pub accent: Color,
    /// Destructive actions.
    pub danger: Color,
    /// Warnings.
    pub warning: Color,
    /// Success.
    pub success: Color,
    /// Keyboard focus ring.
    pub focus_ring: Color,
    /// The highlighted row of a menu or list: a neutral overlay on the
    /// surface it sits on (light on dark, dark on light); text on it keeps
    /// its color.
    pub row_highlight: Color,
    /// A faint inner highlight along the top edge of a raised surface.
    pub top_highlight: Color,
    /// The edge of the focused window.
    pub edge_focused: Color,
    /// The edge of an unfocused window.
    pub edge_unfocused: Color,
    /// What dims the screen behind a dialog.
    pub scrim: Color,
    /// The color at the top of an app's tile (D124).
    pub tile_top: Color,
    /// The color of a tile's face, between the top and the bottom.
    pub tile_face: Color,
    /// The color at the bottom of a tile.
    pub tile_bottom: Color,
    /// The hairline just inside a tile's edge.
    pub tile_edge: Color,
    /// The shadow under a tile: black at this color's opacity, as every
    /// shadow.
    pub tile_shadow: Color,
}

/// Role names as used in `theme.toml`.
pub const COLOR_ROLE_NAMES: [&str; 22] = [
    "surface.0",
    "surface.1",
    "surface.2",
    "surface.3",
    "text.primary",
    "text.secondary",
    "text.tertiary",
    "accent",
    "danger",
    "warning",
    "success",
    "focus-ring",
    "highlight.row",
    "highlight.top",
    "edge.focused",
    "edge.unfocused",
    "scrim",
    "tile.top",
    "tile.face",
    "tile.bottom",
    "tile.edge",
    "tile.shadow",
];

impl ColorRoles {
    /// The role called `name` (see [`COLOR_ROLE_NAMES`]).
    pub fn role_mut(&mut self, name: &str) -> Option<&mut Color> {
        Some(match name {
            "surface.0" => &mut self.surface[0],
            "surface.1" => &mut self.surface[1],
            "surface.2" => &mut self.surface[2],
            "surface.3" => &mut self.surface[3],
            "text.primary" => &mut self.text_primary,
            "text.secondary" => &mut self.text_secondary,
            "text.tertiary" => &mut self.text_tertiary,
            "accent" => &mut self.accent,
            "danger" => &mut self.danger,
            "warning" => &mut self.warning,
            "success" => &mut self.success,
            "focus-ring" => &mut self.focus_ring,
            "highlight.row" => &mut self.row_highlight,
            "highlight.top" => &mut self.top_highlight,
            "edge.focused" => &mut self.edge_focused,
            "edge.unfocused" => &mut self.edge_unfocused,
            "scrim" => &mut self.scrim,
            "tile.top" => &mut self.tile_top,
            "tile.face" => &mut self.tile_face,
            "tile.bottom" => &mut self.tile_bottom,
            "tile.edge" => &mut self.tile_edge,
            "tile.shadow" => &mut self.tile_shadow,
            _ => return None,
        })
    }

    /// Dark-first defaults.
    #[must_use]
    pub fn dark() -> Self {
        let text = Color::oklch(0.97, 0.0, 0.0, 1.0);
        ColorRoles {
            // Neutral (chroma 0) black ramp: no blue cast (D59).
            surface: [0.10, 0.15, 0.19, 0.23].map(|l| Color::oklch(l, 0.0, 0.0, 1.0)),
            text_primary: text.with_alpha(0.92),
            text_secondary: text.with_alpha(0.62),
            text_tertiary: text.with_alpha(0.42),
            // Neutral accent and focus: near white, no hue (D84).
            accent: Color::oklch(0.90, 0.0, 0.0, 1.0),
            danger: Color::oklch(0.66, 0.20, 25.0, 1.0),
            warning: Color::oklch(0.80, 0.15, 80.0, 1.0),
            success: Color::oklch(0.72, 0.15, 150.0, 1.0),
            focus_ring: Color::oklch(0.92, 0.0, 0.0, 0.85),
            // Depth on black comes from light, not shadow: white overlays.
            row_highlight: Color::WHITE.with_alpha(0.10),
            top_highlight: Color::WHITE.with_alpha(0.08),
            edge_focused: Color::WHITE.with_alpha(0.14),
            edge_unfocused: Color::WHITE.with_alpha(0.06),
            scrim: Color::BLACK.with_alpha(0.45),
            // A tile is lit from above: lighter at the top than its face.
            tile_top: Color::oklch(0.23, 0.0, 0.0, 1.0),
            tile_face: Color::oklch(0.19, 0.0, 0.0, 1.0),
            tile_bottom: Color::oklch(0.15, 0.0, 0.0, 1.0),
            tile_edge: Color::WHITE.with_alpha(0.14),
            tile_shadow: Color::BLACK.with_alpha(0.50),
        }
    }

    /// Light defaults.
    #[must_use]
    pub fn light() -> Self {
        let text = Color::oklch(0.16, 0.0, 0.0, 1.0);
        ColorRoles {
            // `surface.0` is #FAFAFA (D62); the other surfaces stay neutral.
            surface: [
                Color::srgb8(0xFA, 0xFA, 0xFA, 0xFF),
                Color::oklch(0.95, 0.0, 0.0, 1.0),
                Color::oklch(0.92, 0.0, 0.0, 1.0),
                Color::oklch(0.89, 0.0, 0.0, 1.0),
            ],
            text_primary: text.with_alpha(0.90),
            text_secondary: text.with_alpha(0.62),
            text_tertiary: text.with_alpha(0.42),
            // Neutral accent and focus: near black, no hue (D84).
            accent: Color::oklch(0.22, 0.0, 0.0, 1.0),
            danger: Color::oklch(0.56, 0.21, 25.0, 1.0),
            warning: Color::oklch(0.68, 0.16, 70.0, 1.0),
            success: Color::oklch(0.58, 0.15, 150.0, 1.0),
            focus_ring: Color::oklch(0.25, 0.0, 0.0, 0.85),
            row_highlight: Color::BLACK.with_alpha(0.07),
            top_highlight: Color::WHITE.with_alpha(0.60),
            edge_focused: Color::BLACK.with_alpha(0.16),
            edge_unfocused: Color::BLACK.with_alpha(0.08),
            scrim: Color::BLACK.with_alpha(0.25),
            tile_top: Color::srgb8(0xFA, 0xFA, 0xFA, 0xFF),
            tile_face: Color::oklch(0.95, 0.0, 0.0, 1.0),
            tile_bottom: Color::oklch(0.89, 0.0, 0.0, 1.0),
            tile_edge: Color::BLACK.with_alpha(0.16),
            tile_shadow: Color::BLACK.with_alpha(0.12),
        }
    }
}

/// One shadow layer: offset, blur radius, spread and black at `alpha`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowLayer {
    /// Horizontal offset.
    pub x: f32,
    /// Vertical offset.
    pub y: f32,
    /// Blur radius.
    pub blur: f32,
    /// Spread.
    pub spread: f32,
    /// Opacity of the (black) shadow.
    pub alpha: f32,
}

impl ShadowLayer {
    /// A layer.
    #[must_use]
    pub const fn new(x: f32, y: f32, blur: f32, alpha: f32) -> Self {
        ShadowLayer {
            x,
            y,
            blur,
            spread: 0.0,
            alpha,
        }
    }
}

/// A two-layer shadow: a large soft key layer and a tight contact layer.
/// `e1` has only one layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    /// Key (large) layer.
    pub key: ShadowLayer,
    /// Contact (small) layer.
    pub contact: Option<ShadowLayer>,
}

/// Elevation levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Elevation {
    /// `0 1 2`
    E1,
    /// `0 4 12` + `0 1 2`
    E2,
    /// `0 12 32` + `0 2 6`
    E3,
    /// `0 24 64` + `0 4 12`
    E4,
}

impl Elevation {
    /// 0-based index.
    #[must_use]
    pub fn index(self) -> usize {
        self as usize
    }
}

/// Surface materials.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Material {
    /// Dense tools, inspectors.
    Solid,
    /// Menubar, docks, sidebars.
    Frost,
    /// Tooltips, menus.
    Glass,
    /// Panes docked on a ground, apart by a gap (the Debug mode's stage
    /// and panels): opaque, no backdrop, with the menus' rim, so they
    /// read as cards on the ground at no backdrop cost.
    Pane,
    /// Text over the scene: no surface.
    Ink,
}

/// A concrete material recipe for one tier, ready for the renderer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaterialRecipe {
    /// Backdrop blur radius in px; 0 = no backdrop sampling.
    pub blur: f32,
    /// Tint fill (alpha = tint strength); transparent for Ink.
    pub tint: Color,
    /// Backdrop saturation multiplier.
    pub saturate: f32,
    /// Inner highlight (white) alpha, whole hairline.
    pub highlight: f32,
    /// Top rim highlight (white) alpha.
    pub rim: f32,
    /// Hairline border (white) alpha.
    pub hairline: f32,
    /// Shadow.
    pub elevation: Option<Elevation>,
    /// Subtle text shadow (Ink).
    pub text_shadow: bool,
}

/// All tokens.
#[derive(Clone, Debug, PartialEq)]
pub struct Tokens {
    /// Spacing scale.
    pub spacing: Spacing,
    /// Radii.
    pub radii: Radii,
    /// Type scale.
    pub type_scale: TypeScale,
    /// Metrics for Simple density.
    pub simple: DensityMetrics,
    /// Metrics for Pro density.
    pub pro: DensityMetrics,
    /// Icon sizes.
    pub icons: IconSizes,
    /// Shadows for e1..e4 in the light scheme.
    pub elevations: [Shadow; 4],
    /// Shadows for e1..e4 in the dark scheme: stronger, since a black
    /// shadow on a near-black surface needs more weight to be seen.
    pub elevations_dark: [Shadow; 4],
    /// Dark scheme colors.
    pub dark: ColorRoles,
    /// Light scheme colors.
    pub light: ColorRoles,
    /// Sizes that belong to one widget.
    pub components: Components,
    /// The family of each role, with its profile (D128).
    pub typography: Typography,
}

impl Default for Tokens {
    fn default() -> Self {
        Tokens {
            spacing: Spacing([2.0, 4.0, 8.0, 12.0, 16.0, 24.0, 32.0]),
            radii: Radii {
                xs: 4.0,
                sm: 6.0,
                md: 10.0,
                lg: 14.0,
                window: 17.0,
            },
            type_scale: TypeScale {
                sizes: [11.0, 12.0, 13.0, 15.0, 17.0, 22.0, 28.0],
                weights: [400, 500, 600],
            },
            simple: DensityMetrics {
                body: 13.0,
                body_large: 15.0,
                row_height: 32.0,
            },
            pro: DensityMetrics {
                body: 12.0,
                body_large: 13.0,
                row_height: 24.0,
            },
            icons: IconSizes([14.0, 16.0, 20.0, 24.0]),
            // Soft, wide, low-alpha stacks (D60): no hard dark bands on light
            // surfaces.
            elevations: [
                Shadow {
                    key: ShadowLayer::new(0.0, 1.0, 3.0, 0.12),
                    contact: None,
                },
                Shadow {
                    key: ShadowLayer::new(0.0, 6.0, 20.0, 0.12),
                    contact: Some(ShadowLayer::new(0.0, 1.0, 2.0, 0.08)),
                },
                Shadow {
                    key: ShadowLayer::new(0.0, 14.0, 40.0, 0.16),
                    contact: Some(ShadowLayer::new(0.0, 2.0, 6.0, 0.10)),
                },
                Shadow {
                    key: ShadowLayer::new(0.0, 24.0, 64.0, 0.20),
                    contact: Some(ShadowLayer::new(0.0, 4.0, 12.0, 0.12)),
                },
            ],
            elevations_dark: [
                Shadow {
                    key: ShadowLayer::new(0.0, 1.0, 3.0, 0.50),
                    contact: None,
                },
                Shadow {
                    key: ShadowLayer::new(0.0, 6.0, 20.0, 0.45),
                    contact: Some(ShadowLayer::new(0.0, 1.0, 2.0, 0.40)),
                },
                Shadow {
                    key: ShadowLayer::new(0.0, 14.0, 40.0, 0.55),
                    contact: Some(ShadowLayer::new(0.0, 2.0, 6.0, 0.45)),
                },
                Shadow {
                    key: ShadowLayer::new(0.0, 24.0, 64.0, 0.65),
                    contact: Some(ShadowLayer::new(0.0, 4.0, 12.0, 0.50)),
                },
            ],
            dark: ColorRoles::dark(),
            light: ColorRoles::light(),
            components: Components::default(),
            typography: Typography::default(),
        }
    }
}

/// The resolved theme: tokens plus the user's choices.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Theme {
    /// Token values.
    pub tokens: Tokens,
    /// Color scheme.
    pub scheme: Scheme,
    /// Density.
    pub density: Density,
    /// Material tier.
    pub tier: Tier,
    /// Reduce transparency: materials use opaque tints.
    pub reduce_transparency: bool,
}

impl Theme {
    /// Colors for the active scheme.
    #[must_use]
    pub fn colors(&self) -> &ColorRoles {
        match self.scheme {
            Scheme::Dark => &self.tokens.dark,
            Scheme::Light => &self.tokens.light,
        }
    }

    /// Density metrics for the active density.
    #[must_use]
    pub fn metrics(&self) -> DensityMetrics {
        match self.density {
            Density::Simple => self.tokens.simple,
            Density::Pro => self.tokens.pro,
        }
    }

    /// The shadow for `elevation` in the active scheme.
    #[must_use]
    pub fn shadow(&self, elevation: Elevation) -> Shadow {
        match self.scheme {
            Scheme::Dark => self.tokens.elevations_dark[elevation.index()],
            Scheme::Light => self.tokens.elevations[elevation.index()],
        }
    }

    /// The accent, with its lightness pushed away from `surface.1` until the
    /// difference is at least 0.30 (adaptive accent, clamped for contrast).
    #[must_use]
    pub fn accent(&self) -> Color {
        clamp_contrast(self.colors().accent, self.colors().surface[1], 0.30)
    }

    /// The recipe for `material` at the active tier.
    #[must_use]
    pub fn material(&self, material: Material) -> MaterialRecipe {
        material_recipe(material, self.tier, self.reduce_transparency, self.colors())
    }
}

/// Move `color`'s lightness away from `background` so they differ by at
/// least `min_delta` (keeping chroma and hue).
#[must_use]
pub fn clamp_contrast(color: Color, background: Color, min_delta: f32) -> Color {
    let delta = color.l - background.l;
    if delta.abs() >= min_delta {
        return color;
    }
    let target = if background.l < 0.5 {
        (background.l + min_delta).min(1.0)
    } else {
        (background.l - min_delta).max(0.0)
    };
    Color { l: target, ..color }
}

/// The recipe for `material` at `tier`. "Reduce transparency" and T0 use an
/// opaque tint; T1 halves the blur and drops the saturation boost.
#[must_use]
pub fn material_recipe(
    material: Material,
    tier: Tier,
    reduce_transparency: bool,
    colors: &ColorRoles,
) -> MaterialRecipe {
    let opaque = reduce_transparency || tier == Tier::T0;
    let mut r = match material {
        Material::Solid => MaterialRecipe {
            blur: 0.0,
            tint: colors.surface[1],
            saturate: 1.0,
            highlight: 0.0,
            rim: 0.0,
            hairline: 0.06,
            elevation: Some(Elevation::E1),
            text_shadow: false,
        },
        Material::Frost => MaterialRecipe {
            blur: 24.0,
            tint: colors.surface[1].with_alpha(0.72),
            saturate: 1.3,
            highlight: 0.08,
            rim: 0.0,
            hairline: 0.06,
            elevation: Some(Elevation::E2),
            text_shadow: false,
        },
        Material::Glass => MaterialRecipe {
            blur: 16.0,
            tint: colors.surface[2].with_alpha(0.5),
            saturate: 1.0,
            highlight: 0.0,
            rim: 0.12,
            hairline: 0.06,
            elevation: Some(Elevation::E3),
            text_shadow: false,
        },
        Material::Pane => MaterialRecipe {
            blur: 0.0,
            tint: colors.surface[1],
            saturate: 1.0,
            highlight: 0.0,
            rim: 0.12,
            hairline: 0.06,
            elevation: None,
            text_shadow: false,
        },
        Material::Ink => MaterialRecipe {
            blur: 0.0,
            tint: Color::TRANSPARENT,
            saturate: 1.0,
            highlight: 0.0,
            rim: 0.0,
            hairline: 0.0,
            elevation: None,
            text_shadow: true,
        },
    };
    if material == Material::Ink {
        return r;
    }
    if opaque {
        r.blur = 0.0;
        r.saturate = 1.0;
        r.tint = r.tint.with_alpha(1.0);
    } else if tier == Tier::T1 {
        r.blur *= 0.5;
        r.saturate = 1.0;
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_tiers_degrade() {
        let colors = ColorRoles::dark();
        let t2 = material_recipe(Material::Frost, Tier::T2, false, &colors);
        assert_eq!(t2.blur, 24.0);
        assert!((t2.saturate - 1.3).abs() < 1e-6);
        let t1 = material_recipe(Material::Frost, Tier::T1, false, &colors);
        assert_eq!(t1.blur, 12.0);
        assert_eq!(t1.saturate, 1.0);
        let t0 = material_recipe(Material::Frost, Tier::T0, false, &colors);
        assert_eq!(t0.blur, 0.0);
        assert_eq!(t0.tint.alpha, 1.0);
        let rt = material_recipe(Material::Glass, Tier::T2, true, &colors);
        assert_eq!(rt.blur, 0.0);
        assert_eq!(rt.tint.alpha, 1.0);
    }

    #[test]
    fn accent_is_clamped_for_contrast() {
        let mut theme = Theme::default();
        theme.tokens.dark.accent = Color::oklch(0.25, 0.1, 250.0, 1.0);
        let a = theme.accent();
        assert!((a.l - theme.colors().surface[1].l).abs() >= 0.299);
    }

    #[test]
    fn density_metrics() {
        let mut theme = Theme::default();
        assert_eq!(theme.metrics().row_height, 32.0);
        theme.density = Density::Pro;
        assert_eq!(theme.metrics().row_height, 24.0);
        assert_eq!(theme.metrics().body, 12.0);
    }

    /// The tile is the owner's review (`livspeil-icons`, raised-icon.html:
    /// `#fafafa`, `oklch(0.95 0 0)` and `oklch(0.89 0 0)` from the top
    /// down in light, 0.23, 0.19 and 0.15 in dark); neutral, as every
    /// default but the signals (D84).
    #[test]
    fn the_tile_is_the_reviewed_one_and_neutral() {
        let srgb8 = |c: Color| c.to_srgb().map(|v| (v * 255.0).round() as u8);
        for (roles, faces) in [
            (ColorRoles::light(), [250, 238, 219]),
            (ColorRoles::dark(), [29, 20, 11]),
        ] {
            let tile = [roles.tile_top, roles.tile_face, roles.tile_bottom];
            for (c, want) in tile.into_iter().zip(faces) {
                let [r, g, b, a] = srgb8(c);
                assert_eq!((r, g, b, a), (want, want, want, 255), "{c:?}");
            }
            for c in [roles.tile_edge, roles.tile_shadow] {
                assert!(c.to_oklch()[1] < 1e-4, "{c:?}");
            }
        }
    }
}
