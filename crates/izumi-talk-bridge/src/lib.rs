#![forbid(unsafe_code)]

//! Lock-free audio-to-avatar bridge, 30 Hz IPC telemetry (`tauri::ipc::Channel` DTO),
//! and live WebView2 RAM/WebGL budget guards (`RT-06`, `RT-08`, `EC-10`, `EC-11`)
//! for `IZUMI_TALK_RUST`.

pub mod audio_tap;
pub mod ipc_loop;
pub mod live_budget;
