// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Deterministic output policy for the retained compositor scene.
//!
//! [`Presenter`] is deliberately headless. It combines the facts available
//! at one refresh into one decision: wait, compose, or scan out. It owns the
//! pacing state and the variable-refresh policy, but it does not own a
//! clock, a renderer, a DMA-BUF, a Wayland client, or a thread. The caller
//! supplies monotonic [`Duration`] values and acknowledges submissions with
//! [`Presenter::submitted`], [`Presenter::kept`] and [`Presenter::settle`].
//! A decision never fails: a time before the last one and a refresh no screen
//! has are replaced and counted ([`Presenter::clamped`]).
//! A flight is identified by its [`OutputTarget`], so a late event for an
//! earlier frame cannot end the flight of a later one.
//!
//! Live adapts output and scene facts to this policy; the presenter never
//! acquires output buffers or owns a renderer.

use std::time::Duration;

use super::{NodeId, OutputTarget};

/// The fastest refresh believed (2 kHz): a screen that claims a nonsense one
/// must not turn the rest after a kept frame into a spin.
const MIN_INTERVAL: Duration = Duration::from_micros(500);
const MAX_INTERVAL: Duration = Duration::from_secs(1);
const MAX_GAP: Duration = Duration::from_secs(1);
const MAX_STEADY: Duration = Duration::from_secs(60);
const MAX_IDLE: Duration = Duration::from_secs(60);
const MAX_IN_FLIGHT: Duration = Duration::from_secs(60);

/// The content class used by the variable-refresh policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ContentKind {
    /// No client declaration is available.
    #[default]
    Unknown,
    /// A still image or document.
    Photo,
    /// Video or another time-based stream.
    Video,
    /// A game or interactive real-time render.
    Game,
}

/// The user's variable-refresh policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RefreshMode {
    /// Never request variable refresh.
    Off,
    /// Follow any covering surface.
    Fullscreen,
    /// Follow declared streams, or an unknown surface after a steady run.
    #[default]
    Auto,
}

/// A surface covering the output for this refresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Covering {
    /// Retained-scene identity of the covering surface.
    pub surface: NodeId,
    /// Content declaration known for the surface.
    pub content: ContentKind,
    /// Whether the surface supplied a new content frame at this refresh.
    pub new_frame: bool,
}

/// Facts the output thread supplies for one refresh decision.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PresenterInput {
    /// Monotonic time at which the decision is made.
    pub now: Duration,
    /// Whether an output epoch is active.
    pub screen_ready: bool,
    /// Whether the scene or a client requires a new visible frame.
    pub needs_frame: bool,
    /// Whether a writable output buffer is available.
    pub buffer_available: bool,
    /// The surface currently covering the output, if any.
    pub covering: Option<Covering>,
    /// Whether direct scanout is allowed by the output and content policy.
    pub scanout_allowed: bool,
    /// Debug or safety policy forcing composition.
    pub no_scanout: bool,
}

/// Why the presenter cannot submit a frame yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitReason {
    /// No output epoch is active.
    NoScreen,
    /// Nothing visible changed.
    NoWork,
    /// A previous submission has not reached the output boundary.
    InFlight,
    /// A no-op refresh is resting until the next refresh interval.
    Rest,
    /// The output has no writable buffer.
    NoBuffer,
}

/// The route selected for a submitted frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Live draws the retained scene into an output buffer.
    Composed,
    /// An opaque covering surface is shown directly.
    Scanout,
}

/// One complete decision for one refresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentDecision {
    /// Nothing can be submitted now.
    Wait {
        /// The reason for waiting.
        reason: WaitReason,
        /// Earliest useful retry, when the presenter knows one.
        retry_at: Option<Duration>,
        /// Variable refresh state that should be requested while waiting.
        variable_refresh: bool,
    },
    /// Draw the retained scene into an output buffer.
    Compose {
        /// Whether variable refresh should be requested.
        variable_refresh: bool,
    },
    /// Show the covering surface without composition.
    Scanout {
        /// The surface to show directly.
        surface: NodeId,
        /// Whether variable refresh should be requested.
        variable_refresh: bool,
    },
}

