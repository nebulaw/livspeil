// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Buffers there is no room for (A77, A93, D114): a GPU buffer, or a
//! shared-memory one whose picture does not fit.
//!
//! The newest buffer refused on a surface waits with the surface's content
//! ([`PartState`]), which goes on showing what it had. It is charged to
//! nobody and Live does not know it; it goes back to its client when the
//! surface commits another, shows nothing more or goes, and is forgotten
//! when the client destroys it (a GPU buffer; a shared-memory one may be
//! destroyed once committed). When its budget has room again it is shown
//! without a new commit: an app that drew once and waits draws no more by
//! itself.
//!
//! Live is told of refusals once, when they begin ([`Episodes`]), and of a
//! window that cannot open for want of room once too, if it was not told
//! then ([`ServerState::tell_of_closed_windows`]).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::budget::NoRoom;
use super::*;

/// How long a limit must go without a refused or waiting buffer before the
/// next refusal at it is told again.
const QUIET: Duration = Duration::from_secs(10);

/// The least time between two messages to Live, whoever is refused. Each
/// connection is an app of its own, so a client that opens one after
/// another would begin an episode with each. Live's notices replace one
/// another, so closer ones could not be read anyway.
const BETWEEN_MESSAGES: Duration = Duration::from_secs(10);

/// The limit a buffer was refused at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Full {
    memory: AppMemory,
    /// Whose own share is full; `None`: the total, the same for every app.
    share_of: Option<Payer>,
}

impl Full {
    /// The limit of `memory` a buffer of `payer` was refused at, by `why`.
    fn of(memory: AppMemory, payer: Payer, why: NoRoom) -> Self {
        Self {
            memory,
            share_of: match why {
                NoRoom::Payer => Some(payer),
                NoRoom::Total => None,
            },
        }
    }
}

/// The memory showing `buffer` takes: its own on the GPU, or that of the
/// picture read from it.
fn memory_of(buffer: &WlBuffer) -> AppMemory {
    if get_dmabuf(buffer).is_ok() {
        AppMemory::Graphics
    } else {
        AppMemory::Shared
    }
}

/// How many buffers wait: each [`Waiting`] holds a share of it.
#[derive(Debug, Default)]
pub(super) struct WaitingCount(Rc<()>);

impl WaitingCount {
    pub(super) fn get(&self) -> usize {
        Rc::strong_count(&self.0) - 1
    }
}

/// A buffer waiting for room, and the surface it was committed on.
#[derive(Debug)]
pub(super) struct Waiting {
    surface: WlSurface,
    unsent: Unsent,
    full: Full,
    since: Instant,
    /// Its share of [`WaitingCount`].
    _counted: Rc<()>,
}

impl Waiting {
    /// The commit, to give back ([`ServerState::give_back_unsent`]).
    pub(super) fn into_unsent(self) -> Unsent {
        self.unsent
    }

    pub(super) fn is_of(&self, buffer: &WlBuffer) -> bool {
        self.unsent.buffer.id() == buffer.id()
    }
}

/// Whether an episode last refused at `at` goes on at `now` by itself.
fn is_recent(at: Instant, now: Instant) -> bool {
    now.saturating_duration_since(at) < QUIET
}

/// The refusals going on: one at the same limit, however often, is one
/// episode, told when it begins.
#[derive(Debug, Default)]
pub(super) struct Episodes {
    /// By limit, when each was last refused.
    last: HashMap<Full, Instant>,
    /// When one was last told.
    told: Option<Instant>,
}

impl Episodes {
    /// A buffer is refused at `full` at `now`: whether to tell it, as it
    /// begins an episode and the last message is long enough ago. Too soon
    /// after one, nothing begins, so a later refusal is told, or the window
    /// is once it may be ([`Episodes::told_late`]). `waiting`
    /// gives the limits buffers wait for, whose episodes go on however long
    /// ago the refusal was; it is asked only when an episode may begin.
    fn refused(
        &mut self,
        full: Full,
        now: Instant,
        waiting: impl FnOnce() -> HashSet<Full>,
    ) -> bool {
        if let Some(at) = self.last.get_mut(&full)
            && is_recent(*at, now)
        {
            *at = now;
            return false;
        }
        if !self.may_tell(now) {
            return false;
        }
        let begins = self.go_on(full, now, &waiting());
        if begins {
            self.told = Some(now);
        }
        begins
    }

    /// Whether the last message is long enough ago for another at `now`.
    fn may_tell(&self, now: Instant) -> bool {
        self.told
            .is_none_or(|at| now.saturating_duration_since(at) >= BETWEEN_MESSAGES)
    }

