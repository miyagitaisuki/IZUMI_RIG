#![forbid(unsafe_code)]

//! Static `p2l-runtime` (MIT) adapter and deterministic Remotion RGBA8 frame renderer
//! (`RT-07`, `EC-04`) for `IZUMI_STUDIO_RUST` (`izumi build`).

pub mod audio_query;
pub mod p2l_backend;
pub mod remotion;
pub mod wav_lipsync;