impl PresentDecision {
    /// The route, if this decision submits a frame.
    #[must_use]
    pub const fn route(self) -> Option<Route> {
        match self {
            Self::Compose { .. } => Some(Route::Composed),
            Self::Scanout { .. } => Some(Route::Scanout),
            Self::Wait { .. } => None,
        }
    }

    /// Whether the output should request variable refresh.
    #[must_use]
    pub const fn variable_refresh(self) -> bool {
        match self {
            Self::Wait {
                variable_refresh, ..
            }
            | Self::Compose { variable_refresh }
            | Self::Scanout {
                variable_refresh, ..
            } => variable_refresh,
        }
    }
}

/// Bounds for the deterministic presenter policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresenterConfig {
    /// Fixed refresh interval used after a no-op decision.
    pub refresh_interval: Duration,
    /// Maximum gap for two frames to belong to one steady run.
    pub max_frame_gap: Duration,
    /// Required steady duration for an unknown surface in `Auto` mode.
    pub steady_for: Duration,
    /// Time after the last client frame before VRR is disabled.
    pub idle_after: Duration,
    /// Variable-refresh policy.
    pub refresh_mode: RefreshMode,
    /// How long a submitted frame may wait for the output's answer before the
    /// presenter gives up on it: a lost `Shown` must not stall the output for
    /// ever.
    pub in_flight_timeout: Duration,
}

impl Default for PresenterConfig {
    fn default() -> Self {
        Self {
            refresh_interval: Duration::from_micros(16_667),
            max_frame_gap: Duration::from_millis(70),
            steady_for: Duration::from_secs(1),
            idle_after: Duration::from_millis(500),
            refresh_mode: RefreshMode::Auto,
            in_flight_timeout: Duration::from_secs(1),
        }
    }
}

/// A malformed presenter configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresenterError {
    /// A duration was outside the bounded policy range.
    InvalidConfig(&'static str),
}

impl std::fmt::Display for PresenterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for PresenterError {}

/// The frame waiting for the output's answer, and when to stop waiting.
#[derive(Clone, Copy, Debug)]
struct InFlight {
    target: OutputTarget,
    deadline: Duration,
}

/// Headless, single-owner output policy.
#[derive(Clone, Debug)]
pub struct Presenter {
    config: PresenterConfig,
    last_now: Option<Duration>,
    in_flight: Option<InFlight>,
    watchdog_expirations: u64,
    clamped: u64,
    rest_until: Option<Duration>,
    covering: Option<NodeId>,
    kind: ContentKind,
    run_since: Option<Duration>,
    last_content: Option<Duration>,
    variable_refresh: bool,
}

impl Presenter {
    /// Construct a presenter after validating all policy bounds.
    pub fn new(config: PresenterConfig) -> Result<Self, PresenterError> {
        if !(MIN_INTERVAL..=MAX_INTERVAL).contains(&config.refresh_interval) {
            return Err(PresenterError::InvalidConfig("refresh interval"));
        }
        if config.max_frame_gap.is_zero() || config.max_frame_gap > MAX_GAP {
            return Err(PresenterError::InvalidConfig("maximum frame gap"));
        }
        if config.steady_for > MAX_STEADY {
            return Err(PresenterError::InvalidConfig("steady duration"));
        }
        if config.idle_after.is_zero() || config.idle_after > MAX_IDLE {
            return Err(PresenterError::InvalidConfig("idle duration"));
        }
        if config.in_flight_timeout.is_zero() || config.in_flight_timeout > MAX_IN_FLIGHT {
            return Err(PresenterError::InvalidConfig("in-flight timeout"));
        }
        Ok(Self::from_config(config))
    }

