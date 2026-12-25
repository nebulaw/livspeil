// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Trajectory tests: a ticked motion must equal the evaluator sampled once
//! from the motion's origin, however the clock is stepped, interrupted or
//! paused.

use std::time::Duration;

use livspeil_ui_layout::Rect;
use livspeil_ui_theme::{
    Interrupt, Motion, MotionConfig, MotionProfile, MotionSpec, PropertyKind, SpringSpec, Style,
};

use super::*;

const PROFILES: [&str; 4] = ["snappy", "fluid", "calm", "spring"];
const STEP: Duration = Duration::from_millis(16);
const START: Rect = Rect::new(0.0, 0.0, 100.0, 100.0);

fn config(profile: &str) -> MotionConfig {
    let mut config = MotionConfig {
        profile: profile.to_owned(),
        ..MotionConfig::default()
    };
    let spring = Style::Spring(SpringSpec::new(0.4, 0.6));
    config.profiles.insert(
        "spring".to_owned(),
        MotionProfile {
            micro: spring,
            standard: spring,
            large: spring,
            window: spring,
        },
    );
    config
}

fn style_of(config: &MotionConfig) -> Style {
    match config.resolve_settled(None, ChangeKind::Move.class(), PropertyKind::Movement) {
        MotionSpec::Run(style) => style,
        MotionSpec::Instant => panic!("profile should move"),
    }
}

fn go(x: f32, velocity: Option<f32>, tag: u64) -> Change {
    Change::Set {
        node: NodeId(1),
        prop: Prop::Frame(Rect::new(x, 0.0, 100.0, 100.0)),
        how: How::Animate {
            kind: ChangeKind::Move,
            velocity: velocity.map(|v| Velocity([v, 0.0, 0.0, 0.0])),
            delay: Duration::ZERO,
            tag: Tag(tag),
        },
    }
}

fn tree_at_rest(config: MotionConfig) -> Tree {
    let mut tree = Tree::with_motion(config);
    tree.apply([
        Change::Create {
            node: NodeId(1),
            parent: ROOT,
            content: Content::Group,
        },
        Change::Set {
            node: NodeId(1),
            prop: Prop::Frame(START),
            how: How::Now,
        },
    ])
    .unwrap();
    tree
}

fn seen_x(tree: &Tree) -> f32 {
    match tree.shown(NodeId(1), PropKind::Frame) {
        Some(Prop::Frame(r)) => r.x,
        other => panic!("frame expected, got {other:?}"),
    }
}

fn reference(style: Style, from: f32, velocity: f32, to: f32, t: f32) -> f32 {
    Motion {
        from: [from, 0.0, 100.0, 100.0],
        velocity: [velocity, 0.0, 0.0, 0.0],
        style,
    }
    .sample([to, 0.0, 100.0, 100.0], t, REST)
    .value[0]
}

#[test]
fn every_tick_equals_a_one_shot_sample_from_the_origin() {
    let mut saw = (false, false);
    for profile in PROFILES {
        let config = config(profile);
        let style = style_of(&config);
        saw.0 |= matches!(style, Style::Curve { .. });
        saw.1 |= matches!(style, Style::Spring(_));
        for start_velocity in [None, Some(600.0)] {
            let mut tree = tree_at_rest(config.clone());
            tree.apply([go(300.0, start_velocity, 1)]).unwrap();
            for step in 1..=90u32 {
                tree.tick(STEP * step).unwrap();
                let t = (STEP * step).as_secs_f32();
                let want = reference(style, 0.0, start_velocity.unwrap_or(0.0), 300.0, t);
                let got = seen_x(&tree);
                assert!(
                    (got - want).abs() < 1e-3,
                    "{profile} v0={start_velocity:?} step {step}: {got} != {want}"
                );
            }
        }
    }
    assert!(saw.0 && saw.1, "profiles must cover a curve and a spring");
}

#[test]
fn a_retarget_keeps_value_and_speed() {
    for profile in PROFILES {
        for moment in [2u32, 4, 6] {
            let mut tree = tree_at_rest(config(profile));
            tree.apply([go(300.0, None, 1)]).unwrap();
            for step in 1..=moment {
                tree.tick(STEP * step).unwrap();
            }
            let before = seen_x(&tree);
            let speed = tree.velocity(NodeId(1), PropKind::Frame).unwrap().0[0];
            assert!(speed.abs() > 1.0, "{profile}@{moment}: should be moving");
            tree.apply([go(-200.0, None, 2)]).unwrap();
            assert_eq!(seen_x(&tree), before, "value is continuous");
            assert_eq!(
                tree.velocity(NodeId(1), PropKind::Frame).unwrap().0[0],
                speed,
                "{profile}@{moment}: running speed seeds the new motion"
            );
            // The next frame follows the continued motion, not a restart.
            let style = style_of(&config(profile));
            tree.tick(STEP * (moment + 1)).unwrap();
            let want = reference(style, before, speed, -200.0, STEP.as_secs_f32());
            assert!((seen_x(&tree) - want).abs() < 1e-3, "{profile}@{moment}");
        }
    }
}

