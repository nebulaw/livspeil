// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

use std::time::Duration;

use livspeil_ui_layout::Rect;
use livspeil_ui_theme::MotionConfig;

use super::*;

fn create(node: u64) -> Change {
    Change::Create {
        node: NodeId(node),
        parent: ROOT,
        content: Content::Surface(ContentId(node)),
    }
}

fn frame(node: u64, x: f32, how: How) -> Change {
    Change::Set {
        node: NodeId(node),
        prop: Prop::Frame(Rect::new(x, 0.0, 100.0, 100.0)),
        how,
    }
}

#[test]
fn a_batch_is_atomic_including_events() {
    let mut tree = Tree::new();
    tree.apply([create(1)]).unwrap();
    tree.apply([frame(1, 10.0, How::Now)]).unwrap();
    let before = tree.flatten();
    let events = tree.take_events();
    let error = tree.apply([frame(1, 20.0, How::Now), Change::Remove { node: ROOT }]);
    assert_eq!(error, Err(ApplyError::RootRemoval));
    assert_eq!(tree.flatten(), before);
    assert!(tree.take_events().is_empty());
    assert!(events.is_empty());
}

#[test]
fn invalid_ids_cycles_and_content_are_rejected() {
    let mut tree = Tree::new();
    assert_eq!(
        tree.apply([create(1), create(1)]),
        Err(ApplyError::DuplicateNode(NodeId(1)))
    );
    assert_eq!(
        tree.apply([Change::Create {
            node: NodeId(1),
            parent: NodeId(99),
            content: Content::Group
        }]),
        Err(ApplyError::MissingParent(NodeId(99)))
    );
    tree.apply([
        create(1),
        Change::Create {
            node: NodeId(2),
            parent: NodeId(1),
            content: Content::Group,
        },
    ])
    .unwrap();
    assert_eq!(
        tree.apply([Change::Reparent {
            node: NodeId(1),
            parent: NodeId(2)
        }]),
        Err(ApplyError::Cycle {
            node: NodeId(1),
            parent: NodeId(2)
        })
    );
    assert_eq!(
        tree.apply([Change::Create {
            node: NodeId(3),
            parent: ROOT,
            content: Content::Picture(ContentId(0))
        }]),
        Err(ApplyError::InvalidContent(ContentId(0)))
    );
}

#[test]
fn non_finite_input_is_rejected_and_out_of_range_input_is_clamped() {
    let mut tree = Tree::new();
    tree.apply([create(1)]).unwrap();
    assert!(matches!(
        tree.apply([frame(1, f32::NAN, How::Now)]),
        Err(ApplyError::NonFiniteProperty(PropKind::Frame))
    ));
    tree.apply([frame(1, f32::MAX, How::Now)]).unwrap();
    assert_eq!(
        tree.model(NodeId(1), PropKind::Frame).unwrap(),
        Prop::Frame(Rect::new(MAX_COORD, 0.0, 100.0, 100.0))
    );
}

#[test]
fn a_retarget_starts_from_the_seen_value_and_velocity() {
    let mut tree = Tree::new();
    tree.apply([create(1), frame(1, 0.0, How::Now)]).unwrap();
    tree.apply([frame(
        1,
        100.0,
        How::Animate {
            kind: ChangeKind::Move,
            velocity: Velocity::ZERO,
            delay: Duration::ZERO,
            tag: Tag(1),
        },
    )])
    .unwrap();
    tree.tick(Duration::from_millis(80)).unwrap();
    let seen = tree.shown(NodeId(1), PropKind::Frame).unwrap();
    tree.apply([frame(
        1,
        200.0,
        How::Animate {
            kind: ChangeKind::Move,
            velocity: Velocity::ZERO,
            delay: Duration::ZERO,
            tag: Tag(2),
        },
    )])
    .unwrap();
    assert_eq!(tree.shown(NodeId(1), PropKind::Frame).unwrap(), seen);
}

#[test]
fn backwards_time_is_rejected_and_a_huge_gap_settles() {
    let mut tree = Tree::new();
    tree.apply([
        create(1),
        frame(
            1,
            100.0,
            How::Animate {
                kind: ChangeKind::Move,
                velocity: Velocity::ZERO,
                delay: Duration::ZERO,
                tag: Tag(1),
            },
        ),
    ])
    .unwrap();
    assert_eq!(tree.tick(Duration::from_secs(1)), Ok(()));
    let before = tree.flatten();
    assert!(matches!(
        tree.tick(Duration::from_millis(500)),
        Err(TickError::TimeWentBackwards { .. })
    ));
    assert_eq!(tree.flatten(), before);
    tree.tick(Duration::from_secs(100)).unwrap();
    assert_eq!(
        tree.model(NodeId(1), PropKind::Frame),
        tree.shown(NodeId(1), PropKind::Frame)
    );
}

#[test]
fn departing_nodes_are_bounded_and_removed_after_motion() {
    let mut tree = Tree::new();
    for id in 1..=MAX_DEPARTING as u64 {
        tree.apply([create(id)]).unwrap();
        tree.apply([frame(
            id,
            100.0,
            How::Animate {
                kind: ChangeKind::Close,
                velocity: Velocity::ZERO,
                delay: Duration::ZERO,
                tag: Tag(id),
            },
        )])
        .unwrap();
        tree.apply([Change::Retire { node: NodeId(id) }]).unwrap();
    }
    assert_eq!(
        tree.apply([
            Change::Create {
                node: NodeId(1000),
                parent: ROOT,
                content: Content::Group
            },
            frame(
                1000,
                100.0,
                How::Animate {
                    kind: ChangeKind::Close,
                    velocity: Velocity::ZERO,
                    delay: Duration::ZERO,
                    tag: Tag(1000),
                },
            ),
            Change::Retire { node: NodeId(1000) },
        ]),
        Err(ApplyError::TooManyDeparting)
    );
    assert_eq!(tree.flatten().len(), MAX_DEPARTING + 1);
    tree.tick(Duration::from_secs(1)).unwrap();
    assert_eq!(tree.flatten().len(), 1);
}

#[test]
fn send_sync_and_reduce_motion_are_safe() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Tree>();
    let config = MotionConfig {
        reduce_motion: true,
        ..MotionConfig::default()
    };
    let mut tree = Tree::with_motion(config);
    tree.apply([
        create(1),
        frame(
            1,
            10.0,
            How::Animate {
                kind: ChangeKind::Move,
                velocity: Velocity::ZERO,
                delay: Duration::ZERO,
                tag: Tag(7),
            },
        ),
    ])
    .unwrap();
    assert_eq!(
        tree.model(NodeId(1), PropKind::Frame),
        tree.shown(NodeId(1), PropKind::Frame)
    );
}