    fn from_config(config: PresenterConfig) -> Self {
        Self {
            config,
            last_now: None,
            in_flight: None,
            watchdog_expirations: 0,
            clamped: 0,
            rest_until: None,
            covering: None,
            kind: ContentKind::Unknown,
            run_since: None,
            last_content: None,
            variable_refresh: false,
        }
    }

    /// Construct the standard Livspeil policy.
    #[must_use]
    pub fn standard() -> Self {
        Self::from_config(PresenterConfig::default())
    }

    /// The currently requested variable-refresh state.
    #[must_use]
    pub const fn variable_refresh(&self) -> bool {
        self.variable_refresh
    }

    /// Whether a submitted frame is waiting for the output boundary.
    #[must_use]
    pub const fn in_flight(&self) -> bool {
        self.in_flight.is_some()
    }

    /// How many times a frame in flight outlived its deadline and was given up.
    #[must_use]
    pub const fn watchdog_expirations(&self) -> u64 {
        self.watchdog_expirations
    }

    /// How many times and refresh intervals outside what the policy takes were
    /// replaced by ones it does.
    #[must_use]
    pub const fn clamped(&self) -> u64 {
        self.clamped
    }

    /// The target of the frame waiting for the output boundary, if any.
    #[must_use]
    pub fn in_flight_target(&self) -> Option<OutputTarget> {
        self.in_flight.map(|flight| flight.target)
    }

    /// The last known covering surface, for a decision without a new scene.
    #[must_use]
    pub fn covering(&self) -> Option<Covering> {
        self.covering.map(|surface| Covering {
            surface,
            content: self.kind,
            new_frame: false,
        })
    }

    /// Apply the user's refresh policy from `seat.toml`.
    pub fn set_refresh_mode(&mut self, mode: RefreshMode) {
        if self.config.refresh_mode != mode {
            self.config.refresh_mode = mode;
            self.variable_refresh = self.refresh_state(self.last_now.unwrap_or_default());
        }
    }

    /// Follow the active output's measured refresh interval for no-op rests.
    /// One no screen has is counted: too fast, it is clamped; too slow, the
    /// last one stays, since clamping it would rest a second after each kept
    /// frame.
    pub fn set_refresh_interval(&mut self, interval: Duration) {
        let believed = if interval > MAX_INTERVAL {
            self.config.refresh_interval
        } else {
            interval.max(MIN_INTERVAL)
        };
        self.count_clamped(believed != interval);
        self.config.refresh_interval = believed;
        self.rest_until = None;
    }

    /// Decide exactly one output action from the supplied refresh facts.
    pub fn decide(&mut self, input: PresenterInput) -> PresentDecision {
        let now = self.accept_time(input.now);
        self.expire_in_flight(now);
        self.observe_covering(now, input.covering);
        self.variable_refresh = self.refresh_state(now);

        let wait = |reason, retry_at| PresentDecision::Wait {
            reason,
            retry_at,
            variable_refresh: self.variable_refresh,
        };
        if !input.screen_ready {
            return wait(WaitReason::NoScreen, None);
        }
        if !input.needs_frame {
            return wait(WaitReason::NoWork, self.refresh_deadline(now));
        }
        if let Some(flight) = self.in_flight {
            return wait(WaitReason::InFlight, Some(flight.deadline));
        }
        if let Some(until) = self.rest_until.filter(|until| *until > now) {
            return wait(WaitReason::Rest, Some(until));
        }
        if !input.buffer_available {
            return wait(WaitReason::NoBuffer, None);
        }
        if let Some(covering) = input.covering
            && input.scanout_allowed
            && !input.no_scanout
        {
            return PresentDecision::Scanout {
                surface: covering.surface,
                variable_refresh: self.variable_refresh,
            };
        }
        PresentDecision::Compose {
            variable_refresh: self.variable_refresh,
        }
    }

    /// Record that a composed or direct frame was submitted to `target`.
    pub fn submitted(&mut self, target: OutputTarget) {
        let now = self.last_now.unwrap_or_default();
        self.in_flight = Some(InFlight {
            target,
            deadline: now.saturating_add(self.config.in_flight_timeout),
        });
        self.rest_until = None;
    }

