#![forbid(unsafe_code)]

//! Shared 2.5D avatar core (`p2l-runtime` ABI 1.4 mixer, hand poses, and `E01-E10` expressions)
//! used by both `IZUMI_STUDIO_RUST` and `IZUMI_TALK_RUST`.

pub mod backend;
pub mod controller;
pub mod error;
pub mod expression;
pub mod mixer;
pub mod pose;
