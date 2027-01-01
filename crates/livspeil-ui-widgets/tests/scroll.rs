// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! ScrollView physics and behavior, VirtualList.

mod common;

use std::time::Duration;

use common::{find, host_sized, pointer, wait};
use livspeil_ui_core::{
    Element, InputEvent, Modifiers, PointerKind, Render, ScrollDelta, ScrollGesture,
    SemanticRequest, TestHost, View, ViewContext, div, text,
};
use livspeil_ui_layout::{Point, Rect, Size, Vec2};
use livspeil_ui_theme::{MotionClass, MotionConfig, MotionSpec, PropertyKind, SpringSpec, Style};
use livspeil_ui_widgets::{
    Button, ScrollAxis, ScrollPhysics, ScrollView, Scroller, VirtualList, rubber_band,
    visible_range,
};

const DT: f32 = 1.0 / 60.0;

fn spring() -> MotionSpec {
    MotionSpec::Run(Style::Spring(SpringSpec::new(0.16, 0.86)))
}

/// A scroller with a 200 px viewport over 1000 px of content.
fn scroller() -> Scroller {
    let mut s = Scroller::new(ScrollAxis::Vertical);
    s.set_sizes(Size::new(100.0, 200.0), Size::new(100.0, 1000.0));
    s
}

/// A trackpad flick: `n` deltas of `dy` px, one frame apart, starting at `t0`.
fn flick(s: &mut Scroller, p: &ScrollPhysics, dy: f32, n: u64, t0: u64) -> u64 {
    let mut t = t0;
    for _ in 0..n {
        s.pixel_scroll(
            Vec2::new(0.0, dy),
            ScrollGesture::Unknown,
            Duration::from_millis(t),
            p,
        );
        s.tick(DT, p, spring());
        t += 16;
    }
    t
}

fn run(s: &mut Scroller, p: &ScrollPhysics, spec: MotionSpec, max: usize) -> usize {
    for i in 0..max {
        if !s.tick(DT, p, spec) {
            return i;
        }
    }
    max
}

#[test]
fn momentum_continues_and_decays() {
    let p = ScrollPhysics::default();
    let mut s = scroller();
    flick(&mut s, &p, -10.0, 6, 0);
    assert!(s.is_tracking());
    let at_release = s.offset().y;
    assert!((at_release - 60.0).abs() < 1e-3, "{at_release}");
    // Release is detected after the release delay; then it glides.
    for _ in 0..5 {
        s.tick(DT, &p, spring());
    }
    assert!(s.is_gliding(), "{s:?}");
    let v0 = s.velocity().y;
    assert!(v0 > 400.0, "release velocity {v0}");
    s.tick(DT, &p, spring());
    let v1 = s.velocity().y;
    assert!(v1 < v0 && v1 > 0.0, "decays: {v0} -> {v1}");
    let frames = run(&mut s, &p, spring(), 600);
    assert!(frames < 300, "settles in {frames} frames");
    assert!(!s.is_moving());
    let end = s.offset().y;
    assert!(end > at_release + 100.0 && end <= 800.0, "glided to {end}");
}

#[test]
fn rubber_band_resists_and_returns() {
    let p = ScrollPhysics::default();
    let mut s = scroller();
    flick(&mut s, &p, 20.0, 5, 0); // pull 100 px past the top
    let o = s.offset().y;
    assert!(o < 0.0 && o > -100.0, "resisted overscroll {o}");
    assert!((o - rubber_band(-100.0, 200.0, 0.55)).abs() < 1e-3);
    let frames = run(&mut s, &p, spring(), 600);
    assert!(frames < 120, "returns in {frames} frames");
    assert_eq!(s.offset().y, 0.0);
    // Past the bottom too.
    s.jump_to(Vec2::new(0.0, 800.0));
    flick(&mut s, &p, -20.0, 5, 1000);
    assert!(s.offset().y > 800.0 && s.offset().y < 900.0);
    run(&mut s, &p, spring(), 600);
    assert_eq!(s.offset().y, 800.0);
}

