// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a part of Livspeil reports about itself to the Debug mode (A28).
//!
//! Each owner of state (the Floor for protocol objects, Live for pictures
//! and the scene, Desk for policy) implements [`Inspect`] and writes an
//! [`Inspection`]: a tree of rows, each a label, a value and optionally the
//! [`Subject`] it is about, so the Debug mode can outline that subject on
//! the shrunk desktop. An inspection is made on request, never kept up to
//! date in the background, and is bounded: at most [`MAX_ROWS`] rows,
//! [`MAX_DEPTH`] levels and [`MAX_TEXT`] characters per text, with control
//! characters escaped (titles and app ids come from clients). It owns its
//! strings, so it can cross a thread (the Floor answers from its own).
//!
//! Headless and dependency-free, so the kernel, the Floor and the UI can
//! all use it.

use std::fmt::{self, Display, Write as _};

/// Rows an inspection keeps; the rest are counted as cut.
pub const MAX_ROWS: usize = 2048;
/// Levels of nesting kept; deeper rows are cut.
pub const MAX_DEPTH: u8 = 8;
/// Characters kept of a label or value.
pub const MAX_TEXT: usize = 200;

/// What a row is about, so the Debug mode can select and outline it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Subject {
    /// A desk surface (a window as Desk lays it out, Live's own or a
    /// client's), by its handle's bits.
    Surface(u64),
    /// A client's window as the Floor knows it, by its Floor window id.
    Window(u64),
    /// One part of a window's surface tree (the root, a subsurface or a
    /// popup), by the window and the part.
    Part {
        /// The window.
        window: u64,
        /// The part.
        part: u64,
    },
    /// A client (a program connected to the desktop).
    Client(u64),
    /// A workspace.
    Workspace(u64),
}

/// One line of an inspection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// How deep it is (0: top level).
    pub depth: u8,
    /// What it is.
    pub label: String,
    /// Its value now (empty for a heading).
    pub value: String,
    /// What it is about, if anything selectable.
    pub subject: Option<Subject>,
}

/// A bounded tree of rows, in reading order (a row's children follow it
/// with a greater depth).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inspection {
    rows: Vec<Row>,
    cut: usize,
}

impl Inspection {
    /// An inspection of whatever `of` reports.
    #[must_use]
    pub fn of(of: &(impl Inspect + ?Sized)) -> Self {
        let mut inspection = Inspection::default();
        of.inspect(&mut Inspector::new(&mut inspection));
        inspection
    }

    /// The rows kept.
    #[must_use]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// How many rows were cut by the bounds.
    #[must_use]
    pub fn cut(&self) -> usize {
        self.cut
    }

    /// Whether nothing was reported.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The rows about `subject`, with their descendants.
    pub fn about(&self, subject: Subject) -> impl Iterator<Item = &Row> {
        let mut inside: Option<u8> = None;
        self.rows.iter().filter(move |row| {
            if let Some(depth) = inside {
                if row.depth > depth {
                    return true;
                }
                inside = None;
            }
            if row.subject == Some(subject) {
                inside = Some(row.depth);
                return true;
            }
            false
        })
    }
}

/// Something that can report about itself.
pub trait Inspect {
    /// Write what it knows now into `out`.
    fn inspect(&self, out: &mut Inspector<'_>);
}

/// Writes rows into an [`Inspection`] at one depth, within the bounds.
#[derive(Debug)]
pub struct Inspector<'a> {
    out: &'a mut Inspection,
    depth: u8,
}

impl<'a> Inspector<'a> {
    /// An inspector writing top-level rows into `out`.
    pub fn new(out: &'a mut Inspection) -> Self {
        Inspector { out, depth: 0 }
    }

    /// A row: `label` and its `value`.
    pub fn row(&mut self, label: &str, value: impl Display) -> &mut Self {
        self.push(label, &value, None);
        self
    }

    /// A row about `subject`.
    pub fn row_about(&mut self, label: &str, value: impl Display, subject: Subject) -> &mut Self {
        self.push(label, &value, Some(subject));
        self
    }