#[test]
fn a_nonzero_caller_velocity_replaces_the_running_one() {
    let mut tree = tree_at_rest(config("snappy"));
    tree.apply([go(300.0, None, 1)]).unwrap();
    tree.tick(STEP * 5).unwrap();
    tree.apply([go(0.0, Some(-900.0), 2)]).unwrap();
    assert_eq!(
        tree.velocity(NodeId(1), PropKind::Frame).unwrap().0[0],
        -900.0
    );
}

#[test]
fn freeze_pauses_the_clock_and_thaw_continues() {
    for profile in PROFILES {
        let config = config(profile);
        let style = style_of(&config);
        let mut tree = tree_at_rest(config);
        tree.apply([go(300.0, None, 1)]).unwrap();
        for step in 1..=4u32 {
            tree.tick(STEP * step).unwrap();
        }
        tree.apply([Change::Freeze {
            node: NodeId(1),
            frozen: true,
        }])
        .unwrap();
        let held = seen_x(&tree);
        // Frozen for a long time, far beyond the motion's length.
        tree.tick(Duration::from_secs(10)).unwrap();
        assert_eq!(seen_x(&tree), held, "{profile}: display is paused");
        tree.apply([Change::Freeze {
            node: NodeId(1),
            frozen: false,
        }])
        .unwrap();
        let thaw = tree.now();
        for step in 1..=60u32 {
            tree.tick(thaw + STEP * step).unwrap();
            let t = (STEP * (4 + step)).as_secs_f32();
            let want = reference(style, 0.0, 0.0, 300.0, t);
            assert!(
                (seen_x(&tree) - want).abs() < 1e-3,
                "{profile} step {step}: {} != {want}",
                seen_x(&tree)
            );
        }
    }
}

#[test]
fn a_motion_started_while_frozen_runs_from_its_own_start_after_thaw() {
    let mut tree = tree_at_rest(config("snappy"));
    let style = style_of(&config("snappy"));
    tree.tick(Duration::from_secs(1)).unwrap();
    tree.apply([Change::Freeze {
        node: NodeId(1),
        frozen: true,
    }])
    .unwrap();
    tree.tick(Duration::from_secs(3)).unwrap();
    tree.apply([go(300.0, None, 1)]).unwrap();
    tree.tick(Duration::from_secs(5)).unwrap();
    assert_eq!(seen_x(&tree), 0.0);
    tree.apply([Change::Freeze {
        node: NodeId(1),
        frozen: false,
    }])
    .unwrap();
    tree.tick(Duration::from_secs(5) + STEP).unwrap();
    let want = reference(style, 0.0, 0.0, 300.0, STEP.as_secs_f32());
    assert!((seen_x(&tree) - want).abs() < 1e-3);
}

fn workspace(x: f32, tag: u64, velocity: Option<Velocity>) -> Change {
    Change::Set {
        node: NodeId(1),
        prop: Prop::Frame(Rect::new(x, 0.0, 100.0, 100.0)),
        how: How::Animate {
            kind: ChangeKind::Workspace,
            velocity,
            delay: Duration::ZERO,
            tag: Tag(tag),
        },
    }
}

fn moving_to_300(kind_workspace: bool) -> Tree {
    let mut tree = tree_at_rest(config("snappy"));
    tree.apply([if kind_workspace {
        workspace(300.0, 1, None)
    } else {
        go(300.0, None, 1)
    }])
    .unwrap();
    tree.tick(STEP * 4).unwrap();
    tree
}

#[test]
fn a_workspace_retarget_lands_the_old_motion_and_starts_from_the_callers_velocity() {
    let mut tree = moving_to_300(true);
    assert!(seen_x(&tree) < 300.0);
    tree.take_events();
    tree.apply([workspace(-100.0, 2, None)]).unwrap();
    assert_eq!(seen_x(&tree), 300.0, "the old motion arrived at its model");
    assert_eq!(
        tree.velocity(NodeId(1), PropKind::Frame).unwrap().0,
        [0.0; 4]
    );
    // Arrival, not cancellation: the old motion did reach its target.
    assert_eq!(
        tree.take_events().events,
        [Event::Finished {
            node: NodeId(1),
            prop: PropKind::Frame,
            tag: Tag(1)
        }]
    );
    let released = Some(Velocity([-700.0, 0.0, 0.0, 0.0]));
    let mut tree = moving_to_300(true);
    tree.apply([workspace(-100.0, 2, released)]).unwrap();
    assert_eq!(
        tree.velocity(NodeId(1), PropKind::Frame).unwrap().0[0],
        -700.0
    );
}