    /// A buffer that waits for `full` is told at `now`, after the refusal.
    fn told_late(&mut self, full: Full, now: Instant, waiting: &HashSet<Full>) {
        self.go_on(full, now, waiting);
        self.told = Some(now);
    }

    /// The episode of `full` goes on at `now`, and those that are over are
    /// forgotten. Returns whether it begins.
    fn go_on(&mut self, full: Full, now: Instant, waiting: &HashSet<Full>) -> bool {
        self.last
            .retain(|full, at| is_recent(*at, now) || waiting.contains(full));
        self.last.insert(full, now).is_none()
    }

    /// A buffer stopped waiting for `full` at `now`: the episode ends only
    /// [`QUIET`] from then.
    fn stopped_waiting(&mut self, full: Full, now: Instant) {
        if let Some(at) = self.last.get_mut(&full) {
            *at = now;
        }
    }
}

impl ServerState {
    /// `buffer`, committed on `surface` (`part` of window `index`), has no
    /// room in the budget: it waits for it, and Live is told if the
    /// refusals begin.
    pub(super) fn wait_for_room(
        &mut self,
        index: usize,
        part: PartOf,
        surface: &WlSurface,
        unsent: Unsent,
        why: NoRoom,
    ) {
        let payer = self.payer(index);
        let full = Full::of(memory_of(&unsent.buffer), payer, why);
        // Asked before the buffer waits, which would make every episode old.
        let mut episodes = std::mem::take(&mut self.refusals);
        let now = Instant::now();
        let tell = episodes.refused(full, now, || self.waited_for());
        self.refusals = episodes;
        if tell {
            self.tell_no_room(index, full);
        } else {
            let window = self.windows[index].id.0;
            tracing::debug!(?payer, window, ?why, memory = ?full.memory, "floor: a buffer waits for room");
        }
        let waiting = Waiting {
            surface: surface.clone(),
            unsent,
            full,
            since: now,
            _counted: self.waiting.0.clone(),
        };
        let Some(content) = self.part_state_mut(index, part) else {
            self.drop_unsent(Some(waiting.into_unsent()), None);
            return;
        };
        // The next picture is read whole: its damage is not to the one kept.
        content.whole = true;
        let older = content.waiting.replace(waiting).map(Waiting::into_unsent);
        let older = older.into_iter().chain(content.take_held());
        self.give_back_unsent(older);
        // An open window's app is still told when to draw, with a frame that
        // keeps what it shows: its next buffer may be one that fits.
        let window = &self.windows[index];
        if window.mapped {
            self.pending_surface_frames.insert(window.id);
        }
    }

    /// Surface `part` of window `index` committed `assignment`: what waited
    /// for room on it is out of date and goes back to its client.
    pub(super) fn supersede_waiting(
        &mut self,
        index: usize,
        part: PartOf,
        assignment: &BufferAssignment,
    ) {
        let Some(older) = self
            .part_state_mut(index, part)
            .and_then(|content| content.waiting.take())
        else {
            return;
        };
        self.refusals.stopped_waiting(older.full, Instant::now());
        let kept = match assignment {
            BufferAssignment::NewBuffer(buffer) => Some(buffer),
            BufferAssignment::Removed => None,
        };
        self.drop_unsent(Some(older.into_unsent()), kept);
    }

    /// The client destroyed `buffer`: it waits for room nowhere, so nothing
    /// of it is kept.
    pub(super) fn forget_waiting(&mut self, buffer: &WlBuffer) {
        if self.waiting.get() == 0 {
            return;
        }
        for window in &mut self.windows {
            for content in window.parts_mut() {
                content.waiting.take_if(|waiting| waiting.is_of(buffer));
            }
        }
    }

    /// Show the buffers that waited for room, if any came free since the
    /// last call: the oldest window's first, its root before its children,
    /// each that fits. Returns whether one was shown.
    pub(super) fn show_what_fits(&mut self) -> bool {
        let freed = self.gpu_budget.take_freed() | self.shm.take_freed();
        if !freed || self.waiting.get() == 0 {
            return false;
        }
        let mut parts: Vec<(WindowId, PartOf)> = Vec::new();
        for window in &self.windows {
            let children = window.child_content.iter();
            let children = children.map(|(&part, content)| (PartOf::Child(part), content));
            parts.extend(
                std::iter::once((PartOf::Root, &window.content))
                    .chain(children)
                    .filter(|(_, content)| content.waiting.is_some())
                    .map(|(part, _)| (window.id, part)),
            );
        }
        // Windows are numbered as they are made, and a root sorts first.
        parts.sort_unstable();
        let mut shown = false;
        for (window, part) in parts {
            if let Some(index) = self.windows.iter().position(|w| w.id == window) {
                shown |= self.show_if_it_fits(index, part);
            }
        }
        shown
    }

