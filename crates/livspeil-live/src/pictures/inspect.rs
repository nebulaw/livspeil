// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the pictures report to the Debug mode (A28c): each window's content
//! as Live last received and composed it (generation, size, single surface
//! or tree, the frame waiting to be drawn, each composed part's place,
//! layout and source, the GPU buffer shown directly), then the counters.
//!
//! The renderer owns the composed state and answers at the start of its
//! next frame when the Debug mode asks ([`PicturesReport`]): one flag read
//! per frame, nothing kept for the mode otherwise.

use std::cell::RefCell;
use std::rc::Rc;

use livspeil_floor::server::{SurfaceContent, SurfaceFrame, SurfaceLayout};
use livspeil_inspect::{Inspect, Inspector, Subject};

use super::{CachedPart, ComposedPart, PartLayout, Pictures, Store, WindowId};

/// The Debug mode's handle on the pictures: asking it requests a new
/// answer from the renderer and shows the latest one.
#[derive(Debug, Clone)]
pub struct PicturesReport(Rc<RefCell<Store>>);

impl PicturesReport {
    /// A report on the pictures of `store`.
    #[must_use]
    pub fn new(store: Rc<RefCell<Store>>) -> Self {
        PicturesReport(store)
    }
}

impl Inspect for PicturesReport {
    fn inspect(&self, out: &mut Inspector<'_>) {
        let mut store = self.0.borrow_mut();
        store.inspect_wanted = true;
        out.include(&store.inspect_latest);
    }
}

impl Inspect for Pictures {
    fn inspect(&self, out: &mut Inspector<'_>) {
        let store = self.store.borrow();
        windows(&store, Some(self), out);
        counters(&store, out);
    }
}

/// Bytes as mebibytes.
fn mib(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let mib = bytes as f64 / (1024.0 * 1024.0);
    format!("{mib:.1} MiB")
}

/// Each window the store knows, with what the renderer composed of it.
fn windows(this: &Store, renderer: Option<&Pictures>, out: &mut Inspector<'_>) {
    {
        let mut windows: Vec<_> = this.known.iter().copied().collect();
        windows.sort_unstable_by_key(|w| w.0);
        for window in windows {
            let subject = this
                .surfaces
                .get(&window)
                .map(|s| Subject::Window(s.bits()));
            let value = this
                .surfaces
                .get(&window)
                .map_or_else(|| "no desktop surface".to_owned(), ToString::to_string);
            out.section(&format!("window {}", window.0), value, subject, |out| {
                if let Some(generation) = this.generations.get(&window) {
                    out.row("generation", generation);
                }
                if let Some((w, h)) = this.sizes.get(&window) {
                    out.row("logical size", format!("{w}x{h}"));
                }
                out.row(
                    "content",
                    if this.tree_windows.contains(&window) {
                        "surface tree"
                    } else {
                        "single surface"
                    },
                );
                if let Some((buffer, commit)) = this.showing.get(&window) {
                    out.row(
                        "shown directly",
                        format!("buffer {buffer}, commit {commit}"),
                    );
                }
                match this.frames.get(&window) {
                    Some(frame) => waiting(window.0, frame, out),
                    None => {
                        out.row("waiting frame", "none");
                    }
                }
                if let Some(composed) = renderer.and_then(|r| r.composed.get(&window)) {
                    composed_parts(window, composed, renderer, out);
                } else if let Some(layouts) = this.frame_layouts.get(&window) {
                    let mut parts: Vec<_> = layouts.iter().collect();
                    parts.sort_unstable_by_key(|(id, _)| id.0);
                    out.section("parts", parts.len(), None, |out| {
                        for (id, layout) in parts {
                            let kept = this
                                .frame_parts
                                .get(&window)
                                .and_then(|kept| kept.get(id))
                                .map(|p| format!(", kept picture {}x{}", p.width, p.height))
                                .unwrap_or_default();
                            out.row_about(
                                &format!("part {}", id.0),
                                format!("{}{kept}", place(layout)),
                                Subject::Part {
                                    window: window.0,
                                    part: id.0,
                                },
                            );
                        }
                    });
                }
            });
        }
    }
}

/// The store's counters.
fn counters(store: &Store, out: &mut Inspector<'_>) {
    let c = &store.counts;
    out.section("counters", "", None, |out| {
        out.row("shared-memory pictures", c.pictures)
            .row("GPU buffers", c.gpu_buffers)
            .row("GPU compositions", c.gpu_compositions)
            .row("CPU compositions", c.shm_compositions)
            .row("composition failures", c.composition_failures)
            .row(
                "withheld (crop, size, import)",
                format!(
                    "{}, {}, {}",
                    c.withheld.crop, c.withheld.size, c.withheld.import
                ),
            )
            .row("refused", c.refused)
            .row("resident textures", mib(c.resident_texture_bytes))
            .row("peak resident textures", mib(c.peak_resident_texture_bytes));
    });
}

/// The parts of the window's last composition: place, layout and the
/// source the renderer keeps for each.
fn composed_parts(
    window: WindowId,
    composed: &[ComposedPart],
    renderer: Option<&Pictures>,
    out: &mut Inspector<'_>,
) {
    out.section("composed parts", composed.len(), None, |out| {
        for part in composed {
            let source = renderer
                .and_then(|r| r.cached_parts.get(&(window, part.id)))
                .map_or("no source kept", |cached| match cached {
                    CachedPart::Shm { .. } => "shared-memory texture",
                    CachedPart::Dmabuf { .. } => "GPU buffer",
                    CachedPart::Snapshot { .. } => "GPU snapshot",
                });
            out.row_about(
                &format!("part {}", part.id.0),
                format!(
                    "at {},{}, {}, {source}",
                    part.offset.0,
                    part.offset.1,
                    layout(part.layout)
                ),
                Subject::Part {
                    window: window.0,
                    part: part.id.0,
                },
            );
        }
    });
}

fn layout(l: SurfaceLayout) -> String {
    format!(
        "crop {},{} {}x{}, logical {}x{}{}",
        l.crop.x,
        l.crop.y,
        l.crop.width,
        l.crop.height,
        l.logical.0,
        l.logical.1,
        if l.opaque { ", opaque" } else { "" }
    )
}

fn place(layout: &PartLayout) -> String {
    format!(
        "at {},{} {}x{}{}",
        layout.x,
        layout.y,
        layout.width,
        layout.height,
        if layout.opaque { ", opaque" } else { "" }
    )
}

/// The frame waiting to be drawn: its generation and each part's content.
fn waiting(window: u64, frame: &SurfaceFrame, out: &mut Inspector<'_>) {
    out.section(
        "waiting frame",
        format!(
            "generation {}, {} parts",
            frame.generation,
            frame.parts.len()
        ),
        None,
        |out| {
            for part in &frame.parts {
                let content = match &part.content {
                    SurfaceContent::Keep => "kept".to_owned(),
                    SurfaceContent::Picture(p) => format!("picture {}x{}", p.width, p.height),
                    SurfaceContent::Buffer(b) => format!("GPU buffer {}x{}", b.size.0, b.size.1),
                };
                let l = &part.layout;
                out.row_about(
                    &format!("part {}", part.id.0),
                    format!(
                        "{content} at {},{}, crop {},{} {}x{}, logical {}x{}{}",
                        part.offset.0,
                        part.offset.1,
                        l.crop.x,
                        l.crop.y,
                        l.crop.width,
                        l.crop.height,
                        l.logical.0,
                        l.logical.1,
                        if l.opaque { ", opaque" } else { "" }
                    ),
                    Subject::Part {
                        window,
                        part: part.id.0,
                    },
                );
            }
        },
    );
}
