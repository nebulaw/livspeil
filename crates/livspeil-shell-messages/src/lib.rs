// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What Livspeil's core and its shell tell each other (D121, `specs/desk.md`
//! section 5a). The core owns the desktop; the shell (menubar, dock,
//! launcher) keeps a copy it can always rebuild, and asks for changes.
//!
//! - [`Told`]: core to shell. A [`State`] at the start, then numbered
//!   [`Change`]s, and an answer to each [`Ask`].
//! - [`channel`]: the two ends. [`CoreEnd::tell`] leaves out what the shell
//!   knows already; [`ShellEnd::poll`] keeps the shell's copy.
//!
//! Rules it keeps:
//! - A change carries a whole value, never a difference, so one that is told
//!   twice does no harm.
//! - An answer comes after the changes it caused: who reads "done" sees them.
//! - Both queues are bounded. A shell that falls behind is told the whole
//!   state in the place of what it missed; one that misses a number asks for
//!   it. No answer is lost.
//! - Facts and requests only: no pictures, no pointer, nothing per frame.
//!
//! Both ends are in one process now. Splitting it (D112) replaces the queues,
//! not the messages, which are all made of values that serialise.

#![forbid(unsafe_code)]

mod channel;
mod message;
mod state;
mod window_menu;

pub use channel::{ASKS, CoreEnd, Heard, ShellEnd, TOLD, channel};
pub use message::{Ask, AskId, Change, Refusal, Told, WindowAsk};
pub use state::{Edge, Screen, State, Window, WindowPlace, Workspace};
pub use window_menu::{Action, Entry, arrange_entries, window_entries};