#[test]
fn momentum_bounces_at_the_end() {
    let p = ScrollPhysics::default();
    let mut s = scroller();
    s.jump_to(Vec2::new(0.0, 700.0));
    flick(&mut s, &p, -15.0, 4, 0);
    let mut beyond = 0.0_f32;
    for _ in 0..600 {
        if !s.tick(DT, &p, spring()) {
            break;
        }
        beyond = beyond.max(s.offset().y - 800.0);
    }
    assert!(beyond > 1.0, "overshoots the end ({beyond})");
    assert_eq!(s.offset().y, 800.0);
}

#[test]
fn reduce_motion_has_no_overscroll_or_bounce() {
    let motion = MotionConfig {
        reduce_motion: true,
        ..MotionConfig::default()
    };
    let p = ScrollPhysics::from_motion(&motion);
    assert!(!p.rubber_band);
    let spec = motion.resolve(
        Some(livspeil_ui_widgets::SCROLL_SCOPE),
        MotionClass::Standard,
        PropertyKind::Movement,
    );
    assert_eq!(spec, MotionSpec::Instant);
    let mut s = scroller();
    flick(&mut s, &p, 20.0, 5, 0);
    assert_eq!(s.offset().y, 0.0, "no pull past the top");
    // Momentum into the end stops there.
    s.jump_to(Vec2::new(0.0, 700.0));
    flick(&mut s, &p, -15.0, 4, 1000);
    for _ in 0..600 {
        assert!(s.offset().y <= 800.0);
        if !s.tick(DT, &p, spec) {
            break;
        }
    }
    assert_eq!(s.offset().y, 800.0);
    // Animated scrolls jump.
    s.scroll_to(Vec2::new(0.0, 100.0));
    s.tick(DT, &p, spec);
    assert_eq!(s.offset().y, 100.0);
    assert!(!s.is_moving());
}

#[test]
fn reveal_moves_minimally() {
    let mut s = scroller();
    s.jump_to(Vec2::new(0.0, 100.0));
    let r = |y: f32| livspeil_ui_layout::Rect::new(0.0, y, 100.0, 20.0);
    assert_eq!(s.reveal(r(150.0), 8.0).y, 100.0, "already visible");
    assert_eq!(s.reveal(r(400.0), 8.0).y, 400.0 + 20.0 + 8.0 - 200.0);
    assert_eq!(s.reveal(r(50.0), 8.0).y, 42.0);
    assert_eq!(s.reveal(r(990.0), 8.0).y, 800.0, "clamped");
}

#[test]
fn virtual_range_with_100k_rows() {
    let n = 100_000;
    assert_eq!(visible_range(0.0, 400.0, 20.0, n, 4), 0..24);
    let r = visible_range(1_000_000.0, 400.0, 20.0, n, 4);
    assert_eq!(r, 49_996..50_024);
    let end = visible_range(n as f32 * 20.0 - 400.0, 400.0, 20.0, n, 4);
    assert_eq!(end, 99_976..100_000);
    assert_eq!(visible_range(5e9, 400.0, 20.0, n, 4), 100_000..100_000);
    assert_eq!(visible_range(0.0, 400.0, 20.0, 0, 4), 0..0);
}

fn list_host(rows: usize) -> (TestHost, View<ScrollView>) {
    let mut out = None;
    let (h, _) = host_sized(Size::new(300.0, 400.0), |app, env| {
        let list = app.new_view(
            VirtualList::build(env, rows, 20.0, |_, i| text(format!("Row {i}")))
                .name("list")
                .label("Rows"),
        );
        out = Some(list);
        Box::new(move |_| {
            div()
                .size(300.0, 400.0)
                .child(livspeil_ui_core::Element::view(&list))
        })
    });
    (h, out.unwrap())
}

fn rows_rendered(h: &TestHost) -> usize {
    let list = find(h, "virtual-list");
    h.app.children_of(list).len()
}