#[test]
fn a_move_retarget_continues_where_a_workspace_one_jumps() {
    let mut tree = moving_to_300(false);
    let seen = seen_x(&tree);
    let speed = tree.velocity(NodeId(1), PropKind::Frame).unwrap().0[0];
    tree.take_events();
    tree.apply([go(-100.0, None, 2)]).unwrap();
    assert_eq!(seen_x(&tree), seen);
    assert_eq!(
        tree.velocity(NodeId(1), PropKind::Frame).unwrap().0[0],
        speed
    );
    assert_eq!(
        tree.take_events().events,
        [Event::Cancelled {
            node: NodeId(1),
            prop: PropKind::Frame,
            tag: Tag(1)
        }]
    );
}

#[test]
fn an_inert_node_does_not_jump_on_a_workspace_retarget() {
    let mut tree = moving_to_300(true);
    tree.apply([Change::Flags {
        node: NodeId(1),
        flags: NodeFlags::INERT,
    }])
    .unwrap();
    let seen = seen_x(&tree);
    tree.take_events();
    tree.apply([workspace(-100.0, 2, None)]).unwrap();
    assert_eq!(seen_x(&tree), seen);
    assert!(tree.velocity(NodeId(1), PropKind::Frame).unwrap().0[0] > 0.0);
    assert!(matches!(
        tree.take_events().events[..],
        [Event::Cancelled { .. }]
    ));
}

#[test]
fn some_zero_starts_from_rest_where_none_continues() {
    let mut tree = moving_to_300(false);
    tree.apply([go(-100.0, Some(0.0), 2)]).unwrap();
    assert_eq!(
        tree.velocity(NodeId(1), PropKind::Frame).unwrap().0,
        [0.0; 4]
    );
}

#[test]
fn nothing_moves_during_a_delay_so_there_is_no_velocity() {
    let mut tree = tree_at_rest(config("snappy"));
    tree.apply([Change::Set {
        node: NodeId(1),
        prop: Prop::Frame(Rect::new(300.0, 0.0, 100.0, 100.0)),
        how: How::Animate {
            kind: ChangeKind::Move,
            velocity: Some(Velocity([500.0, 0.0, 0.0, 0.0])),
            delay: Duration::from_millis(100),
            tag: Tag(1),
        },
    }])
    .unwrap();
    assert_eq!(
        tree.velocity(NodeId(1), PropKind::Frame).unwrap().0,
        [0.0; 4]
    );
    tree.tick(STEP * 3).unwrap();
    assert_eq!(seen_x(&tree), 0.0);
    assert_eq!(
        tree.velocity(NodeId(1), PropKind::Frame).unwrap().0,
        [0.0; 4]
    );
    // A retarget during the delay inherits that rest, not the release speed.
    tree.apply([go(100.0, None, 2)]).unwrap();
    assert_eq!(
        tree.velocity(NodeId(1), PropKind::Frame).unwrap().0,
        [0.0; 4]
    );
    // After the delay it moves and reports a velocity.
    let mut tree = tree_at_rest(config("snappy"));
    tree.apply([Change::Set {
        node: NodeId(1),
        prop: Prop::Frame(Rect::new(300.0, 0.0, 100.0, 100.0)),
        how: How::Animate {
            kind: ChangeKind::Move,
            velocity: None,
            delay: Duration::from_millis(32),
            tag: Tag(1),
        },
    }])
    .unwrap();
    tree.tick(STEP * 5).unwrap();
    assert!(tree.velocity(NodeId(1), PropKind::Frame).unwrap().0[0] > 0.0);
}

// ---- interrupt (D106) -------------------------------------------------

fn change_of(kind: ChangeKind, x: f32, tag: u64, grab: bool) -> Change {
    let (velocity, delay, tag) = (None, Duration::ZERO, Tag(tag));
    Change::Set {
        node: NodeId(1),
        prop: Prop::Frame(Rect::new(x, 0.0, 100.0, 100.0)),
        how: if grab {
            How::Grab {
                kind,
                velocity,
                delay,
                tag,
            }
        } else {
            How::Animate {
                kind,
                velocity,
                delay,
                tag,
            }
        },
    }
}

