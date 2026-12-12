use crate::p2l_backend::P2lRigBackend;
use crate::wav_lipsync::{lipsync_frames_from_wav, lipsync_frames_from_wav_with_profile, WavAudio};
use izumi_avatar_core::backend::{MockRigBackend, RigBackend};
use izumi_avatar_core::controller::AvatarController;
use izumi_avatar_core::director::{DirectorCue, PerformanceDirector};
use izumi_avatar_core::error::AvatarError;
use izumi_avatar_core::lipsync::{LipSyncFrame, PcmLipSyncAnalyzer};
use izumi_avatar_core::pose::HandPose;
use izumi_avatar_core::vowel::VowelProfile;
use sha2::{Digest, Sha256};

/// Configuration for deterministic Remotion frame rendering (`RT-07`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemotionRenderConfig {
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    pub seed: u64,
}

impl Default for RemotionRenderConfig {
    fn default() -> Self {
        Self {
            fps: 30,
            width: 1024,
            height: 1024,
            seed: 2026,
        }
    }
}

/// Trait abstracting deterministic RGBA8 frame output from any `RigBackend`.
pub trait FrameSinkBackend: RigBackend {
    fn render_rgba8_frame(&self, width: u32, height: u32) -> Result<Vec<u8>, AvatarError>;
}

impl FrameSinkBackend for P2lRigBackend {
    fn render_rgba8_frame(&self, width: u32, height: u32) -> Result<Vec<u8>, AvatarError> {
        self.render_rgba8(width, height)
    }
}

impl FrameSinkBackend for MockRigBackend {
    fn render_rgba8_frame(&self, width: u32, height: u32) -> Result<Vec<u8>, AvatarError> {
        let w = usize::try_from(width)
            .map_err(|_| AvatarError::Backend("width overflow".to_owned()))?;
        let h = usize::try_from(height)
            .map_err(|_| AvatarError::Backend("height overflow".to_owned()))?;
        let len = w
            .checked_mul(h)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| AvatarError::Backend("rgba8 size overflow".to_owned()))?;
        if len == 0 {
            return Err(AvatarError::Backend("dimensions must be > 0".to_owned()));
        }

        // Deterministic synthetic RGBA8 encoding parameters, poses, expressions, and active clips.
        let mut buf = vec![0_u8; len];
        let mouth = self.params.get("ParamMouthOpenY").copied().unwrap_or(0.0);
        let breath = self.params.get("ParamBreath").copied().unwrap_or(0.0);
        let eye_x = self.params.get("ParamEyeBallX").copied().unwrap_or(0.0);

        let mut pose_bits = 0_u8;
        for (idx, pose) in HandPose::ALL.iter().enumerate() {
            if self
                .pose_opacities
                .get(pose.entry_name())
                .copied()
                .unwrap_or(0.0)
                > 0.5
            {
                pose_bits |= 1_u8 << idx;
            }
        }
        let expr_byte = self
            .active_expression
            .as_bytes()
            .get(1..)
            .and_then(|b| std::str::from_utf8(b).ok())
            .and_then(|n| n.parse::<u8>().ok())
            .unwrap_or(0);
        let clip_count = u8::try_from(self.active_clips.len()).unwrap_or(u8::MAX);

        let r = (mouth.clamp(0.0, 1.0) * 255.0).round() as u8;
        let g = (breath.clamp(0.0, 1.0) * 255.0).round() as u8;
        let b = ((eye_x.clamp(-1.0, 1.0) * 0.5 + 0.5) * 255.0).round() as u8;
        let a = pose_bits
            .wrapping_mul(17)
            .wrapping_add(expr_byte)
            .wrapping_add(clip_count);
        for px in buf.as_chunks_mut::<4>().0 {
            px[0] = r;
            px[1] = g;
            px[2] = b;
            px[3] = a;
        }
        Ok(buf)
    }
}

/// One frame input in a Remotion render sequence: optional director cue + interleaved PCM slice.
pub struct FrameInput<'a> {
    pub cue: Option<DirectorCue>,
    pub pcm_samples: &'a [f32],
    /// Exact lip-sync for this frame (e.g. from `VisemeTimeline::frame_at`). When `Some`, the
    /// PCM window is not analyzed; when `None`, the real-time PCM analyzer is used.
    pub lipsync: Option<LipSyncFrame>,
}

