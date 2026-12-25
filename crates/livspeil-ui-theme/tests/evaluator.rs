// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The motion evaluator: continuity, arrival, overshoot and hostile input.

use std::time::Duration;

use livspeil_ui_theme::{Easing, MAX_MOTION_SECONDS, Motion, Rest, Sample, SpringSpec, Style};
use proptest::prelude::*;

const REST: Rest = Rest::of(1e-3);

fn curve(seconds: f32, easing: Easing) -> Style {
    Style::Curve {
        duration: seconds,
        easing,
    }
}

fn spring(response: f32, damping: f32) -> Style {
    Style::Spring(SpringSpec::new(response, damping))
}

fn motion(from: f32, velocity: f32, style: Style) -> Motion<[f32; 1]> {
    Motion {
        from: [from],
        velocity: [velocity],
        style,
    }
}

fn at(m: Motion<[f32; 1]>, to: f32, t: f32) -> Sample<[f32; 1]> {
    m.sample([to], t, REST)
}

const EASE: Easing = Easing::CubicBezier(0.2, 0.8, 0.2, 1.0);

fn styles() -> impl Strategy<Value = Style> {
    let easings = prop_oneof![
        Just(Easing::Linear),
        Just(Easing::EaseIn),
        Just(Easing::EaseOut),
        Just(Easing::EaseInOut),
        Just(EASE),
        Just(Easing::Settle),
    ];
    prop_oneof![
        (0.05_f32..1.0, easings).prop_map(|(d, e)| curve(d, e)),
        (0.05_f32..1.0, 0.3_f32..2.0).prop_map(|(r, z)| spring(r, z)),
    ]
}