    /// Record that no visible frame was submitted at `now`: rest until the
    /// next refresh. Nothing changes while a frame is in flight, whose answer
    /// is the next refresh.
    pub fn kept(&mut self, now: Duration) {
        let now = self.accept_time(now);
        if self.in_flight.is_none() {
            self.rest_until = Some(now.saturating_add(self.config.refresh_interval));
        }
    }

    /// Record that the output showed, refused or released `target`. Only the
    /// frame in flight ends its flight: an event for any other target (a late
    /// answer about an earlier frame) changes nothing and returns `false`.
    pub fn settle(&mut self, target: OutputTarget) -> bool {
        if self.in_flight_target() != Some(target) {
            return false;
        }
        self.in_flight = None;
        self.rest_until = None;
        true
    }

    /// Reset the output boundary and covering facts after a pause or new screen epoch.
    pub fn reset(&mut self) {
        self.in_flight = None;
        self.rest_until = None;
        self.last_content = None;
        self.run_since = None;
        self.covering = None;
        self.kind = ContentKind::Unknown;
        self.variable_refresh = false;
    }

    /// Give up on a frame whose answer never came: the output may have lost
    /// it, and nothing else would ever end its flight.
    fn expire_in_flight(&mut self, now: Duration) {
        if self.in_flight.is_some_and(|flight| flight.deadline <= now) {
            self.in_flight = None;
            self.watchdog_expirations = self.watchdog_expirations.saturating_add(1);
        }
    }

    /// The time to decide at: `now`, or the last time when `now` is before
    /// it, which is counted.
    fn accept_time(&mut self, now: Duration) -> Duration {
        let accepted = self.last_now.map_or(now, |last| last.max(now));
        self.count_clamped(accepted != now);
        self.last_now = Some(accepted);
        accepted
    }

    fn count_clamped(&mut self, clamped: bool) {
        self.clamped = self.clamped.saturating_add(u64::from(clamped));
    }

    fn observe_covering(&mut self, now: Duration, covering: Option<Covering>) {
        let surface = covering.map(|value| value.surface);
        self.kind = covering.map_or(ContentKind::Unknown, |value| value.content);
        if surface != self.covering {
            self.covering = surface;
            self.run_since = None;
            self.last_content = None;
            self.variable_refresh = false;
        }
        if covering.is_some_and(|value| value.new_frame) {
            let continues = self
                .last_content
                .is_some_and(|last| now.saturating_sub(last) <= self.config.max_frame_gap);
            if !continues {
                self.run_since = Some(now);
            }
            self.last_content = Some(now);
        }
    }

    fn refresh_state(&self, now: Duration) -> bool {
        let covered = self.covering.is_some();
        match self.config.refresh_mode {
            RefreshMode::Off => false,
            RefreshMode::Fullscreen => covered,
            RefreshMode::Auto => {
                let flowing = self
                    .last_content
                    .is_some_and(|last| now.saturating_sub(last) < self.config.idle_after);
                let wanted = match self.kind {
                    ContentKind::Game | ContentKind::Video => true,
                    ContentKind::Photo => false,
                    ContentKind::Unknown => self.variable_refresh || self.steady(now),
                };
                covered && flowing && wanted
            }
        }
    }

    fn steady(&self, now: Duration) -> bool {
        self.run_since
            .zip(self.last_content)
            .is_some_and(|(start, last)| {
                last.saturating_sub(start) >= self.config.steady_for
                    && now.saturating_sub(last) < self.config.idle_after
            })
    }

