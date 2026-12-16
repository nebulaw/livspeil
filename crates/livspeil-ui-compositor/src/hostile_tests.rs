// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Hostile and failure cases for the scene: atomicity, bounds, departure,
//! overflow, ids and non-finite input.

use std::time::Duration;

use livspeil_ui_layout::Rect;

use super::*;

fn create(node: u64, parent: u64) -> Change {
    Change::Create {
        node: NodeId(node),
        parent: NodeId(parent),
        content: Content::Group,
    }
}

fn close(node: u64) -> Change {
    Change::Set {
        node: NodeId(node),
        prop: Prop::Opacity(0.0),
        how: How::Animate {
            kind: ChangeKind::Close,
            velocity: None,
            delay: Duration::ZERO,
            tag: Tag(node),
        },
    }
}

fn run(tree: &mut Tree) {
    let end = tree.now() + Duration::from_secs(5);
    tree.tick(end).unwrap();
}

#[test]
fn a_departing_parent_waits_for_an_animating_child() {
    let mut tree = Tree::new();
    tree.apply([create(1, 0), create(2, 1), close(2)]).unwrap();
    tree.apply([Change::Retire { node: NodeId(1) }]).unwrap();
    assert!(tree.model(NodeId(1), PropKind::Opacity).is_some());
    assert!(tree.model(NodeId(2), PropKind::Opacity).is_some());
    tree.tick(Duration::from_millis(16)).unwrap();
    assert_eq!(tree.len(), 3, "child still moving, parent stays");
    run(&mut tree);
    assert_eq!(tree.len(), 1);
    assert!(!tree.is_animating());
    let events = tree.take_events();
    assert!(events.events.contains(&Event::Removed { node: NodeId(1) }));
    assert!(events.events.contains(&Event::Removed { node: NodeId(2) }));
}

#[test]
fn the_departing_cap_counts_the_whole_subtree() {
    let mut tree = Tree::new();
    let mut batch = vec![create(1, 0)];
    for id in 2..=(MAX_DEPARTING as u64 + 2) {
        batch.push(create(id, 1));
        batch.push(close(id));
    }
    tree.apply(batch).unwrap();
    let before = tree.flatten();
    assert_eq!(
        tree.apply([Change::Retire { node: NodeId(1) }]),
        Err(ApplyError::TooManyDeparting)
    );
    assert_eq!(tree.flatten(), before);
    assert!(!tree.is_animating() || tree.departing.is_empty());
}

#[test]
fn a_retire_storm_is_bounded_and_drains() {
    let mut tree = Tree::new();
    let mut batch = Vec::new();
    for id in 1..=1500u64 {
        batch.push(create(id, 0));
        batch.push(close(id));
    }
    tree.apply(batch).unwrap();
    let mut retired = 0;
    for id in 1..=1500u64 {
        if tree.apply([Change::Retire { node: NodeId(id) }]).is_ok() {
            retired += 1;
        }
    }
    assert_eq!(retired, MAX_DEPARTING);
    assert_eq!(tree.departing.len(), MAX_DEPARTING);
    run(&mut tree);
    assert!(tree.departing.is_empty());
    assert_eq!(tree.len(), 1501 - MAX_DEPARTING);
}

#[test]
fn a_failed_batch_restores_everything() {
    let mut tree = Tree::new();
    tree.apply([create(1, 0), create(2, 0), close(2)]).unwrap();
    tree.tick(Duration::from_millis(32)).unwrap();
    let nodes = tree.flatten();
    let next = tree.next_id();
    let animating = tree.is_animating();
    let events = tree.events.clone().take();
    let result = tree.apply([
        create(7, 1),
        Change::Set {
            node: NodeId(1),
            prop: Prop::Opacity(0.5),
            how: How::Now,
        },
        close(1),
        Change::Reparent {
            node: NodeId(2),
            parent: NodeId(7),
        },
        Change::Freeze {
            node: NodeId(1),
            frozen: true,
        },
        Change::Retire { node: NodeId(2) },
        Change::Remove { node: NodeId(1) },
        Change::Remove { node: NodeId(404) },
    ]);
    assert_eq!(result, Err(ApplyError::UnknownNode(NodeId(404))));
    assert_eq!(tree.flatten(), nodes);
    assert_eq!(tree.next_id(), next);
    assert_eq!(tree.is_animating(), animating);
    assert_eq!(tree.active.len(), 1);
    assert!(tree.departing.is_empty());
    assert_eq!(tree.events.clone().take(), events);
    // The restored motion still runs to its end.
    run(&mut tree);
    assert_eq!(
        tree.shown(NodeId(2), PropKind::Opacity),
        Some(Prop::Opacity(0.0))
    );
}

