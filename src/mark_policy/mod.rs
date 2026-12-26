//! Safe Rust projection emitted from `mark_policy.sx` via `build.rs`.
#![forbid(unsafe_code)]
// Generated verbatim from verified pure-Silex source (mark_policy.sx); Silex uses explicit range guards.
#![allow(dead_code, clippy::manual_range_contains)]

include!(concat!(env!("OUT_DIR"), "/mark_policy_gen.rs"));