/// Validates and normalizes relative asset paths for Windows/Linux (`EC-04`).
pub fn normalize_asset_rel_path(raw: &str) -> Result<String, AvatarError> {
    if raw.is_empty() {
        return Err(AvatarError::Backend("empty asset path".to_owned()));
    }
    if !raw.is_ascii() {
        return Err(AvatarError::Backend(format!(
            "non-ASCII asset path rejected (EC-04): {raw}"
        )));
    }
    if raw.bytes().any(|b| b.is_ascii_control()) {
        return Err(AvatarError::Backend(format!(
            "control char in asset path rejected (EC-04): {raw:?}"
        )));
    }
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains(':') {
        return Err(AvatarError::Backend(format!(
            "absolute asset path rejected (EC-04): {raw}"
        )));
    }
    let mut parts = Vec::new();
    for seg in normalized.split('/') {
        match seg {
            "" => {
                return Err(AvatarError::Backend(format!(
                    "empty path segment rejected (EC-04): {raw}"
                )));
            }
            "." => continue,
            ".." => {
                return Err(AvatarError::Backend(format!(
                    "parent traversal rejected (EC-04): {raw}"
                )));
            }
            s => parts.push(s),
        }
    }
    if parts.is_empty() {
        return Err(AvatarError::Backend(format!(
            "empty normalized path rejected (EC-04): {raw}"
        )));
    }
    Ok(parts.join("/"))
}