#[test]
fn virtual_list_renders_only_visible_rows() {
    let (mut h, list) = list_host(100_000);
    let n = rows_rendered(&h);
    assert!(n <= 24 + 4, "{n} rows mounted");
    assert!(h.app.find("row-0").is_some());
    // Keyboard End: to the last row.
    let el = find(&h, "list");
    h.app.focus(el);
    h.key("end");
    h.run_until_idle(300);
    let off = list.read(&h.app).offset().y;
    assert_eq!(off, 100_000.0 * 20.0 - 400.0);
    assert!(h.app.find("row-99999").is_some());
    assert!(h.app.find("row-0").is_none());
    assert!(rows_rendered(&h) <= 28);
    let stats = h.last_frame().unwrap().stats;
    assert!(stats.nodes < 200, "{} nodes", stats.nodes);
    // Page up by a page minus a line.
    h.key("pageup");
    h.run_until_idle(300);
    assert_eq!(list.read(&h.app).offset().y, off - (400.0 - 40.0));
}

#[test]
fn wheel_lines_and_trackpad_pixels() {
    let (mut h, list) = list_host(1000);
    let c = Point::new(150.0, 200.0);
    pointer(
        &mut h,
        PointerKind::Scroll(ScrollDelta::Lines(Vec2::new(0.0, -2.0))),
        c,
        Modifiers::NONE,
    );
    h.run_until_idle(300);
    assert_eq!(list.read(&h.app).offset().y, 80.0);
    for _ in 0..5 {
        h.scroll(c.x, c.y, Vec2::new(0.0, -12.0));
        h.step();
    }
    assert!(list.read(&h.app).scroller().is_tracking());
    assert!(list.read(&h.app).bars_visible());
    h.run_until_idle(600);
    let off = list.read(&h.app).offset().y;
    assert!(off > 80.0 + 60.0, "momentum carried it further: {off}");
    // Bars fade after the linger time once idle.
    wait(&mut h, 1200);
    h.run_until_idle(100);
    assert!(!list.read(&h.app).bars_visible());
    // Ctrl+scroll is not consumed.
    h.app
        .dispatch(InputEvent::Pointer(livspeil_ui_core::PointerEvent {
            kind: PointerKind::Scroll(ScrollDelta::Pixels(
                Vec2::new(0.0, -50.0),
                ScrollGesture::Unknown,
            )),
            position: c,
            modifiers: Modifiers {
                ctrl: true,
                ..Modifiers::NONE
            },
            time: h.now(),
        }));
    h.run_until_idle(300);
    assert_eq!(list.read(&h.app).offset().y, off);
}

#[test]
fn focus_and_a11y_scroll_into_view() {
    let mut out = None;
    let (mut h, _) = host_sized(Size::new(300.0, 300.0), |app, env| {
        let sv = app.new_view(
            ScrollView::new(env, |app, _| {
                let theme = app.theme().clone();
                let mut col = div().flex_col().gap(8.0).p(8.0);
                for i in 0..20 {
                    col = col.child(Button::new(format!("B{i}")).render(&theme));
                }
                col
            })
            .name("sv")
            .focusable(false),
        );
        out = Some(sv);
        Box::new(move |_| {
            div()
                .size(300.0, 200.0)
                .child(livspeil_ui_core::Element::view(&sv))
        })
    });
    let sv = out.unwrap();
    for _ in 0..10 {
        h.key("tab");
    }
    h.run_until_idle(300);
    let focused = h.app.focused().unwrap();
    assert_eq!(h.app.label(focused).as_deref(), Some("button:B9"));
    let off = sv.read(&h.app).offset().y;
    assert!(off > 100.0, "scrolled to the focused button: {off}");
    let b = h.app.bounds(focused).unwrap();
    let vp = h.app.bounds(find(&h, "sv")).unwrap();
    let shown = b.y - off;
    assert!(shown >= vp.y && shown + b.height <= vp.bottom(), "{shown}");
    // Assistive technology: scroll B0 into view.
    let b0 = find(&h, "button:B0");
    let handled = h
        .app
        .perform_semantic_action(b0, SemanticRequest::ScrollIntoView)
        .unwrap();
    assert!(handled);
    h.run_until_idle(300);
    assert_eq!(sv.read(&h.app).offset().y, 0.0);
}

