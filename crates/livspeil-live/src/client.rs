// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Clients: programs that show windows on the desktop.
//!
//! A client never sees the desktop. It is told what happened to its own
//! windows ([`ClientEvent`]) and answers with requests put in an
//! [`Outbox`], which the desktop's policy checks. Clients here run in
//! process; the boundary is messages so that one can move out of process
//! without changing the desktop.

use livspeil_desk::{Request, Size, SurfaceId};
use livspeil_ui_core::{Element, div};
use livspeil_ui_theme::Theme;

/// What a client is told about its own windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientEvent {
    /// A window it asked for is open.
    Opened(SurfaceId),
    /// The person wants this window closed.
    CloseRequested(SurfaceId),
    /// This window is gone.
    Closed(SurfaceId),
}

/// The requests a client sends back.
#[derive(Debug, Default)]
pub struct Outbox(Vec<Request>);

impl Outbox {
    /// Send `request` to the desktop.
    pub fn send(&mut self, request: Request) {
        self.0.push(request);
    }

    pub(crate) fn take(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.0)
    }
}

/// A program on the desktop.
pub trait Client {
    /// It was connected: open its first windows here.
    fn start(&mut self, out: &mut Outbox);

    /// Something happened to one of its windows.
    fn event(&mut self, event: ClientEvent, out: &mut Outbox);

    /// What it shows inside the window `surface`, below the frame.
    fn content(&mut self, surface: SurfaceId, theme: &Theme) -> Element;
}

/// A client with one empty window, which closes when asked.
#[derive(Debug)]
pub struct Blank {
    title: String,
}

impl Blank {
    /// A blank window titled `title`.
    pub fn new(title: impl Into<String>) -> Self {
        Blank {
            title: title.into(),
        }
    }
}

impl Client for Blank {
    fn start(&mut self, out: &mut Outbox) {
        out.send(Request::OpenWindow {
            title: self.title.clone(),
            app_id: "livspeil.blank".to_owned(),
            size: Size::new(720.0, 460.0),
        });
    }

    fn event(&mut self, event: ClientEvent, out: &mut Outbox) {
        if let ClientEvent::CloseRequested(surface) = event {
            out.send(Request::Destroy(surface));
        }
    }

    fn content(&mut self, _surface: SurfaceId, _theme: &Theme) -> Element {
        div().w_full().h_full()
    }
}