/// Renders a sequence deterministically and returns the aggregate `SHA-256` hex digest (`RT-07`).
pub fn render_sequence_sha256<B: FrameSinkBackend>(
    backend: B,
    config: RemotionRenderConfig,
    sample_rate: u32,
    channels: u16,
    frames: &[FrameInput<'_>],
) -> Result<String, AvatarError> {
    if config.fps == 0 || config.width == 0 || config.height == 0 {
        return Err(AvatarError::Backend(
            "fps, width, and height must be > 0".to_owned(),
        ));
    }
    if frames.is_empty() {
        return Err(AvatarError::Backend(
            "render sequence frames must not be empty".to_owned(),
        ));
    }
    let dt_secs = 1.0_f32 / (config.fps as f32);
    let mut ctrl = AvatarController::new(backend)?;
    let mut director = PerformanceDirector::new(config.seed);
    let mut analyzer = PcmLipSyncAnalyzer::new(sample_rate, channels);
    let mut hasher = Sha256::new();

    for frame in frames {
        if let Some(cue) = frame.cue.clone() {
            director.submit_cue(cue, &mut ctrl)?;
        }
        let lip = frame
            .lipsync
            .unwrap_or_else(|| analyzer.analyze_interleaved(frame.pcm_samples));
        director.apply_lipsync(lip, &mut ctrl)?;
        director.tick(dt_secs, &mut ctrl)?;

        let rgba = ctrl
            .backend()
            .render_rgba8_frame(config.width, config.height)?;
        hasher.update(&rgba);
    }

    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// Offline entry point for AivisSpeech podcasts (`PR-01` / `PR-07`): lip-sync is derived from
/// the rendered `audio` (one frame per video frame at `config.fps`) and the frame count follows
/// the audio length. `cues[n]` is the optional director cue for frame `n`; frames past the end of
/// `cues` have none.
pub fn render_wav_sequence_sha256<B: FrameSinkBackend>(
    backend: B,
    config: RemotionRenderConfig,
    audio: &WavAudio,
    cues: &[Option<DirectorCue>],
) -> Result<String, AvatarError> {
    let lips = lipsync_frames_from_wav(audio, config.fps)?;
    render_wav_lips(backend, config, audio, cues, lips)
}

/// [`render_wav_sequence_sha256`] with a per-voice vowel profile
/// (`izumi_avatar_core::vowel_profiles::profile_for`), so the vowel visemes follow that voice.
pub fn render_wav_sequence_sha256_with_profile<B: FrameSinkBackend>(
    backend: B,
    config: RemotionRenderConfig,
    audio: &WavAudio,
    cues: &[Option<DirectorCue>],
    profile: &'static VowelProfile,
) -> Result<String, AvatarError> {
    let lips = lipsync_frames_from_wav_with_profile(audio, config.fps, profile)?;
    render_wav_lips(backend, config, audio, cues, lips)
}

fn render_wav_lips<B: FrameSinkBackend>(
    backend: B,
    config: RemotionRenderConfig,
    audio: &WavAudio,
    cues: &[Option<DirectorCue>],
    lips: Vec<LipSyncFrame>,
) -> Result<String, AvatarError> {
    let frames: Vec<FrameInput<'_>> = lips
        .into_iter()
        .enumerate()
        .map(|(n, lip)| FrameInput {
            cue: cues.get(n).cloned().flatten(),
            pcm_samples: &[],
            lipsync: Some(lip),
        })
        .collect();
    render_sequence_sha256(
        backend,
        config,
        audio.sample_rate(),
        audio.channels(),
        &frames,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rt07_remotion_determinism_sha256_matches_across_runs() {
        let config = RemotionRenderConfig {
            fps: 30,
            width: 16,
            height: 16,
            seed: 777,
        };
        let win = 800_usize;
        let speech = vec![0.18_f32; win];
        let quiet = vec![0.0_f32; win];

        // 20 frames (0.67s) so anticipation [0.15..0.25s] triggers [G:point] & SlideTransition.
        let mut inputs = Vec::with_capacity(20);
        inputs.push(FrameInput {
            cue: Some(DirectorCue::ExplicitScript {
                text: "[E02][G:point]始めましょう！".to_owned(),
                utterance_duration_secs: 1.0,
            }),
            pcm_samples: &speech,
            lipsync: None,
        });
        for _ in 1..15 {
            inputs.push(FrameInput {
                cue: None,
                pcm_samples: &speech,
                lipsync: None,
            });
        }
        inputs.push(FrameInput {
            cue: Some(DirectorCue::SlideTransition),
            pcm_samples: &quiet,
            lipsync: None,
        });
        for _ in 16..20 {
            inputs.push(FrameInput {
                cue: None,
                pcm_samples: &quiet,
                lipsync: None,
            });
        }

        let hash1 = render_sequence_sha256(MockRigBackend::default(), config, 24_000, 1, &inputs)
            .expect("run 1");
        let hash2 = render_sequence_sha256(MockRigBackend::default(), config, 24_000, 1, &inputs)
            .expect("run 2");
        assert_eq!(hash1, hash2);
        assert_eq!(hash1.len(), 64);

        // Negative control: altering cue/expression on same 20-frame sequence changes SHA-256.
        let mut alt_inputs = Vec::with_capacity(20);
        alt_inputs.push(FrameInput {
            cue: Some(DirectorCue::ExplicitScript {
                text: "[E05][G:open]違います！".to_owned(),
                utterance_duration_secs: 1.0,
            }),
            pcm_samples: &speech,
            lipsync: None,
        });
        for _ in 1..20 {
            alt_inputs.push(FrameInput {
                cue: None,
                pcm_samples: &speech,
                lipsync: None,
            });
        }
        let alt_hash =
            render_sequence_sha256(MockRigBackend::default(), config, 24_000, 1, &alt_inputs)
                .expect("alt run");
        assert_ne!(hash1, alt_hash);
    }

    #[test]
    fn ec04_windows_path_normalization_and_ascii_guard() {
        assert_eq!(
            normalize_asset_rel_path(r".\parts\hand_point.png").expect("normalize"),
            "parts/hand_point.png"
        );
        assert!(normalize_asset_rel_path("parts/tiếng_việt.png").is_err());
        assert!(normalize_asset_rel_path("parts/a.png\0.txt").is_err());
        assert!(normalize_asset_rel_path("parts//a.png").is_err());
        assert!(normalize_asset_rel_path("../secret.png").is_err());
        assert!(normalize_asset_rel_path(r"C:\IZUMI\rig.p2lrt").is_err());
        assert!(normalize_asset_rel_path(r"\\server\share\rig.p2lrt").is_err());
    }
}
