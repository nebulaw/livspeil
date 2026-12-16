// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Motion: the styles a change can have ([`Style`]), the one evaluator that
//! runs them ([`Motion`]) and `motion.toml`.
//!
//! ```toml
//! profile = "snappy"          # snappy | fluid | calm | off
//! speed = 1.0                 # global multiplier; 0 = instant
//! reduce_motion = false       # replaces movement with fades
//! interrupt = "continue"      # continue | finish, for every kind of change
//!
//! [changes.workspace]
//! interrupt = "finish"         # one kind: open close send move resize workspace fade
//!
//! # Built-in profiles use bounded timed curves. To opt into an explicit
//! # spring profile, uncomment and rename the following example:
//! # profile = "springy"
//! # [profiles.springy]
//! # micro    = { response = 0.10, damping = 0.90 }
//! # standard = { response = 0.16, damping = 0.86 }
//! # large    = { response = 0.26, damping = 0.82 }
//!
//! [overrides.windows]
//! speed = 1.2
//! ```

pub(crate) mod config;
pub(crate) mod eval;
pub(crate) mod interrupt;
pub(crate) mod style;
