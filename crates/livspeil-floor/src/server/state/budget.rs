// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What clients are charged for the memory they make the Floor keep.
//!
//! A [`Charge`] is the only way to hold bytes of a [`Budget`], and dropping
//! it is the only way to give them back: what is charged lives exactly as
//! long as the value that carries the charge, whatever becomes of the window,
//! surface or client it was made for.
//!
//! Who is charged is the [`Payer`]: the process an app's connections come
//! from (A94).

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use super::ClientKey;
use super::x11::App;

/// A process, by its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct Process(u32);

impl Process {
    /// Process `pid`; none is 0 (one the kernel cannot name here, as it is in
    /// another PID namespace).
    pub(super) fn new(pid: u32) -> Option<Self> {
        (pid != 0).then_some(Self(pid))
    }

    pub(super) fn pid(self) -> u32 {
        self.0
    }
}

impl std::fmt::Display for Process {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "process {}", self.0)
    }
}

/// Who is charged for what an app makes the Floor keep. However many
/// connections a process opens, Wayland or X11, it is one payer: the kernel
/// names it, not the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Payer {
    /// The process a client connected from.
    Process(Process),
    /// A Wayland client whose process is not known, or is the Floor's own
    /// (it made the socket: XWayland's, or one it was given).
    Connection(ClientKey),
    /// An X11 app of XWayland client `xwayland` whose process is not known.
    X11 { xwayland: ClientKey, app: App },
}

/// Why a charge does not fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NoRoom {
    /// The payer would be over its own share.
    Payer,
    /// The payer would not, but all of them together would.
    Total,
}

/// Bytes clients may make the Floor keep: together, and each payer.
#[derive(Debug)]
pub(super) struct Budget(Rc<Ledger>);

#[derive(Debug)]
struct Ledger {
    limit: Cell<usize>,
    limit_per_payer: Cell<usize>,
    charged: RefCell<Charged>,
    /// Something may fit that did not before ([`Budget::take_freed`]).
    freed: Cell<bool>,
}

#[derive(Debug, Default)]
struct Charged {
    total: usize,
    /// Only payers charged something.
    by_payer: HashMap<Payer, usize>,
}

impl Budget {
    pub(super) fn new(limit: usize, limit_per_payer: usize) -> Self {
        Self(Rc::new(Ledger {
            limit: Cell::new(limit),
            limit_per_payer: Cell::new(limit_per_payer),
            charged: RefCell::default(),
            freed: Cell::new(false),
        }))
    }

    /// New limits from now on. What is charged stays charged: a payer over
    /// a lower limit is refused until it is under it.
    pub(super) fn set_limits(&self, limit: usize, limit_per_payer: usize) {
        self.0.limit.set(limit);
        self.0.limit_per_payer.set(limit_per_payer);
        self.0.freed.set(true);
    }

    /// What one payer may be charged.
    pub(super) fn limit_per_payer(&self) -> usize {
        self.0.limit_per_payer.get()
    }

    /// Whether room came free (a charge dropped, or new limits) since the
    /// last call.
    pub(super) fn take_freed(&self) -> bool {
        self.0.freed.take()
    }

    /// What all payers and `payer` would be charged with `bytes` more, and
    /// without `old`, if they fit.
    fn with(
        &self,
        payer: Payer,
        bytes: usize,
        old: Option<&Charge>,
    ) -> Result<(usize, usize), NoRoom> {
        let charged = self.0.charged.borrow();
        let mut before = charged.by_payer.get(&payer).copied().unwrap_or(0);
        let mut all = charged.total;
        if let Some(old) = old {
            all = all.saturating_sub(old.bytes);
            if old.payer == payer {
                before = before.saturating_sub(old.bytes);
            }
        }
        let within =
            |before: usize, limit: usize| before.checked_add(bytes).filter(|&after| after <= limit);
        let of_payer = within(before, self.0.limit_per_payer.get()).ok_or(NoRoom::Payer)?;
        let total = within(all, self.0.limit.get()).ok_or(NoRoom::Total)?;
        Ok((total, of_payer))
    }

    /// Whether a charge of `bytes` to `payer` would fit now, or once `old` is
    /// given back.
    pub(super) fn fits(
        &self,
        payer: Payer,
        bytes: usize,
        old: Option<&Charge>,
    ) -> Result<(), NoRoom> {
        self.with(payer, bytes, old).map(drop)
    }