proptest! {
    #[test]
    fn a_retarget_keeps_value_and_speed(
        style in styles(),
        first in -500.0_f32..500.0,
        second in -500.0_f32..500.0,
        when in 0.01_f32..0.3,
    ) {
        let before = at(motion(0.0, 0.0, style), first, when);
        let next = motion(before.value[0], before.velocity[0], style);
        let start = at(next, second, 0.0);
        if !start.done {
            prop_assert_eq!(start.value, before.value);
            prop_assert_eq!(start.velocity, before.velocity);
        }
        // Just after the retarget it goes on as it was going (a curve from
        // rest takes its own first speed, so only when it was moving).
        if before.velocity[0].abs() >= REST.speed {
            // Short enough for the stiffest spring here to change little.
            let h = 1e-6;
            let soon = at(next, second, h);
            if !soon.done {
                let speed = before.velocity[0];
                let allowed = 0.02 * speed.abs() + 20.0;
                prop_assert!((soon.velocity[0] - speed).abs() < allowed,
                    "{speed} then {}", soon.velocity[0]);
            }
        }
    }

    #[test]
    fn the_velocity_is_the_slope_of_the_value(
        style in styles(),
        from in -200.0_f32..200.0,
        v in -2000.0_f32..2000.0,
        to in -200.0_f32..200.0,
        t in 0.005_f32..0.5,
        resting in any::<bool>(),
    ) {
        let m = motion(from, if resting { 0.0 } else { v }, style);
        let h = 2e-4;
        let (a, mid, b) = (at(m, to, t - h), at(m, to, t), at(m, to, t + h));
        if !a.done && !b.done {
            let slope = (b.value[0] - a.value[0]) / (2.0 * h);
            let allowed = 0.03 * mid.velocity[0].abs() + 60.0;
            prop_assert!((slope - mid.velocity[0]).abs() < allowed,
                "slope {slope}, said {}", mid.velocity[0]);
        }
    }

    #[test]
    fn every_motion_arrives_exactly_and_still(
        style in styles(),
        from in -1e4_f32..1e4,
        v in -1e5_f32..1e5,
        to in -1e4_f32..1e4,
    ) {
        let end = at(motion(from, v, style), to, MAX_MOTION_SECONDS);
        prop_assert!(end.done);
        prop_assert_eq!(end.value, [to]);
        prop_assert_eq!(end.velocity, [0.0]);
    }

    /// Fast toward the target, but not so fast that the duration would go
    /// under its floor: it closes in without ever passing.
    #[test]
    fn a_continuing_curve_does_not_pass_its_target(
        distance in 1.0_f32..1000.0,
        // Speed as a multiple of distance / duration; 12 is the floor's edge.
        push in 0.1_f32..12.0,
        duration in 0.05_f32..1.0,
        down in any::<bool>(),
    ) {
        let to = if down { -distance } else { distance };
        let m = motion(0.0, push * to / duration, curve(duration, EASE));
        let mut last = 0.0_f32;
        for i in 1..=200 {
            let s = at(m, to, duration * i as f32 / 200.0);
            let x = s.value[0];
            prop_assert!(x.abs() <= distance * (1.0 + 1e-5), "passed: {x} of {to}");
            prop_assert!(x.abs() >= last - distance * 1e-5, "went back");
            last = x.abs();
        }
        prop_assert!(at(m, to, duration).done);
    }

    /// The same for a curve that settles: from any speed up to the floor's
    /// edge, toward its target or away from it, it never passes.
    #[test]
    fn a_settling_curve_does_not_pass_its_target(
        distance in 1.0_f32..1000.0,
        push in -200.0_f32..45.0,
        duration in 0.05_f32..1.0,
    ) {
        let m = motion(0.0, push * distance / duration, curve(duration, Easing::Settle));
        for i in 1..=200 {
            let x = at(m, distance, duration * i as f32 / 200.0).value[0];
            prop_assert!(x <= distance * (1.0 + 1e-5), "passed: {x} of {distance}");
        }
        prop_assert!(at(m, distance, duration).done);
    }

    #[test]
    fn moving_away_turns_without_passing_the_target(
        distance in 1.0_f32..1000.0,
        speed in 1.0_f32..5000.0,
        duration in 0.05_f32..1.0,
    ) {
        let m = motion(0.0, -speed, curve(duration, EASE));
        // Early enough that its own speed still outweighs the curve's pull,
        // even at the shortest duration.
        let shortest = duration * 0.25;
        let early = (speed * shortest * shortest / (6.0 * distance)).min(duration * 0.01);
        prop_assert!(at(m, distance, early).value[0] < 0.0);
        for i in 1..=200 {
            let x = at(m, distance, duration * i as f32 / 200.0).value[0];
            prop_assert!(x <= distance * (1.0 + 1e-5), "passed: {x}");
        }
    }

    #[test]
    fn no_input_gives_a_number_that_is_not_finite(
        from in any::<f32>(), v in any::<f32>(), to in any::<f32>(),
        t in any::<f32>(), a in any::<f32>(), b in any::<f32>(),
        curved in any::<bool>(),
    ) {
        let style = if curved {
            curve(a, Easing::CubicBezier(b, a, b, v))
        } else {
            spring(a, b)
        };
        let s = at(motion(from, v, style), to, t);
        prop_assert!(s.velocity[0].is_finite(), "velocity {:?}", s);
        prop_assert!(s.value[0].is_finite() || !to.is_finite(), "value {:?}", s);
    }
}

#[test]
fn an_away_release_keeps_its_first_visible_frame() {
    let from = 112.24;
    let target = 110.4;
    let m = motion(from, 387.96826, curve(0.1, EASE));
    let first = at(m, target, 1.0 / 60.0);
    assert!(
        first.value[0] > from,
        "release turned before first frame: {first:?}"
    );
}

#[test]
fn a_fast_curve_shortens_and_stops_at_a_quarter() {
    let style = curve(0.4, Easing::Linear);
    // 3 * 100 / 1500 = 0.2 s.
    let m = motion(0.0, 1500.0, style);
    assert!(!at(m, 100.0, 0.19).done);
    assert!(at(m, 100.0, 0.21).done);
    // Far faster: the floor is 0.1 s.
    let m = motion(0.0, 100_000.0, style);
    assert!(!at(m, 100.0, 0.09).done);
    assert!(at(m, 100.0, 0.11).done);
}

