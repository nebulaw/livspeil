// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The bounded event queue and what the owner receives from it.

use std::collections::VecDeque;

use crate::{Event, MAX_EVENTS};

/// What [`crate::Tree::take_events`] hands back.
///
/// The queue is bounded; when it overflows the oldest events are dropped and
/// counted. A consumer that mirrors the scene from events (releasing content
/// on [`Event::Removed`], for one) must treat `dropped > 0` as "my mirror may
/// be stale" and resynchronise from [`crate::Tree::flatten`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Events {
    /// The queued events, oldest first.
    pub events: Vec<Event>,
    /// How many events were dropped since the previous take.
    pub dropped: u64,
}

impl Events {
    /// Whether nothing happened and nothing was lost.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.events.is_empty() && self.dropped == 0
    }

    /// Whether the consumer must resynchronise from the tree.
    #[must_use]
    pub const fn needs_resync(&self) -> bool {
        self.dropped > 0
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct EventQueue {
    queue: VecDeque<Event>,
    dropped: u64,
}

impl EventQueue {
    pub(crate) fn push(&mut self, event: Event) {
        if self.queue.len() >= MAX_EVENTS {
            self.queue.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.queue.push_back(event);
    }

    pub(crate) fn take(&mut self) -> Events {
        Events {
            events: self.queue.drain(..).collect(),
            dropped: std::mem::take(&mut self.dropped),
        }
    }
}