    /// A row with rows of its own, written by `children` one level deeper.
    pub fn section(
        &mut self,
        label: &str,
        value: impl Display,
        subject: Option<Subject>,
        children: impl FnOnce(&mut Inspector<'_>),
    ) -> &mut Self {
        if self.push(label, &value, subject) {
            if self.depth + 1 >= MAX_DEPTH {
                // Too deep: its rows are cut, and counted.
                let mut ignored = Inspection::default();
                children(&mut Inspector::new(&mut ignored));
                self.out.cut += ignored.rows.len() + ignored.cut;
            } else {
                let mut inner = Inspector {
                    out: self.out,
                    depth: self.depth + 1,
                };
                children(&mut inner);
            }
        }
        self
    }

    /// The rows of `other`, one level below this inspector's rows (an
    /// answer made elsewhere, such as on another thread, shown here).
    pub fn include(&mut self, other: &Inspection) -> &mut Self {
        for row in &other.rows {
            let depth = self.depth.saturating_add(row.depth);
            if depth >= MAX_DEPTH || self.out.rows.len() >= MAX_ROWS {
                self.out.cut += 1;
                continue;
            }
            self.out.rows.push(Row {
                depth,
                ..row.clone()
            });
        }
        self.out.cut += other.cut;
        self
    }

    /// Add one row; false when the bound cut it.
    fn push(&mut self, label: &str, value: &dyn Display, subject: Option<Subject>) -> bool {
        if self.out.rows.len() >= MAX_ROWS {
            self.out.cut += 1;
            return false;
        }
        self.out.rows.push(Row {
            depth: self.depth,
            label: bounded(label),
            value: bounded(value),
            subject,
        });
        true
    }
}

/// `text` within [`MAX_TEXT`] characters, control characters escaped.
fn bounded(text: &(impl Display + ?Sized)) -> String {
    let mut out = Bounded {
        text: String::new(),
        chars: 0,
        full: false,
    };
    // Bounded's writer never fails; a Display that fails leaves what it wrote.
    let _ = write!(out, "{text}");
    out.text
}

/// A writer that keeps [`MAX_TEXT`] characters and escapes control ones.
struct Bounded {
    text: String,
    chars: usize,
    full: bool,
}

impl fmt::Write for Bounded {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for c in s.chars() {
            if self.full {
                break;
            }
            if self.chars + 1 >= MAX_TEXT {
                self.text.push('…');
                self.full = true;
                break;
            }
            if c.is_control() {
                for e in c.escape_default() {
                    self.text.push(e);
                }
            } else {
                self.text.push(c);
            }
            self.chars += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tree(usize, u8);

    impl Inspect for Tree {
        fn inspect(&self, out: &mut Inspector<'_>) {
            fn level(out: &mut Inspector<'_>, left: u8, width: usize) {
                for i in 0..width {
                    if left == 0 {
                        out.row("leaf", i);
                    } else {
                        out.section("node", i, None, |out| level(out, left - 1, width));
                    }
                }
            }
            level(out, self.1, self.0);
        }
    }

    #[test]
    fn rows_keep_their_order_and_depth() {
        let inspection = Inspection::of(&Tree(2, 1));
        let shape: Vec<(u8, &str)> = inspection
            .rows()
            .iter()
            .map(|r| (r.depth, r.label.as_str()))
            .collect();
        assert_eq!(
            shape,
            [
                (0, "node"),
                (1, "leaf"),
                (1, "leaf"),
                (0, "node"),
                (1, "leaf"),
                (1, "leaf")
            ]
        );
        assert_eq!(inspection.cut(), 0);
    }

    #[test]
    fn too_many_rows_are_cut_and_counted() {
        // 4 + 16 + 64 + 256 + 1024 + 4096 rows asked for.
        let inspection = Inspection::of(&Tree(4, 5));
        assert_eq!(inspection.rows().len(), MAX_ROWS);
        assert!(inspection.cut() > 0);
    }

    #[test]
    fn too_deep_is_cut_and_counted() {
        let inspection = Inspection::of(&Tree(1, 20));
        assert!(inspection.rows().iter().all(|r| r.depth < MAX_DEPTH));
        assert!(inspection.cut() > 0);
    }

    #[test]
    fn client_text_is_bounded_and_escaped() {
        struct Title(String);
        impl Inspect for Title {
            fn inspect(&self, out: &mut Inspector<'_>) {
                out.row("title", &self.0);
            }
        }
        let inspection = Inspection::of(&Title("a\nb\u{1b}[31m".to_owned()));
        assert_eq!(inspection.rows()[0].value, "a\\nb\\u{1b}[31m");
        let inspection = Inspection::of(&Title("x".repeat(10_000)));
        assert_eq!(inspection.rows()[0].value.chars().count(), MAX_TEXT);
    }

    #[test]
    fn rows_about_a_subject_come_with_their_children() {
        struct Two;
        impl Inspect for Two {
            fn inspect(&self, out: &mut Inspector<'_>) {
                for w in [1, 2] {
                    out.section("window", w, Some(Subject::Window(w)), |out| {
                        out.row("size", "10x10");
                    });
                }
            }
        }
        let inspection = Inspection::of(&Two);
        let about: Vec<&str> = inspection
            .about(Subject::Window(2))
            .map(|r| r.label.as_str())
            .collect();
        assert_eq!(about, ["window", "size"]);
    }

    #[test]
    fn an_included_answer_sits_one_level_down_within_the_bounds() {
        let answer = Inspection::of(&Tree(2, 1));
        struct Host<'a>(&'a Inspection);
        impl Inspect for Host<'_> {
            fn inspect(&self, out: &mut Inspector<'_>) {
                out.section("pictures", "", None, |out| {
                    out.include(self.0);
                });
            }
        }
        let shown = Inspection::of(&Host(&answer));
        let depths: Vec<u8> = shown.rows().iter().map(|r| r.depth).collect();
        assert_eq!(depths, [0, 1, 2, 2, 1, 2, 2]);
        let big = Inspection::of(&Tree(4, 5));
        let shown = Inspection::of(&Host(&big));
        assert_eq!(shown.rows().len(), MAX_ROWS);
        assert!(shown.cut() >= big.cut());
    }
}
