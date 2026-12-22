#![forbid(unsafe_code)]

//! Shared 2.5D avatar core (`p2l-runtime` ABI 1.4 mixer, hand poses, `E01-E10` expressions,
//! Rust PCM lip-sync, and `PerformanceDirector`) used by `IZUMI_STUDIO_RUST` and `IZUMI_TALK_RUST`.

pub mod backend;
pub mod controller;
pub mod director;
pub mod error;
pub mod expression;
pub mod lipsync;
pub mod mixer;
pub mod neural_lipsync;
pub mod physics;
pub mod pose;
pub mod viseme;
pub mod vowel;
pub mod vowel_profiles;