    fn refresh_deadline(&self, now: Duration) -> Option<Duration> {
        self.variable_refresh
            .then(|| {
                self.last_content
                    .map(|last| last.saturating_add(self.config.idle_after))
            })
            .flatten()
            .filter(|deadline| *deadline > now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SURFACE: NodeId = NodeId(7);
    const TARGET: OutputTarget = OutputTarget::Buffer(0);

    fn input(now: u64) -> PresenterInput {
        PresenterInput {
            now: Duration::from_millis(now),
            screen_ready: true,
            needs_frame: true,
            buffer_available: true,
            ..PresenterInput::default()
        }
    }

    fn covering(now: u64, content: ContentKind) -> PresenterInput {
        PresenterInput {
            covering: Some(Covering {
                surface: SURFACE,
                content,
                new_frame: true,
            }),
            ..input(now)
        }
    }

    #[test]
    fn one_decision_never_composes_without_a_ready_screen_or_buffer() {
        let mut presenter = Presenter::standard();
        assert!(matches!(
            presenter.decide(PresenterInput::default()),
            PresentDecision::Wait {
                reason: WaitReason::NoScreen,
                ..
            }
        ));
        let no_buffer = PresenterInput {
            buffer_available: false,
            ..input(1)
        };
        assert!(matches!(
            presenter.decide(no_buffer),
            PresentDecision::Wait {
                reason: WaitReason::NoBuffer,
                ..
            }
        ));
    }

    #[test]
    fn no_work_is_a_wait_even_when_a_buffer_is_free() {
        let mut presenter = Presenter::standard();
        let decision = presenter.decide(PresenterInput {
            needs_frame: false,
            ..input(1)
        });
        assert!(matches!(
            decision,
            PresentDecision::Wait {
                reason: WaitReason::NoWork,
                ..
            }
        ));
    }

    #[test]
    fn scanout_is_explicitly_gated_and_falls_back_to_composition() {
        let mut presenter = Presenter::standard();
        let mut facts = covering(1, ContentKind::Game);
        facts.scanout_allowed = true;
        assert!(matches!(
            presenter.decide(facts),
            PresentDecision::Scanout {
                surface: SURFACE,
                ..
            }
        ));
        presenter.reset();
        facts.no_scanout = true;
        assert!(matches!(
            presenter.decide(facts),
            PresentDecision::Compose { .. }
        ));
    }

    #[test]
    fn fullscreen_refresh_remains_on_for_a_covering_surface_without_frames() {
        let mut presenter = Presenter::new(PresenterConfig {
            refresh_mode: RefreshMode::Fullscreen,
            ..PresenterConfig::default()
        })
        .unwrap();
        let first = presenter.decide(PresenterInput {
            now: Duration::from_secs(1),
            screen_ready: true,
            needs_frame: true,
            buffer_available: true,
            covering: Some(Covering {
                surface: NodeId(41),
                content: ContentKind::Video,
                new_frame: true,
            }),
            ..PresenterInput::default()
        });
        assert!(first.variable_refresh());
        presenter.kept(Duration::from_secs(1));
        let idle = presenter.decide(PresenterInput {
            now: Duration::from_secs(20),
            screen_ready: true,
            needs_frame: false,
            buffer_available: true,
            covering: presenter.covering(),
            ..PresenterInput::default()
        });
        assert!(matches!(
            idle,
            PresentDecision::Wait {
                reason: WaitReason::NoWork,
                ..
            }
        ));
        assert!(idle.variable_refresh());
    }

    #[test]
    fn ineligible_scanout_falls_back_without_submitting_or_losing_cached_cover() {
        let mut presenter = Presenter::standard();
        let frame = presenter.decide(PresenterInput {
            now: Duration::from_millis(1),
            screen_ready: true,
            needs_frame: true,
            buffer_available: true,
            covering: Some(Covering {
                surface: NodeId(9),
                content: ContentKind::Game,
                new_frame: true,
            }),
            scanout_allowed: false,
            ..PresenterInput::default()
        });
        assert_eq!(frame.route(), Some(Route::Composed));
        assert!(!presenter.in_flight());
        assert_eq!(
            presenter.covering().map(|cover| cover.surface),
            Some(NodeId(9))
        );
    }

    #[test]
    fn output_interval_controls_noop_rest() {
        let mut presenter = Presenter::standard();
        presenter.set_refresh_interval(Duration::from_millis(8));
        let _ = presenter.decide(input(1));
        presenter.kept(Duration::from_millis(1));
        assert!(matches!(
            presenter.decide(input(2)),
            PresentDecision::Wait {
                reason: WaitReason::Rest,
                retry_at: Some(at),
                ..
            } if at == Duration::from_millis(9)
        ));
        assert_eq!(presenter.clamped(), 0);
    }

    /// How long a kept frame rests.
    fn rest(presenter: &mut Presenter) -> Duration {
        let _ = presenter.decide(input(1));
        presenter.kept(Duration::from_millis(1));
        let PresentDecision::Wait {
            reason: WaitReason::Rest,
            retry_at: Some(until),
            ..
        } = presenter.decide(input(1))
        else {
            panic!("a kept frame rests");
        };
        until - Duration::from_millis(1)
    }

    #[test]
    fn an_out_of_range_refresh_is_clamped() {
        let mut presenter = Presenter::standard();
        presenter.set_refresh_interval(Duration::ZERO);
        assert_eq!(presenter.clamped(), 1);
        assert_eq!(rest(&mut presenter), MIN_INTERVAL);
    }

    #[test]
    fn a_refresh_slower_than_any_screens_keeps_the_last_one() {
        let mut presenter = Presenter::standard();
        let last = Duration::from_millis(8);
        presenter.set_refresh_interval(last);
        for interval in [MAX_INTERVAL + Duration::from_nanos(1), Duration::MAX] {
            presenter.set_refresh_interval(interval);
            assert_eq!(rest(&mut presenter), last);
        }
        assert_eq!(presenter.clamped(), 2);
    }

    #[test]
    fn a_kept_frame_does_not_end_a_flight() {
        let mut presenter = Presenter::standard();
        let _ = presenter.decide(input(1));
        presenter.submitted(TARGET);
        presenter.kept(Duration::from_millis(2));
        assert_eq!(presenter.in_flight_target(), Some(TARGET));
        // And leaves no rest behind it.
        assert!(presenter.settle(TARGET));
        assert!(presenter.decide(input(3)).route().is_some());
    }

    #[test]
    fn in_flight_and_kept_frames_are_bounded_by_the_output_boundary() {
        let mut presenter = Presenter::standard();
        let facts = input(1);
        assert!(matches!(
            presenter.decide(facts),
            PresentDecision::Compose { .. }
        ));
        presenter.submitted(TARGET);
        assert!(matches!(
            presenter.decide(input(2)),
            PresentDecision::Wait {
                reason: WaitReason::InFlight,
                ..
            }
        ));
        assert!(presenter.settle(TARGET));
        presenter.kept(Duration::from_millis(3));
        assert!(matches!(
            presenter.decide(input(4)),
            PresentDecision::Wait {
                reason: WaitReason::Rest,
                ..
            }
        ));
        assert!(matches!(
            presenter.decide(input(20)),
            PresentDecision::Compose { .. }
        ));
    }

    #[test]
    fn only_the_frame_in_flight_ends_its_flight() {
        let mut presenter = Presenter::standard();
        presenter.submitted(OutputTarget::Buffer(1));
        assert!(!presenter.settle(OutputTarget::Buffer(0)));
        assert!(!presenter.settle(OutputTarget::Client(crate::ContentId(1))));
        assert_eq!(presenter.in_flight_target(), Some(OutputTarget::Buffer(1)));
        assert!(presenter.settle(OutputTarget::Buffer(1)));
        assert!(
            !presenter.settle(OutputTarget::Buffer(1)),
            "a duplicate is ignored"
        );
    }

    #[test]
    fn a_lost_answer_expires_after_the_deadline_and_the_wait_names_it() {
        let mut presenter = Presenter::standard();
        presenter.decide(input(1));
        presenter.submitted(TARGET);
        let deadline = Duration::from_millis(1) + PresenterConfig::default().in_flight_timeout;
        assert!(matches!(
            presenter.decide(input(500)),
            PresentDecision::Wait {
                reason: WaitReason::InFlight,
                retry_at: Some(at),
                ..
            } if at == deadline
        ));
        assert_eq!(presenter.watchdog_expirations(), 0);
        let after = u64::try_from(deadline.as_millis()).unwrap();
        assert!(matches!(
            presenter.decide(input(after)),
            PresentDecision::Compose { .. }
        ));
        assert!(!presenter.in_flight());
        assert_eq!(presenter.watchdog_expirations(), 1);
        assert!(
            !presenter.settle(TARGET),
            "the answer that arrives late is ignored"
        );
    }

    #[test]
    fn declared_video_starts_vrr_and_idles_it_off() {
        let mut presenter = Presenter::standard();
        let first = presenter.decide(covering(1, ContentKind::Video));
        assert!(first.variable_refresh());
        assert!(presenter.variable_refresh());
        let idle = presenter.decide(input(600));
        assert!(!idle.variable_refresh());
        assert!(!presenter.variable_refresh());
    }

    #[test]
    fn unknown_content_needs_a_steady_run_but_a_photo_never_enables_vrr() {
        let mut presenter = Presenter::standard();
        for at in (0..=1_016).step_by(16) {
            let _ = presenter.decide(covering(at, ContentKind::Unknown));
        }
        assert!(presenter.variable_refresh());
        presenter.reset();
        for at in (1_024..=2_000).step_by(16) {
            let _ = presenter.decide(covering(at, ContentKind::Photo));
        }
        assert!(!presenter.variable_refresh());
    }

    #[test]
    fn a_new_covering_surface_restarts_unknown_content_detection() {
        let mut presenter = Presenter::standard();
        for at in (0..=1_016).step_by(16) {
            let _ = presenter.decide(covering(at, ContentKind::Unknown));
        }
        assert!(presenter.variable_refresh());
        let other = PresenterInput {
            covering: Some(Covering {
                surface: NodeId(8),
                content: ContentKind::Unknown,
                new_frame: true,
            }),
            ..input(1_016)
        };
        let _ = presenter.decide(other);
        assert!(!presenter.variable_refresh());
    }

    #[test]
    fn time_going_backwards_is_clamped_and_still_decides() {
        let mut presenter = Presenter::standard();
        let first = presenter.decide(covering(100, ContentKind::Video));
        assert_eq!(first.route(), Some(Route::Composed));
        // Decided as at the last time: the same answer, and a deadline
        // measured from it.
        assert_eq!(presenter.decide(covering(99, ContentKind::Video)), first);
        assert_eq!(presenter.clamped(), 1);
        presenter.submitted(TARGET);
        let deadline = Duration::from_millis(100) + PresenterConfig::default().in_flight_timeout;
        assert!(matches!(
            presenter.decide(input(0)),
            PresentDecision::Wait {
                reason: WaitReason::InFlight,
                retry_at: Some(at),
                ..
            } if at == deadline
        ));
        assert_eq!(presenter.clamped(), 2);
        // Time moves on from the last one it took.
        let _ = presenter.decide(input(100));
        assert_eq!(presenter.clamped(), 2);
    }

    #[test]
    fn configuration_bounds_reject_untrusted_durations() {
        let config = PresenterConfig {
            refresh_interval: Duration::ZERO,
            ..PresenterConfig::default()
        };
        assert!(matches!(
            Presenter::new(config),
            Err(PresenterError::InvalidConfig("refresh interval"))
        ));
        let config = PresenterConfig {
            idle_after: Duration::from_secs(61),
            ..PresenterConfig::default()
        };
        assert!(matches!(
            Presenter::new(config),
            Err(PresenterError::InvalidConfig("idle duration"))
        ));
        for timeout in [Duration::ZERO, Duration::from_secs(61)] {
            let config = PresenterConfig {
                in_flight_timeout: timeout,
                ..PresenterConfig::default()
            };
            assert!(matches!(
                Presenter::new(config),
                Err(PresenterError::InvalidConfig("in-flight timeout"))
            ));
        }
    }
}