/// What macOS sends after a hard flick into the end of a list: the finger
/// events, then the OS's own momentum events (decaying deltas) for a second
/// or more, all as pixel deltas one frame apart.
fn os_momentum_into_the_end(s: &mut Scroller, p: &ScrollPhysics) -> u64 {
    let mut t = 0;
    let mut dy = -40.0_f32;
    for _ in 0..80 {
        s.pixel_scroll(
            Vec2::new(0.0, dy),
            ScrollGesture::Unknown,
            Duration::from_millis(t),
            p,
        );
        s.tick(DT, p, spring());
        dy *= 0.95;
        t += 16;
    }
    t
}

#[test]
fn hard_flick_into_the_end_has_bounded_overscroll_and_springs_back() {
    let p = ScrollPhysics::default();
    let mut s = scroller();
    s.jump_to(Vec2::new(0.0, 800.0));
    os_momentum_into_the_end(&mut s, &p);
    // The stretch never exceeds the rubber-band of the limit.
    let cap = 800.0 + rubber_band(200.0 * p.overscroll_limit, 200.0, 0.55);
    assert!(s.offset().y <= cap + 1e-3, "{} > {cap}", s.offset().y);
    // Dropped momentum events do not hold it stretched: a pause lets it
    // return quickly.
    let frames = run(&mut s, &p, spring(), 600);
    assert!(frames < 120, "returns in {frames} frames");
    assert_eq!(s.offset().y, 800.0);
}

#[test]
fn reversing_after_a_hard_flick_responds_immediately() {
    let p = ScrollPhysics::default();
    let mut s = scroller();
    s.jump_to(Vec2::new(0.0, 800.0));
    let t = os_momentum_into_the_end(&mut s, &p);
    let stretched = s.offset().y;
    assert!(stretched > 800.0);
    // The user scrolls back up at once, 15 px per event.
    flick(&mut s, &p, 15.0, 6, t);
    let y = s.offset().y;
    assert!(
        y < stretched - 20.0,
        "already moving back: {y} (was {stretched})"
    );
    // Keep going: after 12 events (180 px of finger travel) it is back
    // inside the list and following the finger.
    flick(&mut s, &p, 15.0, 6, t + 100);
    assert!(s.offset().y < 800.0, "{}", s.offset().y);
}

#[test]
fn slow_pulls_below_the_limit_are_unchanged() {
    let p = ScrollPhysics::default();
    let mut s = scroller();
    flick(&mut s, &p, 20.0, 5, 0); // 100 px: below the 120 px limit
    assert!(s.is_tracking());
    assert!((s.offset().y - rubber_band(-100.0, 200.0, 0.55)).abs() < 1e-3);
}

/// Ten rows of 40 px, rendered by a view of their own.
struct Rows;

impl Render for Rows {
    fn render(&mut self, _cx: &mut ViewContext<'_, Self>) -> Element {
        let mut rows = div().flex_col().w_full().h(400.0);
        for i in 0..10 {
            rows = rows.child(div().key(format!("r{i}")).name(format!("r{i}")).h(40.0));
        }
        rows
    }
}

#[test]
fn content_that_is_a_view_scrolls_like_any_other() {
    let mut out = None;
    let (mut h, _) = host_sized(Size::new(200.0, 100.0), |app, env| {
        let rows = app.new_view(Rows);
        let scroll = app.new_view(ScrollView::new(env, move |_, _| Element::view(&rows)));
        out = Some(scroll);
        Box::new(move |_| div().w_full().h_full().child(Element::view(&scroll)))
    });
    let scroll = out.unwrap();
    h.run_until_idle(100);
    let top = |h: &TestHost| h.app.visual_bounds(find(h, "r5")).unwrap().y;
    assert!((top(&h) - 200.0).abs() < 0.5);
    ScrollView::jump_into_view(scroll, &mut h.app, Rect::new(0.0, 200.0, 1.0, 40.0));
    h.run_until_idle(100);
    // Just far enough: the row ends at the bottom of the view.
    assert!((top(&h) - 60.0).abs() < 0.5, "{}", top(&h));
}

