// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Motion: the styles a change can have ([`Style`]), the evaluator that
//! runs them ([`spring_step`], [`Easing`]) and `motion.toml`.
//!
//! ```toml
//! profile = "snappy"          # snappy | fluid | calm | off (or a custom profile)
//! speed = 1.0                 # global multiplier; 0 = instant
//! reduce_motion = false       # replaces movement with fades
//!
//! [profiles.snappy]
//! micro    = { response = 0.10, damping = 0.90 }
//! standard = { response = 0.16, damping = 0.86 }
//! large    = { response = 0.26, damping = 0.82 }
//!
//! [overrides.windows]
//! speed = 1.2
//! ```

mod config;
mod eval;
mod style;

pub use config::{
    MOTION_FILE, MotionClass, MotionConfig, MotionProfile, PropertyKind, ScopeOverride,
};
pub use eval::spring_step;
pub use style::{Easing, MotionSpec, SpringSpec};