    /// Show the buffer waiting on surface `part` of window `index` if the
    /// budget has room for it. Returns whether it has.
    fn show_if_it_fits(&mut self, index: usize, part: PartOf) -> bool {
        let Some(waiting) = self
            .part_state_mut(index, part)
            .and_then(|content| content.waiting.take())
        else {
            return false;
        };
        let buffer = &waiting.unsent.buffer;
        let fits = match waiting.full.memory {
            AppMemory::Graphics => self.has_room_for_gpu(buffer, self.payer(index)),
            AppMemory::Shared => self.has_room_for_picture(index, part, &waiting.surface, buffer),
        };
        if !fits {
            if let Some(content) = self.part_state_mut(index, part) {
                content.waiting = Some(waiting);
            }
            return false;
        }
        self.refusals.stopped_waiting(waiting.full, Instant::now());
        let (surface, memory) = (waiting.surface.clone(), waiting.full.memory);
        let Unsent { buffer, release } = waiting.into_unsent();
        match (memory, part) {
            // Read whole, as nothing was read of it.
            (AppMemory::Shared, _) => {
                self.show_shared(index, part, &surface, buffer, Area::EMPTY);
            }
            (AppMemory::Graphics, PartOf::Root) => {
                self.show_root_gpu(index, &surface, buffer, release);
            }
            (AppMemory::Graphics, PartOf::Child(part)) => {
                self.keep_child_gpu(index, part, &surface, buffer, release);
            }
        }
        if let PartOf::Child(_) = part {
            let window = self.windows[index].id;
            self.pending_surface_frames.insert(window);
        }
        true
    }

    /// Every buffer that waits for room.
    fn all_waiting(&self) -> impl Iterator<Item = &Waiting> {
        let parts = self.windows.iter().flat_map(Window::parts);
        parts.filter_map(|content| content.waiting.as_ref())
    }

    /// The limits buffers wait for.
    fn waited_for(&self) -> HashSet<Full> {
        self.all_waiting().map(|waiting| waiting.full).collect()
    }

    /// Tell Live of the window that has waited longest to open for want of
    /// room without its being told, once the last message is long enough
    /// ago: an episode going on, or another app's message just before, kept
    /// its refusal quiet, and nothing else says why it does not open. (An
    /// open window shows its last picture.) Called each refresh tick.
    pub(super) fn tell_of_closed_windows(&mut self) {
        let now = Instant::now();
        if self.waiting.get() == 0 || !self.refusals.may_tell(now) {
            return;
        }
        let closed = self.windows.iter().enumerate();
        let untold = closed
            .filter(|(_, window)| !window.mapped && !window.no_room_told)
            .filter_map(|(index, window)| Some((index, window.content.waiting.as_ref()?)))
            .min_by_key(|(_, waiting)| waiting.since)
            .map(|(index, waiting)| (index, waiting.full));
        if let Some((index, full)) = untold {
            let waiting = self.waited_for();
            self.refusals.told_late(full, now, &waiting);
            self.tell_no_room(index, full);
        }
    }

    /// Tell Live (and the log) that window `index` was refused at `full`.
    fn tell_no_room(&mut self, index: usize, full: Full) {
        let payer = self.payer(index);
        self.windows[index].no_room_told = true;
        // A menu has no name of its own.
        let window = &self.windows[self.owner_of(index)];
        let (title, app_id) = match &window.shell {
            Shell::Xdg(toplevel) => (
                self.toplevel_text(toplevel, true),
                self.toplevel_text(toplevel, false),
            ),
            Shell::X11(x) => (x.title(), x.class()),
            Shell::Popup(_) | Shell::Layer(_) | Shell::InputMethod(_) | Shell::DndIcon(_) => {
                Default::default()
            }
        };
        let budget = match full.memory {
            AppMemory::Graphics => &self.gpu_budget,
            AppMemory::Shared => &self.shm,
        };
        tracing::warn!(
            ?payer,
            window = window.id.0,
            ?full,
            held = budget.total(),
            share = budget.limit_per_payer(),
            "floor: no room for an app's buffer; it waits"
        );
        self.out.send(FromFloor::NoRoom {
            memory: full.memory,
            window: window.id,
            title,
            app_id,
            of_app: full.share_of.is_some(),
        });
    }
}

#[cfg(test)]
mod tests;