fn curve(seconds: f32) -> MotionSpec {
    MotionSpec::Run(Style::Curve {
        duration: seconds,
        easing: livspeil_ui_core::Easing::EaseInOut,
    })
}

#[test]
fn the_same_target_again_does_not_restart_a_curve() {
    let p = ScrollPhysics::default();
    let (mut left_alone, mut repeated) = (scroller(), scroller());
    let target = Vec2::new(0.0, 200.0);
    left_alone.scroll_to(target);
    repeated.scroll_to(target);
    for frame in 0..40 {
        let moving = left_alone.tick(DT, &p, curve(0.2));
        assert_eq!(repeated.tick(DT, &p, curve(0.2)), moving, "frame {frame}");
        assert_eq!(repeated.offset(), left_alone.offset(), "frame {frame}");
        if !moving {
            assert_eq!(left_alone.offset(), target);
            return;
        }
        repeated.scroll_to(target);
    }
    panic!("never arrived");
}

#[test]
fn a_fast_bounce_stays_within_the_overscroll_limit() {
    let p = ScrollPhysics::default();
    let limit = 800.0 + p.overscroll_limit * 200.0;
    for spec in [curve(0.2), curve(1.0), spring()] {
        let mut s = scroller();
        s.jump_to(Vec2::new(0.0, 500.0));
        flick(&mut s, &p, -80.0, 3, 0);
        let mut furthest = 0.0_f32;
        for _ in 0..600 {
            let moving = s.tick(DT, &p, spec);
            furthest = furthest.max(s.offset().y);
            if !moving {
                break;
            }
        }
        assert!(furthest > 800.0, "no bounce: {furthest}");
        assert!(furthest <= limit, "{spec:?} went to {furthest}");
        assert_eq!(s.offset().y, 800.0);
    }
}

#[test]
fn a_scroll_to_never_passes_its_target() {
    let p = ScrollPhysics {
        rubber_band: false,
        ..ScrollPhysics::default()
    };
    for spec in [curve(0.2), curve(1.0), spring()] {
        let mut s = scroller();
        flick(&mut s, &p, -80.0, 3, 0);
        while !s.is_gliding() {
            assert!(s.tick(DT, &p, spec));
        }
        assert!(s.velocity().y > 3000.0, "{}", s.velocity().y);
        // Far nearer than the glide would carry it.
        let target = s.offset().y + 10.0;
        s.scroll_to(Vec2::new(0.0, target));
        for _ in 0..600 {
            let moving = s.tick(DT, &p, spec);
            let y = s.offset().y;
            assert!(y <= target, "{spec:?} passed {target}: {y}");
            if !moving {
                break;
            }
        }
        assert_eq!(s.offset().y, target);
    }
}

/// The scroll scope's spring as Live resolves it by default.
fn standard() -> MotionSpec {
    MotionConfig::default().resolve(
        Some("scroll"),
        MotionClass::Standard,
        PropertyKind::Movement,
    )
}

