// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What clients are charged for the memory they make the Floor keep.
//!
//! A [`Charge`] is the only way to hold bytes of a [`Budget`], and dropping
//! it is the only way to give them back: what is charged lives exactly as
//! long as the value that carries the charge, whatever becomes of the window,
//! surface or client it was made for.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use super::ClientKey;

/// Bytes clients may make the Floor keep: together, and each.
#[derive(Debug)]
pub(super) struct Budget(Rc<Ledger>);

#[derive(Debug)]
struct Ledger {
    limit: usize,
    limit_per_client: usize,
    charged: RefCell<Charged>,
}

#[derive(Debug, Default)]
struct Charged {
    total: usize,
    /// Only clients charged something.
    by_client: HashMap<ClientKey, usize>,
}

impl Budget {
    pub(super) fn new(limit: usize, limit_per_client: usize) -> Self {
        Self(Rc::new(Ledger {
            limit,
            limit_per_client,
            charged: RefCell::default(),
        }))
    }

    /// Charge `client` for `bytes`, or nothing when they do not fit.
    pub(super) fn charge(&self, client: ClientKey, bytes: usize) -> Option<Charge> {
        let mut charged = self.0.charged.borrow_mut();
        let before = charged.by_client.get(&client).copied().unwrap_or(0);
        let total = charged.total.checked_add(bytes)?;
        let of_client = before.checked_add(bytes)?;
        if total > self.0.limit || of_client > self.0.limit_per_client {
            return None;
        }
        charged.total = total;
        if bytes != 0 {
            charged.by_client.insert(client, of_client);
        }
        Some(Charge {
            ledger: self.0.clone(),
            client,
            bytes,
        })
    }

    /// What all clients are charged, gone ones included.
    pub(super) fn total(&self) -> usize {
        self.0.charged.borrow().total
    }

    /// What each client is charged, in the order they connected.
    pub(super) fn by_client(&self) -> Vec<(ClientKey, usize)> {
        let charged = self.0.charged.borrow();
        let mut clients: Vec<_> = charged.by_client.iter().map(|(&c, &b)| (c, b)).collect();
        clients.sort_unstable_by_key(|(client, _)| client.0);
        clients
    }
}

/// Bytes charged to a client until this is dropped.
#[derive(Debug)]
pub(super) struct Charge {
    ledger: Rc<Ledger>,
    client: ClientKey,
    bytes: usize,
}

impl Charge {
    /// The client charged.
    pub(super) fn client(&self) -> ClientKey {
        self.client
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        let mut charged = self.ledger.charged.borrow_mut();
        charged.total = charged.total.saturating_sub(self.bytes);
        let Some(of_client) = charged.by_client.get_mut(&self.client) else {
            return;
        };
        *of_client = of_client.saturating_sub(self.bytes);
        if *of_client == 0 {
            charged.by_client.remove(&self.client);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Budget, ClientKey};

    const FIRST: ClientKey = ClientKey(1);
    const SECOND: ClientKey = ClientKey(2);
    const THIRD: ClientKey = ClientKey(3);

    #[test]
    fn storage_is_bounded_fairly_and_reusable() {
        let budget = Budget::new(100, 50);
        let first = budget.charge(FIRST, 50).expect("fits");
        assert!(
            budget.charge(FIRST, 1).is_none(),
            "one client cannot monopolize it"
        );
        let _second = budget.charge(SECOND, 50).expect("fits");
        assert!(budget.charge(THIRD, 1).is_none(), "the total is enforced");

        drop(first);
        let _third = budget.charge(THIRD, 1).expect("room again");
        assert_eq!(budget.total(), 51);
        assert_eq!(budget.by_client(), [(SECOND, 50), (THIRD, 1)]);
    }

    #[test]
    fn a_refused_or_overflowing_charge_leaves_the_budget_as_it_was() {
        let budget = Budget::new(usize::MAX, usize::MAX);
        let _one = budget.charge(FIRST, 1).expect("fits");
        assert!(budget.charge(FIRST, usize::MAX).is_none());
        assert!(budget.charge(SECOND, usize::MAX).is_none());
        assert_eq!(budget.total(), 1);
        assert_eq!(budget.by_client(), [(FIRST, 1)]);
    }
}