#[test]
fn no_distance_with_speed_is_a_bump() {
    // With no distance it takes a quarter of the duration.
    let m = motion(10.0, 600.0, curve(0.3, EASE));
    let peak = at(m, 10.0, 0.025);
    assert!(!peak.done && peak.value[0] > 16.0, "{peak:?}");
    let end = at(m, 10.0, 0.075);
    assert!(end.done);
    assert_eq!(end.value, [10.0]);
}

#[test]
fn a_curve_from_rest_is_the_easing() {
    let m = motion(100.0, 0.0, curve(0.2, EASE));
    for i in 1..20 {
        let p = i as f32 / 20.0;
        let x = at(m, 300.0, 0.2 * p).value[0];
        assert!((x - (100.0 + 200.0 * EASE.apply(p))).abs() < 1e-3);
    }
}

#[test]
fn the_duration_is_continuous_as_the_distance_crosses_zero() {
    for t in [0.01, 0.03, 0.08, 0.15] {
        for velocity in [1000.0, -1000.0] {
            let m = motion(0.0, velocity, curve(0.2, EASE));
            let zero = at(m, 0.0, t);
            for near in [1e-6, -1e-6] {
                let s = at(m, near, t);
                assert_eq!(s.done, zero.done, "t {t}, distance {near}");
                assert!(
                    (s.value[0] - zero.value[0]).abs() < 1e-3,
                    "t {t}, distance {near}: {s:?} against {zero:?}"
                );
            }
        }
    }
}

#[test]
fn a_vector_takes_one_duration_from_its_dominant_motion() {
    // x travels most (100 to go at 3000/s): it sets about 3 * 100 / 3000 =
    // 0.1 s. y, at rest, follows the same clock.
    let m = Motion {
        from: [0.0, 0.0],
        velocity: [3000.0, 0.0],
        style: curve(0.2, Easing::Linear),
    };
    let mid = m.sample([100.0, 200.0], 0.05, REST);
    assert!((mid.value[1] - 100.0).abs() < 5.0, "{mid:?}");
    assert!(!m.sample([100.0, 200.0], 0.099, REST).done);
    assert!(m.sample([100.0, 200.0], 0.103, REST).done);
    // A lesser component that is fast for its distance passes its target and
    // comes back, by no more than 4/27 of its speed times the duration.
    let m = Motion {
        velocity: [3000.0, 300.0],
        ..m
    };
    let mut furthest = 0.0_f32;
    for i in 1..100 {
        let s = m.sample([100.0, 1.0], 0.001 * i as f32, REST);
        furthest = furthest.max(s.value[1]);
    }
    assert!(furthest > 1.0, "{furthest}");
    assert!(furthest <= 1.0 + 4.0 / 27.0 * 300.0 * 0.11, "{furthest}");
}

#[test]
fn a_creeping_component_does_not_rush_the_others() {
    let m = Motion {
        from: [0.0, 0.0],
        velocity: [0.0, 1.0],
        style: curve(0.2, Easing::Linear),
    };
    assert!(!m.sample([100.0, 0.0], 0.19, REST).done);
}

#[test]
fn a_retarget_along_a_line_stays_on_it() {
    let m = Motion {
        from: [10.0, 20.0, 30.0, 40.0],
        velocity: [1500.0, 3000.0, -750.0, 0.0],
        style: curve(0.3, EASE),
    };
    let to = [110.0, 220.0, -20.0, 40.0];
    for i in 1..30 {
        let s = m.sample(to, 0.01 * i as f32, REST);
        let part = |k: usize| (s.value[k] - m.from[k]) / (to[k] - m.from[k]);
        assert!((part(0) - part(1)).abs() < 1e-5, "{s:?}");
        assert!((part(0) - part(2)).abs() < 1e-5, "{s:?}");
        assert_eq!(s.value[3], 40.0);
    }
}

