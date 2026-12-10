// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where each app's windows last floated, so the next window of that app
//! opens at that size (and, if the person wants, at that place).
//!
//! Kept by app id, newest last, at most [`Places::LIMIT`] apps; the oldest
//! is forgotten first. The host keeps it between sessions as a small TOML
//! file ([`Places::parse`], [`Places::to_toml`]); a file that cannot be
//! read is no places, never an error that stops the desktop.

use serde::{Deserialize, Serialize};

use crate::geometry::Rect;

/// The last floating place of each app's windows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Places {
    /// By app id, the newest last.
    places: Vec<(String, Rect)>,
    /// One more on every change, so the host knows when to save.
    generation: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    place: Vec<RawPlace>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RawPlace {
    app_id: String,
    /// x, y, width, height.
    rect: [f32; 4],
}

impl Places {
    /// How many apps are remembered.
    pub const LIMIT: usize = 256;

    /// Where `app_id`'s windows last floated.
    #[must_use]
    pub fn get(&self, app_id: &str) -> Option<Rect> {
        self.places
            .iter()
            .rev()
            .find(|(id, _)| id == app_id)
            .map(|&(_, rect)| rect)
    }

    /// Remember that a window of `app_id` floats at `rect` (an empty app id,
    /// or a rect that is not a real place, is not remembered).
    pub fn remember(&mut self, app_id: &str, rect: Rect) {
        if app_id.is_empty() || !usable(rect) {
            return;
        }
        if let Some(i) = self.places.iter().position(|(id, _)| id == app_id) {
            if self.places[i].1 == rect && i + 1 == self.places.len() {
                return;
            }
            let (id, _) = self.places.remove(i);
            self.places.push((id, rect));
        } else {
            if self.places.len() >= Self::LIMIT {
                self.places.remove(0);
            }
            self.places.push((app_id.to_owned(), rect));
        }
        self.generation = self.generation.wrapping_add(1);
    }

    /// How many apps are remembered.
    #[must_use]
    pub fn len(&self) -> usize {
        self.places.len()
    }

    /// Whether no app is remembered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }

    /// Changes with every change: equal generations, same places.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The places in `source` (a file [`Places::to_toml`] wrote). What
    /// cannot be read is left out: a damaged file is fewer places.
    #[must_use]
    pub fn parse(source: &str) -> Places {
        let Ok(file) = toml::from_str::<File>(source) else {
            return Places::default();
        };
        let mut places = Places::default();
        for raw in file.place {
            let [x, y, w, h] = raw.rect;
            places.remember(&crate::clean_text(&raw.app_id), Rect::new(x, y, w, h));
        }
        places.generation = 0;
        places
    }

    /// The places as TOML, oldest first.
    #[must_use]
    pub fn to_toml(&self) -> String {
        let file = File {
            place: self
                .places
                .iter()
                .map(|(app_id, r)| RawPlace {
                    app_id: app_id.clone(),
                    rect: [r.x, r.y, r.width, r.height],
                })
                .collect(),
        };
        toml::to_string(&file).unwrap_or_default()
    }
}

/// Whether `rect` is a place a window can have: finite, inside the largest
/// size the desk allows, and not empty.
fn usable(rect: Rect) -> bool {
    const MAX: f32 = 65_536.0;
    [rect.x, rect.y]
        .iter()
        .all(|v| v.is_finite() && v.abs() <= MAX)
        && [rect.width, rect.height]
            .iter()
            .all(|v| v.is_finite() && *v > 0.0 && *v <= MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_place_of_an_app_is_kept_and_the_oldest_app_goes_first() {
        let mut p = Places::default();
        p.remember("a", Rect::new(1.0, 2.0, 300.0, 200.0));
        p.remember("b", Rect::new(5.0, 6.0, 400.0, 300.0));
        p.remember("a", Rect::new(9.0, 9.0, 500.0, 400.0));
        assert_eq!(p.get("a"), Some(Rect::new(9.0, 9.0, 500.0, 400.0)));
        assert_eq!(p.len(), 2);
        for i in 0..Places::LIMIT {
            p.remember(&format!("app{i}"), Rect::new(0.0, 0.0, 10.0, 10.0));
        }
        assert_eq!(p.len(), Places::LIMIT);
        assert_eq!(p.get("b"), None);
        assert_eq!(p.get("a"), None);
    }

    #[test]
    fn nothing_unusable_is_remembered_and_the_same_place_is_no_change() {
        let mut p = Places::default();
        p.remember("", Rect::new(0.0, 0.0, 10.0, 10.0));
        p.remember("a", Rect::new(0.0, 0.0, 0.0, 10.0));
        p.remember("a", Rect::new(f32::NAN, 0.0, 10.0, 10.0));
        assert!(p.is_empty());
        p.remember("a", Rect::new(0.0, 0.0, 10.0, 10.0));
        let g = p.generation();
        p.remember("a", Rect::new(0.0, 0.0, 10.0, 10.0));
        assert_eq!(p.generation(), g);
    }

    #[test]
    fn places_survive_a_round_trip_and_a_damaged_file_is_none() {
        let mut p = Places::default();
        p.remember("firefox", Rect::new(10.0, 20.0, 1200.0, 800.0));
        p.remember("quote\"and\\slash", Rect::new(1.0, 2.0, 3.0, 4.0));
        let back = Places::parse(&p.to_toml());
        assert_eq!(back.get("firefox"), p.get("firefox"));
        assert_eq!(back.get("quote\"and\\slash"), p.get("quote\"and\\slash"));
        assert!(Places::parse("not toml [").is_empty());
        assert!(Places::parse("[[place]]\napp_id = 1").is_empty());
    }
}
