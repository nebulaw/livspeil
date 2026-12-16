// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Trajectory tests: a ticked motion must equal the evaluator sampled once
//! from the motion's origin, however the clock is stepped, interrupted or
//! paused.

use std::time::Duration;

use livspeil_ui_layout::Rect;
use livspeil_ui_theme::{
    Motion, MotionClass, MotionConfig, MotionProfile, MotionSpec, PropertyKind, SpringSpec, Style,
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
        },
    );
    config
}

fn style_of(config: &MotionConfig) -> Style {
    match config.resolve_settled(None, MotionClass::Standard, PropertyKind::Movement) {
        MotionSpec::Run(style) => style,
        MotionSpec::Instant => panic!("profile should move"),
    }
}

fn go(x: f32, velocity: f32, tag: u64) -> Change {
    Change::Set {
        node: NodeId(1),
        prop: Prop::Frame(Rect::new(x, 0.0, 100.0, 100.0)),
        how: How::Animate {
            kind: ChangeKind::Move,
            velocity: Velocity([velocity, 0.0, 0.0, 0.0]),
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
        for start_velocity in [0.0, 600.0] {
            let mut tree = tree_at_rest(config.clone());
            tree.apply([go(300.0, start_velocity, 1)]).unwrap();
            for step in 1..=90u32 {
                tree.tick(STEP * step).unwrap();
                let t = (STEP * step).as_secs_f32();
                let want = reference(style, 0.0, start_velocity, 300.0, t);
                let got = seen_x(&tree);
                assert!(
                    (got - want).abs() < 1e-3,
                    "{profile} v0={start_velocity} step {step}: {got} != {want}"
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
            tree.apply([go(300.0, 0.0, 1)]).unwrap();
            for step in 1..=moment {
                tree.tick(STEP * step).unwrap();
            }
            let before = seen_x(&tree);
            let speed = tree.velocity(NodeId(1), PropKind::Frame).unwrap().0[0];
            assert!(speed.abs() > 1.0, "{profile}@{moment}: should be moving");
            tree.apply([go(-200.0, 0.0, 2)]).unwrap();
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
    tree.apply([go(300.0, 0.0, 1)]).unwrap();
    tree.tick(STEP * 5).unwrap();
    tree.apply([go(0.0, -900.0, 2)]).unwrap();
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
        tree.apply([go(300.0, 0.0, 1)]).unwrap();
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
    tree.apply([go(300.0, 0.0, 1)]).unwrap();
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
