// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where menus are on the bus.

use zbus::names::BusName;
use zbus::zvariant::ObjectPath;

use crate::menu::Row;

/// An object that gives menus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Address {
    pub(crate) service: BusName<'static>,
    pub(crate) path: ObjectPath<'static>,
}

impl Address {
    /// The address an app gave, if it can be one.
    pub(crate) fn new(service: &str, path: &str) -> Option<Address> {
        Some(Address {
            service: BusName::try_from(service.to_owned()).ok()?,
            path: ObjectPath::try_from(path.to_owned()).ok()?,
        })
    }

    /// Whether it is this one.
    pub(crate) fn is(&self, service: &str, path: &str) -> bool {
        self.service.as_str() == service && self.path.as_str() == path
    }
}

/// The number of each address, by which its items are known, and what was read
/// there last. They are kept while other windows have the keyboard, so that
/// menus shown again are the same.
#[derive(Debug, Default)]
pub(crate) struct Trees {
    /// The one shown last is the last.
    known: Vec<Tree>,
    last: u32,
}

#[derive(Debug)]
struct Tree {
    number: u32,
    address: Address,
    /// None before the first time.
    rows: Option<Vec<Row>>,
}

/// How many are kept.
const MOST: usize = 64;

impl Trees {
    /// The number of `address`.
    pub(crate) fn number(&mut self, address: &Address) -> u32 {
        let known = self.known.iter().position(|t| t.address == *address);
        let tree = match known {
            Some(i) => self.known.remove(i),
            None => {
                self.last = self.last.wrapping_add(1);
                Tree {
                    number: self.last,
                    address: address.clone(),
                    rows: None,
                }
            }
        };
        let number = tree.number;
        self.known.push(tree);
        if self.known.len() > MOST {
            self.known.remove(0);
        }
        number
    }

    /// Where the menus of this number are.
    pub(crate) fn address(&self, number: u32) -> Option<&Address> {
        self.tree(number).map(|t| &t.address)
    }

    /// What was read there last.
    pub(crate) fn rows(&self, number: u32) -> Option<&[Row]> {
        self.tree(number)?.rows.as_deref()
    }

    /// These were read there.
    pub(crate) fn set_rows(&mut self, number: u32, rows: Vec<Row>) {
        if let Some(tree) = self.known.iter_mut().find(|t| t.number == number) {
            tree.rows = Some(rows);
        }
    }

    fn tree(&self, number: u32) -> Option<&Tree> {
        self.known.iter().find(|t| t.number == number)
    }
}