    /// Charge `payer` for `bytes`, or say why they do not fit.
    pub(super) fn charge(&self, payer: Payer, bytes: usize) -> Result<Charge, NoRoom> {
        let (total, of_payer) = self.with(payer, bytes, None)?;
        let mut charged = self.0.charged.borrow_mut();
        charged.total = total;
        if bytes != 0 {
            charged.by_payer.insert(payer, of_payer);
        }
        Ok(Charge {
            ledger: self.0.clone(),
            payer,
            bytes,
        })
    }

    /// What all clients are charged, gone ones included.
    pub(super) fn total(&self) -> usize {
        self.0.charged.borrow().total
    }

    /// What each payer is charged, sorted.
    pub(super) fn by_payer(&self) -> Vec<(Payer, usize)> {
        let charged = self.0.charged.borrow();
        let mut payers: Vec<_> = charged.by_payer.iter().map(|(&p, &b)| (p, b)).collect();
        payers.sort_unstable_by_key(|&(payer, _)| payer);
        payers
    }
}

/// Bytes charged to a payer until this is dropped.
#[derive(Debug)]
pub(super) struct Charge {
    ledger: Rc<Ledger>,
    payer: Payer,
    bytes: usize,
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.ledger.freed.set(true);
        let mut charged = self.ledger.charged.borrow_mut();
        charged.total = charged.total.saturating_sub(self.bytes);
        let Some(of_payer) = charged.by_payer.get_mut(&self.payer) else {
            return;
        };
        *of_payer = of_payer.saturating_sub(self.bytes);
        if *of_payer == 0 {
            charged.by_payer.remove(&self.payer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Budget, ClientKey, NoRoom, Payer};

    const FIRST: Payer = Payer::Connection(ClientKey(1));
    const SECOND: Payer = Payer::Connection(ClientKey(2));
    const THIRD: Payer = Payer::Connection(ClientKey(3));

    #[test]
    fn storage_is_bounded_fairly_and_reusable() {
        let budget = Budget::new(100, 50);
        let first = budget.charge(FIRST, 50).expect("fits");
        assert!(
            budget.charge(FIRST, 1).is_err(),
            "one client cannot monopolize it"
        );
        let _second = budget.charge(SECOND, 50).expect("fits");
        assert!(budget.charge(THIRD, 1).is_err(), "the total is enforced");

        drop(first);
        let _third = budget.charge(THIRD, 1).expect("room again");
        assert_eq!(budget.total(), 51);
        assert_eq!(budget.by_payer(), [(SECOND, 50), (THIRD, 1)]);
    }

    #[test]
    fn a_refusal_says_whose_limit_it_is_and_room_that_comes_free_is_told_once() {
        let budget = Budget::new(100, 50);
        let first = budget.charge(FIRST, 50).expect("fits");
        assert_eq!(budget.charge(FIRST, 1).err(), Some(NoRoom::Payer));
        let _second = budget.charge(SECOND, 45).expect("fits");
        assert_eq!(budget.charge(THIRD, 6).err(), Some(NoRoom::Total));
        assert!(budget.fits(THIRD, 5, None).is_ok());
        assert_eq!(budget.fits(THIRD, 6, None), Err(NoRoom::Total));
        assert!(
            budget.fits(THIRD, 50, Some(&first)).is_ok(),
            "instead of it"
        );
        assert!(budget.fits(FIRST, 50, Some(&first)).is_ok());
        assert_eq!(budget.fits(FIRST, 51, Some(&first)), Err(NoRoom::Payer));
        assert!(!budget.take_freed(), "nothing came free");
        drop(first);
        assert!(budget.take_freed() && !budget.take_freed());
        budget.set_limits(200, 100);
        assert!(budget.take_freed(), "new limits are room too");
    }

    #[test]
    fn lower_limits_keep_what_is_charged_and_refuse_until_under() {
        let budget = Budget::new(100, 100);
        let first = budget.charge(FIRST, 60).expect("fits");
        budget.set_limits(50, 25);
        assert_eq!(budget.total(), 60, "what was charged stays");
        assert!(budget.charge(SECOND, 1).is_err(), "over the new total");
        drop(first);
        assert!(budget.charge(SECOND, 26).is_err(), "over the new share");
        let _second = budget.charge(SECOND, 25).expect("under both");
    }

    #[test]
    fn a_refused_or_overflowing_charge_leaves_the_budget_as_it_was() {
        let budget = Budget::new(usize::MAX, usize::MAX);
        let _one = budget.charge(FIRST, 1).expect("fits");
        assert!(budget.charge(FIRST, usize::MAX).is_err());
        assert!(budget.charge(SECOND, usize::MAX).is_err());
        assert_eq!(budget.total(), 1);
        assert_eq!(budget.by_payer(), [(FIRST, 1)]);
    }
}