#[test]
fn a_vector_at_rest_and_one_moving() {
    let m = Motion {
        from: [0.0, 5.0],
        velocity: [0.0, 0.0],
        style: curve(0.2, Easing::Linear),
    };
    let mid = m.sample([10.0, 5.0], 0.1, REST);
    assert_eq!(mid.value, [5.0, 5.0]);
    assert!(!mid.done);
    // One moving component puts all of them on the continuing path.
    let m = Motion {
        velocity: [0.0, 1.0],
        ..m
    };
    let quarter = m.sample([10.0, 5.0], 0.05, REST).value[0];
    assert!((quarter - 10.0 * 0.15625).abs() < 1e-4, "{quarter}");
}

#[test]
fn hostile_times_and_styles() {
    let style = curve(0.2, Easing::Linear);
    let m = motion(0.0, 0.0, style);
    // Before the start, and a time that is not a number: not moved yet.
    for t in [-1.0, f32::NEG_INFINITY, f32::NAN, 0.0] {
        let s = at(m, 10.0, t);
        assert_eq!((s.value, s.done), ([0.0], false), "t = {t}");
    }
    assert!(at(m, 10.0, f32::INFINITY).done);
    for seconds in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        for style in [curve(seconds, EASE), spring(seconds, 1.0)] {
            assert!(style.is_instant(), "{style:?}");
            let s = at(motion(0.0, 50.0, style), 10.0, 0.0);
            assert_eq!((s.value, s.done), ([10.0], true), "{style:?}");
        }
    }
    // Huge but finite: still over by the cap.
    for style in [curve(1e30, EASE), spring(1e30, 1e30), spring(1.0, f32::NAN)] {
        assert!(at(motion(0.0, 0.0, style), 10.0, MAX_MOTION_SECONDS).done);
    }
    // A distance that overflows arrives at once.
    let s = at(motion(f32::MAX, 0.0, style), f32::MIN, 0.1);
    assert_eq!((s.value, s.done), ([f32::MIN], true));
}

#[test]
fn styles_scale_and_settle() {
    let c = Style::curve(Duration::from_millis(200), Easing::Linear);
    assert_eq!(c.at_speed(2.0), curve(0.1, Easing::Linear));
    assert_eq!(
        curve(0.2, Easing::CubicBezier(0.3, 1.6, 0.6, -0.4)).without_overshoot(),
        curve(0.2, Easing::CubicBezier(0.3, 1.0, 0.6, 0.0))
    );
    assert_eq!(spring(0.2, 0.5).without_overshoot(), spring(0.2, 1.0));
}

#[test]
fn a_vertical_tangent_has_a_finite_slope() {
    let e = Easing::CubicBezier(0.0, 1.0, 0.0, 1.0);
    assert!(e.slope(0.0).is_finite() && e.slope(0.0) > 1.0);
    assert!(
        Easing::CubicBezier(1.0, 0.0, 1.0, 1.0)
            .slope(1.0)
            .is_finite()
    );
}

/// Windows move as they did before they were on the scene (A58, A104, the
/// owner): then on a spring that never overshoots, with the `large` time as
/// its response. Also when a motion takes over another, turns round or starts
/// from a throw: it is no slower than one from rest.
#[test]
fn windows_move_as_the_spring_they_had() {
    use livspeil_ui_theme::{MotionProfile, spring_step};
    let way = 1000.0_f32;
    for (profile, response) in [
        (MotionProfile::SNAPPY, 0.24_f32),
        (MotionProfile::FLUID, 0.34),
        (MotionProfile::CALM, 0.42),
    ] {
        let omega = std::f32::consts::TAU / response;
        // At rest, turning round, thrown away from home, and overtaken by a
        // change that sends it further the same way.
        for speed in [0.0, 0.5, -500.0, -4000.0, 1500.0] {
            let motion = Motion {
                from: [0.0],
                velocity: [speed],
                style: profile.window,
            };
            for ms in 0..1000_u16 {
                let t = f32::from(ms) / 1000.0;
                let now = motion.sample([way], t, Rest::of(0.001)).value[0];
                let (left, _) = spring_step(-way, speed, t, omega, 1.0);
                let before = way + left;
                // Half a percent of the way: the lengths are round numbers.
                assert!(
                    (now - before).abs() < 0.005 * way,
                    "from {speed} px/s, {ms} ms: {now}, was {before}"
                );
            }
        }
    }
}
