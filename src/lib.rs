#![forbid(unsafe_code)]

//! Offline Rust CLI & library for preparing `psd2live-layout` v1 assets
//! from Nano Banana 3 (`gemini-nano-banana-3`) or See-Through PNG layers.

pub mod alpha;
pub mod error;
pub mod manifest;
pub mod nano_banana;
pub mod pack;