#[test]
fn removed_ids_are_never_reusable() {
    let mut tree = Tree::new();
    tree.apply([create(1, 0), create(2, 0)]).unwrap();
    tree.apply([Change::Remove { node: NodeId(2) }]).unwrap();
    assert_eq!(
        tree.apply([create(2, 0)]),
        Err(ApplyError::ReusedNode(NodeId(2)))
    );
    assert_eq!(
        tree.apply([create(1, 0)]),
        Err(ApplyError::DuplicateNode(NodeId(1)))
    );
    assert_eq!(tree.next_id(), NodeId(3));
    // A failed batch gives its ids back.
    assert!(tree.apply([create(9, 0), create(9, 0)]).is_err());
    assert_eq!(tree.next_id(), NodeId(3));
    tree.apply([create(3, 0)]).unwrap();
}

#[test]
fn events_overflow_is_counted_and_asks_for_a_resync() {
    let mut tree = Tree::new();
    let mut batch = Vec::new();
    for id in 1..=(MAX_EVENTS as u64 / 2 + 10) {
        batch.push(create(id, 0));
    }
    tree.apply(batch).unwrap();
    let removals: Vec<_> = (1..=(MAX_EVENTS as u64 / 2 + 10))
        .map(|node| Change::Remove { node: NodeId(node) })
        .collect();
    tree.apply(removals).unwrap();
    let more: Vec<_> = (2000..2000 + MAX_EVENTS as u64 / 2)
        .map(|n| create(n, 0))
        .chain(
            (2000..2000 + MAX_EVENTS as u64 / 2).map(|node| Change::Remove { node: NodeId(node) }),
        )
        .collect();
    tree.apply(more).unwrap();
    let events = tree.take_events();
    assert_eq!(events.events.len(), MAX_EVENTS);
    assert_eq!(
        events.dropped,
        (MAX_EVENTS as u64 / 2 + 10) + MAX_EVENTS as u64 / 2 - MAX_EVENTS as u64
    );
    assert!(events.needs_resync());
    let again = tree.take_events();
    assert!(again.is_empty());
}

#[test]
fn nodes_are_capped_and_a_huge_batch_is_refused_lazily() {
    let mut tree = Tree::new();
    let mut next = 1u64;
    while tree.len() < MAX_NODES {
        let take = (MAX_NODES - tree.len()).min(MAX_CHANGES) as u64;
        tree.apply((next..next + take).map(|n| create(n, 0)))
            .unwrap();
        next += take;
    }
    assert_eq!(tree.len(), MAX_NODES);
    assert_eq!(tree.apply([create(next, 0)]), Err(ApplyError::TooManyNodes));
    // An endless iterator is cut off at the change limit, untouched.
    let mut small = Tree::new();
    let mut id = 0u64;
    let endless = std::iter::repeat_with(|| {
        id += 1;
        create(id, 0)
    });
    assert_eq!(small.apply(endless), Err(ApplyError::TooManyChanges));
    assert_eq!(small.len(), 1);
    assert_eq!(small.next_id(), NodeId(1));
}

#[test]
fn a_very_deep_chain_neither_overflows_nor_leaks() {
    let mut tree = Tree::new();
    for chunk in 0..4u64 {
        let first = chunk * 2000 + 1;
        tree.apply((first..first + 2000).map(|n| create(n, n - 1)))
            .unwrap();
    }
    assert_eq!(tree.flatten().len(), 8001);
    assert_eq!(
        tree.apply([Change::Reparent {
            node: NodeId(1),
            parent: NodeId(8000)
        }]),
        Err(ApplyError::Cycle {
            node: NodeId(1),
            parent: NodeId(8000)
        })
    );
    tree.apply([Change::Remove { node: NodeId(1) }]).unwrap();
    assert_eq!(tree.len(), 1);
    assert!(tree.take_events().needs_resync());
}

#[test]
fn leaving_nodes_take_no_new_children_or_parents() {
    let mut tree = Tree::new();
    tree.apply([create(1, 0), create(2, 0), close(1)]).unwrap();
    tree.apply([Change::Retire { node: NodeId(1) }]).unwrap();
    assert_eq!(
        tree.apply([create(3, 1)]),
        Err(ApplyError::Departing(NodeId(1)))
    );
    assert_eq!(
        tree.apply([Change::Reparent {
            node: NodeId(2),
            parent: NodeId(1)
        }]),
        Err(ApplyError::Departing(NodeId(1)))
    );
    assert_eq!(
        tree.apply([Change::Reparent {
            node: NodeId(1),
            parent: NodeId(2)
        }]),
        Err(ApplyError::Departing(NodeId(1)))
    );
}

