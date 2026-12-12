// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the server reports to the Debug mode (A28d), answering
//! [`ToFloor::Inspect`]: the output, the seat, the memory clients hold, the
//! buffers in flight, XWayland, and each window with its shell, client,
//! configure handshake, content and popups. Written on request only, on
//! the server's thread, and bounded by `livspeil_inspect`.

use livspeil_inspect::{Inspect, Inspector, Subject};

use super::*;

/// Bytes as mebibytes.
fn mib(bytes: usize) -> String {
    #[allow(clippy::cast_precision_loss)]
    let mib = bytes as f64 / (1024.0 * 1024.0);
    format!("{mib:.1} MiB")
}

fn shell_kind(shell: &Shell) -> &'static str {
    match shell {
        Shell::Xdg(_) => "xdg toplevel",
        Shell::X11(_) => "X11",
        Shell::Layer(_) => "layer surface",
        Shell::InputMethod(_) => "input-method popup",
        Shell::DndIcon(_) => "drag icon",
    }
}

fn window_ref(window: Option<WindowId>) -> String {
    window.map_or_else(|| "none".to_owned(), |w| format!("window {}", w.0))
}

impl Inspect for ServerState {
    fn inspect(&self, out: &mut Inspector<'_>) {
        out.row(
            "output",
            format!(
                "{}x{} at scale {}{}",
                self.output_size.0,
                self.output_size.1,
                self.scale,
                if self.paused { ", paused" } else { "" }
            ),
        );
        out.section("seat", "", None, |out| {
            out.row("keyboard focus", window_ref(self.desired_keyboard_focus))
                .row(
                    "pointer",
                    format!("{},{}", self.pointer_position.0, self.pointer_position.1),
                )
                .row(
                    "popup grab",
                    if self.popup_grab.is_some() {
                        "held"
                    } else {
                        "none"
                    },
                )
                .row(
                    "pointer constraint",
                    window_ref(self.constraint.as_ref().map(|(w, _)| *w)),
                )
                .row(
                    "drag",
                    if self.dnd_source.is_some() {
                        "in progress"
                    } else {
                        "none"
                    },
                );
        });
        self.inspect_memory(out);
        out.row(
            "XWayland",
            self.xwayland.as_ref().map_or_else(
                || {
                    if self.xwayland_tried {
                        "failed or stopped"
                    } else {
                        "not started"
                    }
                    .to_owned()
                },
                |x| format!("display :{}, client {}", x.display, x.key.0),
            ),
        );
        out.section("windows", self.windows.len(), None, |out| {
            for window in &self.windows {
                window.inspect(out);
            }
        });
    }
}

impl ServerState {
    /// Memory clients hold, by client, and the buffers in flight to Live.
    fn inspect_memory(&self, out: &mut Inspector<'_>) {
        let by_client = |out: &mut Inspector<'_>, map: &HashMap<ClientKey, usize>| {
            let mut clients: Vec<_> = map.iter().filter(|(_, b)| **b > 0).collect();
            clients.sort_unstable_by_key(|(c, _)| c.0);
            for (client, bytes) in clients {
                out.row_about(
                    &format!("client {}", client.0),
                    mib(*bytes),
                    Subject::Client(client.0),
                );
            }
        };
        out.section("shared memory held", mib(self.shm.total), None, |out| {
            by_client(out, &self.shm.by_client);
        });
        out.section("GPU memory held", mib(self.gpu_budget.total), None, |out| {
            by_client(out, &self.gpu_budget.by_client);
        });
        out.section("in flight", "", None, |out| {
            out.row("pictures lent to Live", self.lent_pictures.len())
                .row("GPU buffers known", self.gpu.len())
                .row("GPU buffers sent", self.gpu_sent.len())
                .row("explicit-sync waits", self.waits.len())
                .row(
                    "windows with a frame pending",
                    self.pending_surface_frames.len(),
                );
        });
    }
}

