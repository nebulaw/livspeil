// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Timers: run when they are due, draw nothing themselves, and go with
//! their owner.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use livspeil_ui_core::{App, EntityId, Model};

type Log = Rc<RefCell<Vec<&'static str>>>;

fn fixture() -> (App, Model<u32>, Log, Instant) {
    let mut app = App::new();
    let owner = app.new_model(0);
    (app, owner, Log::default(), Instant::now())
}

fn note(app: &mut App, at: Instant, owner: EntityId, key: &'static str, log: &Log) {
    let log = log.clone();
    app.at(at, owner, key, move |_| log.borrow_mut().push(key));
}

const S: Duration = Duration::from_secs(1);

#[test]
fn a_timer_runs_once_when_it_is_due_and_asks_for_no_frame() {
    let (mut app, owner, log, t) = fixture();
    let idle = app.needs_frame();
    note(&mut app, t + S * 2, owner.id(), "late", &log);
    note(&mut app, t + S, owner.id(), "early", &log);
    assert_eq!(app.next_timer(), Some(t + S));
    assert_eq!(app.needs_frame(), idle, "the host may sleep");
    app.run_timers(t);
    assert!(log.borrow().is_empty());
    // The host was away (a suspend): both, in order.
    app.run_timers(t + S * 9);
    assert_eq!(*log.borrow(), ["early", "late"]);
    assert_eq!(app.next_timer(), None);
    app.run_timers(t + S * 10);
    assert_eq!(log.borrow().len(), 2);
}

#[test]
fn a_timer_is_replaced_and_goes_with_its_owner() {
    let (mut app, owner, log, t) = fixture();
    note(&mut app, t + S, owner.id(), "a", &log);
    note(&mut app, t + S * 3, owner.id(), "a", &log);
    assert_eq!(app.next_timer(), Some(t + S * 3), "the last one counts");
    app.release(owner.id());
    assert_eq!(app.next_timer(), None);
    app.run_timers(t + S * 4);
    assert!(log.borrow().is_empty());
}

/// One that sets the next for a time that is past waits for the next wake,
/// so the host is never held.
#[test]
fn a_timer_that_repeats_runs_once_a_wake() {
    fn again(app: &mut App, at: Instant, owner: EntityId, log: Log) {
        app.at(at, owner, "again", move |app| {
            log.borrow_mut().push("again");
            again(app, at, owner, log);
        });
    }
    let (mut app, owner, log, t) = fixture();
    again(&mut app, t, owner.id(), log.clone());
    for wake in 1..=3 {
        app.run_timers(t + S);
        assert_eq!(log.borrow().len(), wake);
    }
}

/// Both are due, and the first sets the second for later.
#[test]
fn a_due_timer_can_still_be_replaced() {
    let (mut app, owner, log, t) = fixture();
    note(&mut app, t + S * 2, owner.id(), "b", &log);
    let (id, late) = (owner.id(), log.clone());
    app.at(t + S, id, "a", move |app| {
        note(app, t + S * 9, id, "b", &late)
    });
    app.run_timers(t + S * 3);
    assert!(log.borrow().is_empty());
    assert_eq!(app.next_timer(), Some(t + S * 9));
}