/// What a macOS trackpad sends for a flick toward the top from `from`: six
/// finger deltas of 30 px, the lift, then at once the system's momentum,
/// 80 decaying deltas one frame apart. `gesture` maps each phase to what
/// the host reports. Returns the deepest overscroll, the frames spent past
/// the top, and whether Livspeil's momentum ran; it ends at rest at the top.
fn macos_flick_to_the_top(
    from: f32,
    gesture: impl Fn(ScrollGesture) -> ScrollGesture,
    spec: MotionSpec,
) -> (f32, usize, bool) {
    let p = ScrollPhysics::default();
    let mut s = scroller();
    s.jump_to(Vec2::new(0.0, from));
    let mut t = 0;
    let (mut deepest, mut past, mut glided) = (0.0_f32, 0, false);
    let mut watch = |s: &Scroller| {
        deepest = deepest.min(s.offset().y);
        past += usize::from(s.offset().y < 0.0);
        glided |= s.is_gliding();
    };
    for _ in 0..6 {
        s.pixel_scroll(
            Vec2::new(0.0, 30.0),
            gesture(ScrollGesture::Finger),
            Duration::from_millis(t),
            &p,
        );
        s.tick(DT, &p, spec);
        watch(&s);
        t += 16;
    }
    let lifted = ScrollGesture::Lifted {
        system_momentum: true,
    };
    s.pixel_scroll(Vec2::ZERO, gesture(lifted), Duration::from_millis(t), &p);
    let mut frames = 0;
    let mut dy = 40.0_f32;
    for _ in 0..80 {
        s.pixel_scroll(
            Vec2::new(0.0, dy),
            gesture(ScrollGesture::Momentum),
            Duration::from_millis(t),
            &p,
        );
        s.tick(DT, &p, spec);
        watch(&s);
        frames += 1;
        dy *= 0.95;
        t += 16;
    }
    while s.is_moving() && frames < 1000 {
        s.tick(DT, &p, spec);
        watch(&s);
        frames += 1;
    }
    assert!(!s.is_moving() && s.offset().y == 0.0, "{s:?}");
    (deepest, past, glided)
}

#[test]
fn macos_momentum_into_the_top_bounces_briefly_and_never_pulls() {
    for spec in [spring(), standard()] {
        let (deepest, past, glided) = macos_flick_to_the_top(300.0, |g| g, spec);
        // A short bounce: under 15 % of the 200 px view, over in 0.25 s.
        assert!(deepest > -30.0, "bounced {deepest} px past the top");
        assert!(past <= 15, "{past} frames past the top");
        assert!(!glided, "Livspeil's momentum ran beside the system's");
        // The same stream without phases (what the host sent before) pulls
        // the rubber band to its limit and holds it there for over a second.
        let (deepest, past, _) = macos_flick_to_the_top(300.0, |_| ScrollGesture::Unknown, spec);
        assert!(deepest < -45.0 && past > 60, "{deepest} px, {past} frames");
    }
}

/// Finger deltas of `dy` px, one frame apart from `t0`, as `gesture`.
fn fingers(s: &mut Scroller, p: &ScrollPhysics, dy: f32, n: u64, t0: u64) -> u64 {
    let mut t = t0;
    for _ in 0..n {
        s.pixel_scroll(
            Vec2::new(0.0, dy),
            ScrollGesture::Finger,
            Duration::from_millis(t),
            p,
        );
        s.tick(DT, p, spring());
        t += 16;
    }
    t
}

#[test]
fn a_slow_finger_pausing_keeps_tracking_and_lifts_without_momentum() {
    let p = ScrollPhysics::default();
    let mut s = scroller();
    let t = fingers(&mut s, &p, -10.0, 6, 0);
    // 80 ms without a delta, fingers still down.
    for _ in 0..5 {
        s.tick(DT, &p, spring());
    }
    assert!(s.is_tracking() && !s.is_gliding(), "{s:?}");
    assert!((s.offset().y - 60.0).abs() < 1e-3);
    let lifted = ScrollGesture::Lifted {
        system_momentum: false,
    };
    s.pixel_scroll(Vec2::ZERO, lifted, Duration::from_millis(t + 80), &p);
    // The fingers had stopped: they release where they are.
    assert!(!s.is_moving(), "{s:?}");
    assert!((s.offset().y - 60.0).abs() < 1e-3);
}

#[test]
fn a_finger_stop_glides_at_once_without_system_momentum() {
    let p = ScrollPhysics::default();
    let mut s = scroller();
    let t = fingers(&mut s, &p, -10.0, 6, 0);
    let lifted = ScrollGesture::Lifted {
        system_momentum: false,
    };
    s.pixel_scroll(Vec2::ZERO, lifted, Duration::from_millis(t), &p);
    assert!(s.is_gliding(), "{s:?}");
    assert!(s.velocity().y > 400.0, "{}", s.velocity().y);
}

