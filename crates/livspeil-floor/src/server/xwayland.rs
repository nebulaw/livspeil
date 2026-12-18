// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How the Floor keeps its XWayland (A78): when a server that stopped is
//! started again and when it is given up, and what Live is told while
//! there is none ([`super::FromFloor::Xwayland`]).

use std::fmt;
use std::time::Duration;

/// When a dead XWayland is started again, and when the Floor gives up.
///
/// A death is quick when the server died before it was ready, or less
/// than [`XwaylandPolicy::healthy_after`] after. Each quick death doubles
/// the wait before the next start, up to [`XwaylandPolicy::max_restart`];
/// [`XwaylandPolicy::give_up_after`] quick deaths in a row stop it for the
/// session. A server that served longer died of something new: its death
/// is the first of a new count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XwaylandPolicy {
    /// The wait before the first start after a death.
    pub first_restart: Duration,
    /// The longest wait before a start.
    pub max_restart: Duration,
    /// After this many quick deaths in a row it is not started again
    /// (at least one).
    pub give_up_after: u32,
    /// A server that served this long did not die quickly.
    pub healthy_after: Duration,
    /// A server not ready this long after it started is stopped, as dead.
    pub start_limit: Duration,
    /// The longest the Floor waits for an answer from its X server. A
    /// stopped server (SIGSTOP) that does not answer in time while the
    /// Floor waits on it is stopped, as dead; the Floor's thread is held at
    /// most about twice this.
    pub reply_limit: Duration,
    /// How long a server that runs or sleeps but does not answer while
    /// the Floor waits on it is given before it is stopped. Longer than
    /// any stall a session survives: the kernel's GPU job timeout (10 s on
    /// amdgpu and i915), after which a hung GPU is reset, and a slow
    /// modeset (fence and syncobj waits are interruptible, so a GPU stall
    /// shows as sleeping). A server in an uninterruptible kernel wait
    /// (state `D`) is given three times this: such waits are usually
    /// brief, but may never end.
    pub stuck_limit: Duration,
}

impl Default for XwaylandPolicy {
    fn default() -> Self {
        XwaylandPolicy {
            first_restart: Duration::from_millis(500),
            max_restart: Duration::from_secs(5),
            give_up_after: 6,
            healthy_after: Duration::from_secs(60),
            start_limit: Duration::from_secs(10),
            reply_limit: Duration::from_secs(1),
            stuck_limit: Duration::from_secs(10),
        }
    }
}

/// What the policy decides after a death.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AfterDeath {
    /// Start a new server after this wait; `streak` quick deaths so far.
    Restart { after: Duration, streak: u32 },
    /// Do not start it again: `streak` quick deaths in a row.
    GiveUp { streak: u32 },
}

impl XwaylandPolicy {
    /// What follows a death, `streak` quick deaths before it, of a server
    /// that served for `served` (`None`: it was never ready).
    pub(crate) fn after_death(&self, streak: u32, served: Option<Duration>) -> AfterDeath {
        let quick = served.is_none_or(|served| served < self.healthy_after);
        let streak = if quick { streak.saturating_add(1) } else { 1 };
        if streak >= self.give_up_after.max(1) {
            return AfterDeath::GiveUp { streak };
        }
        let doublings = streak.saturating_sub(1).min(31);
        let after = self
            .first_restart
            .saturating_mul(1 << doublings)
            .min(self.max_restart);
        AfterDeath::Restart { after, streak }
    }
}

/// Why XWayland stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum XwaylandExit {
    /// It stopped before it was ready, was not ready in time, or its
    /// window manager could not start: the detail.
    Failed(String),
    /// It exited, or was killed, while it served.
    Exited,
    /// It did not answer the Floor within the reply limit, and was stopped.
    Unresponsive,
}

impl fmt::Display for XwaylandExit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            XwaylandExit::Failed(detail) => write!(f, "failed: {detail}"),
            XwaylandExit::Exited => f.write_str("exited"),
            XwaylandExit::Unresponsive => f.write_str("did not answer in time"),
        }
    }
}

/// There is no XWayland now: why, and what the Floor does next. Programs
/// started meanwhile get no `DISPLAY`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum XwaylandDown {
    /// It could not be started (not installed, no free display, the
    /// server stopping): the detail. It is not tried again.
    CannotStart(String),
    /// It stopped; a new one starts after `after`, and Live is told its
    /// display once it is ready.
    Restarting {
        /// Why it stopped.
        why: XwaylandExit,
        /// The wait before the new one starts.
        after: Duration,
    },
    /// It stopped `deaths` times in a row, each soon after it started; it
    /// is not started again in this session.
    GaveUp {
        /// Why it stopped the last time.
        why: XwaylandExit,
        /// The quick deaths in a row.
        deaths: u32,
    },
}

impl fmt::Display for XwaylandDown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            XwaylandDown::CannotStart(detail) => write!(f, "cannot start: {detail}"),
            XwaylandDown::Restarting { why, after } => {
                write!(f, "{why}; starting again in {} ms", after.as_millis())
            }
            XwaylandDown::GaveUp { why, deaths } => {
                write!(f, "{why}; given up after {deaths} quick deaths")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn policy() -> XwaylandPolicy {
        XwaylandPolicy {
            first_restart: 100 * MS,
            max_restart: 500 * MS,
            give_up_after: 5,
            healthy_after: 1000 * MS,
            start_limit: 1000 * MS,
            reply_limit: 1000 * MS,
            stuck_limit: 1000 * MS,
        }
    }

    #[test]
    fn quick_deaths_double_the_wait_up_to_the_cap_then_give_up() {
        let policy = policy();
        let mut streak = 0;
        let mut waits = Vec::new();
        loop {
            match policy.after_death(streak, Some(10 * MS)) {
                AfterDeath::Restart { after, streak: s } => {
                    waits.push(after.as_millis());
                    streak = s;
                }
                AfterDeath::GiveUp { streak } => {
                    assert_eq!(streak, 5);
                    break;
                }
            }
        }
        assert_eq!(waits, [100, 200, 400, 500]);
    }

    #[test]
    fn a_server_never_ready_died_quickly_and_a_healthy_one_starts_a_new_count() {
        let policy = policy();
        assert_eq!(
            policy.after_death(3, None),
            AfterDeath::Restart {
                after: 500 * MS,
                streak: 4
            }
        );
        assert_eq!(
            policy.after_death(4, Some(1000 * MS)),
            AfterDeath::Restart {
                after: 100 * MS,
                streak: 1
            }
        );
    }

    #[test]
    fn an_extreme_policy_neither_overflows_nor_restarts_for_ever() {
        let policy = XwaylandPolicy {
            first_restart: Duration::MAX,
            give_up_after: 0,
            ..policy()
        };
        assert_eq!(
            policy.after_death(u32::MAX, None),
            AfterDeath::GiveUp { streak: u32::MAX }
        );
        let policy = XwaylandPolicy {
            first_restart: Duration::MAX,
            max_restart: Duration::MAX,
            give_up_after: u32::MAX,
            ..policy
        };
        assert!(matches!(
            policy.after_death(40, None),
            AfterDeath::Restart { after, .. } if after == Duration::MAX
        ));
    }
}