#[test]
fn retiring_a_frozen_node_lets_it_leave() {
    let mut tree = Tree::new();
    tree.apply([
        create(1, 0),
        close(1),
        Change::Freeze {
            node: NodeId(1),
            frozen: true,
        },
    ])
    .unwrap();
    tree.apply([Change::Retire { node: NodeId(1) }]).unwrap();
    // Freezing a leaving node is ignored: it must still leave.
    tree.apply([Change::Freeze {
        node: NodeId(1),
        frozen: true,
    }])
    .unwrap();
    run(&mut tree);
    assert_eq!(tree.len(), 1);
}

#[test]
fn caller_flags_cannot_touch_scene_owned_bits() {
    let mut tree = Tree::new();
    tree.apply([create(1, 0)]).unwrap();
    for flags in [NodeFlags::FROZEN, NodeFlags::DEPARTING] {
        assert_eq!(
            tree.apply([Change::Flags {
                node: NodeId(1),
                flags
            }]),
            Err(ApplyError::ReservedFlags(NodeId(1)))
        );
    }
    tree.apply([Change::Flags {
        node: NodeId(1),
        flags: NodeFlags::INERT,
    }])
    .unwrap();
    assert_eq!(tree.flags(NodeId(1)), Some(NodeFlags::INERT));
}

#[test]
fn non_finite_and_extreme_values_never_reach_the_scene() {
    let mut tree = Tree::new();
    tree.apply([create(1, 0)]).unwrap();
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        for prop in [
            Prop::Frame(Rect::new(0.0, bad, 1.0, 1.0)),
            Prop::Opacity(bad),
            Prop::Scale(livspeil_ui_layout::Vec2::new(bad, 1.0)),
        ] {
            assert_eq!(
                tree.apply([Change::Set {
                    node: NodeId(1),
                    prop,
                    how: How::Now
                }]),
                Err(ApplyError::NonFiniteProperty(prop.kind()))
            );
        }
        let velocity = Change::Set {
            node: NodeId(1),
            prop: Prop::Opacity(0.0),
            how: How::Animate {
                kind: ChangeKind::Fade,
                velocity: Some(Velocity([bad, 0.0, 0.0, 0.0])),
                delay: Duration::ZERO,
                tag: Tag(0),
            },
        };
        assert_eq!(tree.apply([velocity]), Err(ApplyError::InvalidMotion));
    }
    let delay = Change::Set {
        node: NodeId(1),
        prop: Prop::Opacity(0.0),
        how: How::Animate {
            kind: ChangeKind::Fade,
            velocity: None,
            delay: Duration::MAX,
            tag: Tag(0),
        },
    };
    assert_eq!(tree.apply([delay]), Err(ApplyError::InvalidMotion));
    // An absurd release velocity is clamped, and the motion stays finite.
    tree.apply([Change::Set {
        node: NodeId(1),
        prop: Prop::Frame(Rect::new(500.0, 0.0, 10.0, 10.0)),
        how: How::Animate {
            kind: ChangeKind::Move,
            velocity: Some(Velocity([f32::MAX, 0.0, 0.0, 0.0])),
            delay: Duration::ZERO,
            tag: Tag(0),
        },
    }])
    .unwrap();
    for step in 1..=60u32 {
        tree.tick(Duration::from_millis(16) * step).unwrap();
        let Some(Prop::Frame(r)) = tree.shown(NodeId(1), PropKind::Frame) else {
            panic!("frame")
        };
        assert!([r.x, r.y, r.width, r.height].iter().all(|v| v.is_finite()));
        assert!(r.x.abs() <= MAX_COORD);
    }
}

#[test]
fn one_rule_clamps_input_and_samples() {
    use crate::props::clamp_values;
    let nan = f32::NAN;
    assert_eq!(
        clamp_values(PropKind::Scale, [nan, 2.0, 7.0, 7.0]),
        [1.0, 2.0, 0.0, 0.0]
    );
    assert_eq!(
        clamp_values(PropKind::Opacity, [nan, 0.0, 0.0, 0.0]),
        [0.0; 4]
    );
    assert_eq!(
        clamp_values(PropKind::Opacity, [5.0, 0.0, 0.0, 0.0])[0],
        1.0
    );
    assert_eq!(
        Prop::Scale(livspeil_ui_layout::Vec2::new(-4.0, 5000.0)).sanitize(),
        Ok(Prop::Scale(livspeil_ui_layout::Vec2::new(0.0, MAX_SCALE)))
    );
}