fn configured(toml: &str) -> MotionConfig {
    MotionConfig::parse(toml).unwrap()
}

/// A node moving to x = 300 under `config`; the second change toward -100
/// is applied by the caller. Returns the tree, what was seen and the speed.
fn running(config: MotionConfig, kind: ChangeKind) -> (Tree, f32, f32) {
    let mut tree = tree_at_rest(config);
    tree.apply([change_of(kind, 300.0, 1, false)]).unwrap();
    tree.tick(STEP * 4).unwrap();
    let speed = tree.velocity(NodeId(1), PropKind::Frame).unwrap().0[0];
    let seen = seen_x(&tree);
    assert!(seen > 0.0 && seen < 300.0 && speed > 0.0);
    tree.take_events();
    (tree, seen, speed)
}

fn assert_continued(tree: &mut Tree, seen: f32, speed: f32, why: &str) {
    assert_eq!(seen_x(tree), seen, "{why}: starts from what is seen");
    let v = tree.velocity(NodeId(1), PropKind::Frame).unwrap().0[0];
    assert_eq!(v, speed, "{why}: keeps its speed");
    assert_eq!(
        tree.take_events().events,
        [Event::Cancelled {
            node: NodeId(1),
            prop: PropKind::Frame,
            tag: Tag(1)
        }],
        "{why}"
    );
}

fn assert_finished(tree: &mut Tree, why: &str) {
    assert_eq!(seen_x(tree), 300.0, "{why}: the old motion landed");
    assert_eq!(
        tree.velocity(NodeId(1), PropKind::Frame).unwrap().0,
        [0.0; 4],
        "{why}"
    );
    assert_eq!(
        tree.take_events().events,
        [Event::Finished {
            node: NodeId(1),
            prop: PropKind::Frame,
            tag: Tag(1)
        }],
        "{why}"
    );
}

#[test]
fn every_kind_obeys_every_setting_and_the_builtin() {
    for kind in ChangeKind::ALL {
        let name = kind.name();
        let builtin = kind.builtin_interrupt() == Interrupt::Finish;
        let cases = [
            ("builtin", MotionConfig::default(), builtin),
            ("all=finish", configured("interrupt = \"finish\""), true),
            (
                "all=continue",
                configured("interrupt = \"continue\""),
                false,
            ),
            (
                "kind=finish",
                configured(&format!("[changes.{name}]\ninterrupt = \"finish\"")),
                true,
            ),
            (
                "kind=continue",
                configured(&format!("[changes.{name}]\ninterrupt = \"continue\"")),
                false,
            ),
        ];
        for (label, config, finish) in cases {
            let why = format!("{name} {label}");
            let (mut tree, seen, speed) = running(config, kind);
            tree.apply([change_of(kind, -100.0, 2, false)]).unwrap();
            if finish {
                assert_finished(&mut tree, &why);
            } else {
                assert_continued(&mut tree, seen, speed, &why);
            }
        }
    }
}

#[test]
fn the_kind_of_the_new_change_decides() {
    // Running as a move; the new change is a workspace switch: it finishes.
    let (mut tree, ..) = running(MotionConfig::default(), ChangeKind::Move);
    tree.apply([change_of(ChangeKind::Workspace, -100.0, 2, false)])
        .unwrap();
    assert_finished(&mut tree, "move then workspace");
    // Running as a workspace switch; the new change is a move: it continues.
    let (mut tree, seen, speed) = running(MotionConfig::default(), ChangeKind::Workspace);
    tree.apply([change_of(ChangeKind::Move, -100.0, 2, false)])
        .unwrap();
    assert_continued(&mut tree, seen, speed, "workspace then move");
}

#[test]
fn a_grab_always_continues_even_where_the_rule_finishes() {
    for config in [
        MotionConfig::default(),
        configured("interrupt = \"finish\""),
        configured("[changes.workspace]\ninterrupt = \"finish\""),
    ] {
        let (mut tree, seen, speed) = running(config, ChangeKind::Workspace);
        tree.apply([change_of(ChangeKind::Workspace, -100.0, 2, true)])
            .unwrap();
        assert_continued(&mut tree, seen, speed, "grab");
    }
}

#[test]
fn a_grab_with_a_release_velocity_replaces_the_running_one() {
    let (mut tree, seen, _) = running(MotionConfig::default(), ChangeKind::Workspace);
    tree.apply([Change::Set {
        node: NodeId(1),
        prop: Prop::Frame(Rect::new(-100.0, 0.0, 100.0, 100.0)),
        how: How::Grab {
            kind: ChangeKind::Workspace,
            velocity: Some(Velocity([-700.0, 0.0, 0.0, 0.0])),
            delay: Duration::ZERO,
            tag: Tag(2),
        },
    }])
    .unwrap();
    assert_eq!(seen_x(&tree), seen, "not landed first");
    assert_eq!(
        tree.velocity(NodeId(1), PropKind::Frame).unwrap().0[0],
        -700.0
    );
}