#[test]
fn a_lift_before_system_momentum_starts_no_momentum_of_its_own() {
    let p = ScrollPhysics::default();
    let mut s = scroller();
    let t = fingers(&mut s, &p, -10.0, 6, 0);
    let lifted = ScrollGesture::Lifted {
        system_momentum: true,
    };
    s.pixel_scroll(Vec2::ZERO, lifted, Duration::from_millis(t), &p);
    assert!(!s.is_moving(), "{s:?}");
    // The system's momentum glides it, one delta at a time.
    s.pixel_scroll(
        Vec2::new(0.0, -12.0),
        ScrollGesture::Momentum,
        Duration::from_millis(t),
        &p,
    );
    assert!((s.offset().y - 72.0).abs() < 1e-3, "{}", s.offset().y);
    assert!(!s.is_gliding());
}

#[test]
fn fingers_hold_a_stretch_and_a_lift_springs_it_back_through_system_momentum() {
    let p = ScrollPhysics::default();
    let mut s = scroller();
    // Past the limit (120 px of travel): fingers hold the stretch.
    let t = fingers(&mut s, &p, 30.0, 8, 0);
    for _ in 0..10 {
        s.tick(DT, &p, spring());
    }
    let held = rubber_band(-120.0, 200.0, 0.55);
    assert!(
        s.is_tracking() && (s.offset().y - held).abs() < 1e-3,
        "{s:?}"
    );
    let lifted = ScrollGesture::Lifted {
        system_momentum: true,
    };
    s.pixel_scroll(Vec2::ZERO, lifted, Duration::from_millis(t), &p);
    // Momentum further out is dropped; the spring back runs at once.
    let mut frames = 0;
    for _ in 0..30 {
        s.pixel_scroll(
            Vec2::new(0.0, 20.0),
            ScrollGesture::Momentum,
            Duration::from_millis(t),
            &p,
        );
        assert!(
            s.offset().y >= held - 1e-3,
            "pulled further: {}",
            s.offset().y
        );
        s.tick(DT, &p, spring());
        frames += 1;
        if !s.is_moving() {
            break;
        }
    }
    assert!(frames < 30 && s.offset().y == 0.0, "{frames} frames, {s:?}");
}

#[test]
fn a_scroll_view_releases_when_the_host_reports_the_lift() {
    let (mut h, list) = list_host(1000);
    let c = Point::new(150.0, 200.0);
    for _ in 0..5 {
        h.scroll_gesture(c.x, c.y, Vec2::new(0.0, -12.0), ScrollGesture::Finger);
        h.step();
    }
    assert!(list.read(&h.app).scroller().is_tracking());
    let lifted = ScrollGesture::Lifted {
        system_momentum: false,
    };
    h.scroll_gesture(c.x, c.y, Vec2::ZERO, lifted);
    assert!(list.read(&h.app).scroller().is_gliding());
}

#[test]
fn system_momentum_stops_at_the_end_without_rubber_band() {
    let p = ScrollPhysics {
        rubber_band: false,
        ..ScrollPhysics::default()
    };
    let mut s = scroller();
    s.jump_to(Vec2::new(0.0, 20.0));
    s.pixel_scroll(
        Vec2::new(0.0, 15.0),
        ScrollGesture::Momentum,
        Duration::ZERO,
        &p,
    );
    s.pixel_scroll(
        Vec2::new(0.0, 15.0),
        ScrollGesture::Momentum,
        Duration::from_millis(16),
        &p,
    );
    assert_eq!(s.offset().y, 0.0);
    assert!(!s.is_moving());
    s.pixel_scroll(
        Vec2::new(0.0, -15.0),
        ScrollGesture::Momentum,
        Duration::from_millis(32),
        &p,
    );
    assert_eq!(s.offset().y, 0.0, "the rest of the stream is dropped");
}