#[test]
fn unknown_ids_are_errors_not_panics() {
    let mut tree = Tree::new();
    tree.apply([create(1, 0)]).unwrap();
    let ghost = NodeId(99);
    for change in [
        Change::Remove { node: ghost },
        Change::Retire { node: ghost },
        Change::Freeze {
            node: ghost,
            frozen: true,
        },
        Change::Flags {
            node: ghost,
            flags: NodeFlags::NONE,
        },
        Change::Reparent {
            node: ghost,
            parent: ROOT,
        },
        Change::Set {
            node: ghost,
            prop: Prop::Dim(0.1),
            how: How::Now,
        },
    ] {
        assert_eq!(tree.apply([change]), Err(ApplyError::UnknownNode(ghost)));
    }
    assert_eq!(
        tree.apply([Change::Reparent {
            node: NodeId(1),
            parent: ghost
        }]),
        Err(ApplyError::MissingParent(ghost))
    );
    assert_eq!(
        tree.apply([Change::Retire { node: ROOT }]),
        Err(ApplyError::RootRemoval)
    );
    assert_eq!(
        tree.apply([Change::Remove { node: ROOT }]),
        Err(ApplyError::RootRemoval)
    );
}

#[test]
fn an_idle_tree_does_no_work() {
    let mut tree = Tree::new();
    tree.apply([create(1, 0), close(1)]).unwrap();
    assert!(tree.is_animating());
    run(&mut tree);
    assert!(!tree.is_animating());
    assert!(tree.active.is_empty());
    let before = tree.flatten();
    tree.tick(Duration::from_secs(50)).unwrap();
    assert_eq!(tree.flatten(), before);
}

#[test]
fn a_panicking_iterator_leaves_no_half_applied_batch() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let mut tree = Tree::new();
    tree.apply([create(1, 0), create(2, 1), close(2)]).unwrap();
    tree.tick(Duration::from_millis(16)).unwrap();
    let nodes = tree.flatten();
    let next = tree.next_id();
    let events = tree.events.clone().take();
    let mut served = 0;
    let hostile = std::iter::from_fn(|| {
        served += 1;
        match served {
            1 => Some(create(5, 0)),
            2 => Some(Change::Remove { node: NodeId(1) }),
            3 => Some(create(6, 0)),
            _ => panic!("producer died"),
        }
    });
    let caught = catch_unwind(AssertUnwindSafe(|| tree.apply(hostile)));
    assert!(caught.is_err());
    assert_eq!(tree.flatten(), nodes);
    assert_eq!(tree.next_id(), next);
    assert_eq!(tree.events.clone().take(), events);
    assert_eq!(tree.active.len(), 1);
    run(&mut tree);
    assert_eq!(
        tree.shown(NodeId(2), PropKind::Opacity),
        Some(Prop::Opacity(0.0))
    );
}

#[test]
fn a_failed_batch_restores_a_removed_subtree_with_grandchildren() {
    let mut tree = Tree::new();
    tree.apply([
        create(1, 0),
        create(2, 1),
        create(3, 2),
        create(4, 2),
        create(5, 1),
    ])
    .unwrap();
    let nodes = tree.flatten();
    let next = tree.next_id();
    assert_eq!(
        tree.apply([
            Change::Remove { node: NodeId(1) },
            create(6, 0),
            Change::Remove { node: NodeId(404) },
        ]),
        Err(ApplyError::UnknownNode(NodeId(404)))
    );
    assert_eq!(tree.flatten(), nodes);
    assert_eq!(tree.next_id(), next);
    assert!(tree.take_events().is_empty());
}

#[test]
fn one_hostile_create_cannot_use_up_the_id_space() {
    let mut tree = Tree::new();
    assert_eq!(
        tree.apply([create(u64::MAX - 1, 0)]),
        Err(ApplyError::IdTooFar(NodeId(u64::MAX - 1)))
    );
    assert_eq!(tree.next_id(), NodeId(1));
    tree.apply([create(MAX_ID_JUMP, 0)]).unwrap();
    assert_eq!(
        tree.apply([create(MAX_ID_JUMP * 2 + 1, 0)]),
        Err(ApplyError::IdTooFar(NodeId(MAX_ID_JUMP * 2 + 1)))
    );
    tree.apply([create(MAX_ID_JUMP * 2, 0)]).unwrap();
}

#[test]
fn errors_say_what_went_wrong() {
    assert_eq!(
        ApplyError::UnknownNode(NodeId(7)).to_string(),
        "node 7 does not exist"
    );
    assert!(
        TickError::TimeWentBackwards {
            previous: Duration::from_secs(2),
            requested: Duration::from_secs(1)
        }
        .to_string()
        .contains("backwards")
    );
}