#[test]
fn a_person_setting_for_one_kind_beats_their_setting_for_all() {
    let config = configured("interrupt = \"finish\"\n[changes.move]\ninterrupt = \"continue\"");
    let (mut tree, seen, speed) = running(config.clone(), ChangeKind::Move);
    tree.apply([change_of(ChangeKind::Move, -100.0, 2, false)])
        .unwrap();
    assert_continued(&mut tree, seen, speed, "kind beats all");
    let (mut tree, ..) = running(config, ChangeKind::Resize);
    tree.apply([change_of(ChangeKind::Resize, -100.0, 2, false)])
        .unwrap();
    assert_finished(&mut tree, "all beats the built-in for another kind");
    // Their setting for all also beats the built-in finish of a workspace.
    let (mut tree, seen, speed) = running(
        configured("interrupt = \"continue\""),
        ChangeKind::Workspace,
    );
    tree.apply([change_of(ChangeKind::Workspace, -100.0, 2, false)])
        .unwrap();
    assert_continued(&mut tree, seen, speed, "all beats the built-in kind");
}

#[test]
fn an_inert_node_never_jumps_whatever_the_setting() {
    let (mut tree, seen, speed) = running(configured("interrupt = \"finish\""), ChangeKind::Move);
    tree.apply([Change::Flags {
        node: NodeId(1),
        flags: NodeFlags::INERT,
    }])
    .unwrap();
    tree.take_events();
    tree.apply([change_of(ChangeKind::Move, -100.0, 2, false)])
        .unwrap();
    assert_continued(&mut tree, seen, speed, "inert");
}

#[test]
fn a_new_config_changes_the_rule_for_later_changes() {
    let (mut tree, ..) = running(MotionConfig::default(), ChangeKind::Workspace);
    tree.set_motion(configured("[changes.workspace]\ninterrupt = \"continue\""));
    let seen = seen_x(&tree);
    tree.apply([change_of(ChangeKind::Workspace, -100.0, 2, false)])
        .unwrap();
    assert_eq!(seen_x(&tree), seen);
}

#[test]
fn a_failed_batch_after_a_finishing_change_leaves_the_old_motion_untouched() {
    let (mut tree, seen, speed) = running(MotionConfig::default(), ChangeKind::Workspace);
    let tick_before = tree.shown(NodeId(1), PropKind::Frame);
    let bad = Change::Set {
        node: NodeId(1),
        prop: Prop::Frame(Rect::new(0.0, 0.0, 100.0, 100.0)),
        how: How::Animate {
            kind: ChangeKind::Move,
            velocity: None,
            delay: Duration::MAX,
            tag: Tag(3),
        },
    };
    let result = tree.apply([change_of(ChangeKind::Workspace, -100.0, 2, false), bad]);
    assert_eq!(result, Err(ApplyError::InvalidMotion));
    assert_eq!(tree.shown(NodeId(1), PropKind::Frame), tick_before);
    assert_eq!(seen_x(&tree), seen);
    assert_eq!(
        tree.velocity(NodeId(1), PropKind::Frame).unwrap().0[0],
        speed
    );
    assert!(tree.take_events().events.is_empty(), "no Finished queued");
    // The old motion still runs to its original target.
    tree.tick(STEP * 200).unwrap();
    assert_eq!(seen_x(&tree), 300.0);
}

#[test]
fn finish_with_nothing_running_is_a_plain_start() {
    let mut tree = tree_at_rest(configured("interrupt = \"finish\""));
    tree.apply([change_of(ChangeKind::Move, 300.0, 1, false)])
        .unwrap();
    assert_eq!(seen_x(&tree), 0.0);
    assert_eq!(
        tree.velocity(NodeId(1), PropKind::Frame).unwrap().0,
        [0.0; 4]
    );
    assert!(tree.take_events().events.is_empty());
}

#[test]
fn a_grab_on_an_inert_node_continues() {
    let (mut tree, seen, speed) = running(MotionConfig::default(), ChangeKind::Workspace);
    tree.apply([Change::Flags {
        node: NodeId(1),
        flags: NodeFlags::INERT,
    }])
    .unwrap();
    tree.take_events();
    tree.apply([change_of(ChangeKind::Workspace, -100.0, 2, true)])
        .unwrap();
    assert_continued(&mut tree, seen, speed, "inert grab");
}