impl Window {
    fn inspect(&self, out: &mut Inspector<'_>) {
        let label = format!("window {}", self.id.0);
        out.section(
            &label,
            shell_kind(&self.shell),
            Some(Subject::Window(self.id.0)),
            |out| {
                out.row_about("client", self.client.0, Subject::Client(self.client.0))
                    .row("mapped", self.mapped)
                    .row(
                        "geometry offset",
                        format!("{},{}", self.offset.0, self.offset.1),
                    );
                if matches!(self.shell, Shell::X11(_)) || self.overlay {
                    out.row(
                        "position",
                        format!("{},{}", self.position.0, self.position.1),
                    );
                }
                if self.overlay {
                    out.row("overlay", true);
                }
                if let Some(layer) = &self.layer {
                    out.row(
                        "layer",
                        format!(
                            "{:?} \"{}\"{}",
                            layer.layer,
                            layer.namespace,
                            if layer.active { "" } else { ", inactive" }
                        ),
                    );
                }
                self.inspect_configure(out);
                inspect_content(out, "root content", &self.content, None);
                let mut children: Vec<_> = self.child_content.iter().collect();
                children.sort_unstable_by_key(|(id, _)| id.0);
                for (id, part) in children {
                    inspect_content(
                        out,
                        &format!("part {}", id.0),
                        part,
                        Some(Subject::Part {
                            window: self.id.0,
                            part: id.0,
                        }),
                    );
                }
                if !self.popups.is_empty() {
                    out.section("popups", self.popups.len(), None, |out| {
                        for (i, popup) in self.popups.iter().enumerate() {
                            out.row(
                                &format!("popup {i}"),
                                format!(
                                    "at {},{} ({},{} from its parent), {}x{}{}",
                                    popup.offset.0,
                                    popup.offset.1,
                                    popup.relative.0,
                                    popup.relative.1,
                                    popup.size.0,
                                    popup.size.1,
                                    match (popup.committed, popup.mapped) {
                                        (_, true) => "",
                                        (true, false) => ", no buffer yet",
                                        (false, false) => ", not committed",
                                    }
                                ),
                            );
                        }
                    });
                }
            },
        );
    }

    /// The configure handshake: what was sent and whether the client
    /// answered.
    fn inspect_configure(&self, out: &mut Inspector<'_>) {
        let sent = self
            .sent_size
            .map_or_else(|| "none".to_owned(), |(w, h)| format!("{w}x{h}"));
        let pending = self.configured.map_or_else(
            || "answered".to_owned(),
            |(serial, at)| {
                format!(
                    "serial {} unanswered for {} ms",
                    u32::from(serial),
                    at.elapsed().as_millis()
                )
            },
        );
        let mut flags = Vec::new();
        if self.waiting {
            flags.push("a newer state waits");
        }
        if self.timer {
            flags.push("late timer armed");
        }
        if self.force {
            flags.push("next is forced");
        }
        let value = if flags.is_empty() {
            pending
        } else {
            format!("{pending}; {}", flags.join(", "))
        };
        out.section("configure", value, None, |out| {
            out.row("size sent", sent).row(
                "last acked",
                self.acked
                    .map_or_else(|| "none".to_owned(), |s| u32::from(s).to_string()),
            );
        });
    }
}

/// One surface's content ledger: the generation, and what the server holds
/// or lent.
fn inspect_content(
    out: &mut Inspector<'_>,
    label: &str,
    part: &PartState,
    subject: Option<Subject>,
) {
    let mut held = Vec::new();
    if part.picture.is_some() {
        held.push("a picture".to_owned());
    }
    if let Some(lent) = part.lent {
        held.push(format!("picture {lent} lent"));
    }
    if part.held.is_some() {
        held.push("a client buffer".to_owned());
    }
    if let Some((_, commit)) = &part.gpu {
        // The commit's number, not the buffer's (A48: read as the buffer's).
        held.push(format!(
            "a GPU buffer at commit {commit}{}",
            if part.gpu_unsent { " (not sent)" } else { "" }
        ));
    }
    let value = format!(
        "generation {}, at {},{}{}{}",
        part.generation,
        part.offset.0,
        part.offset.1,
        if held.is_empty() { "" } else { ", holds " },
        held.join(", ")
    );
    match subject {
        Some(subject) => out.row_about(label, value, subject),
        None => out.row(label, value),
    };
}
