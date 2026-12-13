//! Offline lip-sync from a rendered WAV (`PR-01` / `PR-07` Podcast, AivisSpeech voices).
//!
//! AivisSpeech does not report real consonant/vowel lengths in `/audio_query`, so the
//! offline path runs the same deterministic LPC vowel estimator as the real-time path
//! over the *rendered* audio, one [`LipSyncFrame`] per output video frame.

use izumi_avatar_core::error::AvatarError;
use izumi_avatar_core::lipsync::{LipSyncFrame, PcmLipSyncAnalyzer};
use izumi_avatar_core::viseme::Viseme;
use izumi_avatar_core::vowel::VowelProfile;

fn err(msg: impl Into<String>) -> AvatarError {
    AvatarError::Backend(msg.into())
}

/// Decoded PCM audio (interleaved `f32`).
#[derive(Debug, Clone, PartialEq)]
pub struct WavAudio {
    sample_rate: u32,
    channels: u16,
    samples: Vec<f32>,
}

impl WavAudio {
    /// Builds audio from interleaved samples. Fails closed on a zero rate/channel count or a
    /// sample count that is not a whole number of frames.
    pub fn new(sample_rate: u32, channels: u16, samples: Vec<f32>) -> Result<Self, AvatarError> {
        if sample_rate == 0 || channels == 0 {
            return Err(err("sample rate and channels must be > 0"));
        }
        if !samples.len().is_multiple_of(usize::from(channels)) {
            return Err(err("sample count is not a whole number of frames"));
        }
        Ok(Self {
            sample_rate,
            channels,
            samples,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Interleaved samples.
    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    pub fn duration_secs(&self) -> f32 {
        let per_sec = self.sample_rate as f32 * f32::from(self.channels);
        self.samples.len() as f32 / per_sec
    }

    /// Parses RIFF/WAVE with 16/24/32-bit integer PCM or 32-bit float samples.
    pub fn parse(bytes: &[u8]) -> Result<Self, AvatarError> {
        if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
            return Err(err("not a RIFF/WAVE file"));
        }
        let u16_at = |o: usize| u16::from_le_bytes([bytes[o], bytes[o + 1]]);
        let u32_at =
            |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);

        let mut fmt: Option<(u16, u16, u32, u16)> = None; // tag, channels, rate, bits
        let mut data: Option<&[u8]> = None;
        let mut pos = 12;
        while pos + 8 <= bytes.len() {
            let id = &bytes[pos..pos + 4];
            let size = u32_at(pos + 4) as usize;
            let body = pos + 8;
            let streaming = id == b"data" && size == 0xFFFF_FFFF;
            let declared_end = body.saturating_add(size);
            if declared_end > bytes.len() && !streaming {
                if id == b"data" {
                    return Err(err(format!(
                        "WAV data chunk truncated: declares {size} bytes, file has {}",
                        bytes.len().saturating_sub(body)
                    )));
                }
                break;
            }
            let end = declared_end.min(bytes.len());
            if id == b"fmt " && end - body >= 16 {
                let mut tag = u16_at(body);
                if tag == 0xFFFE && end - body >= 26 {
                    tag = u16_at(body + 24); // WAVE_FORMAT_EXTENSIBLE sub-format
                }
                fmt = Some((tag, u16_at(body + 2), u32_at(body + 4), u16_at(body + 14)));
            } else if id == b"data" {
                data = Some(&bytes[body..end]);
            }
            pos = body.saturating_add(size).saturating_add(size & 1);
        }
        let (tag, channels, sample_rate, bits) = fmt.ok_or_else(|| err("WAV has no fmt chunk"))?;
        let data = data.ok_or_else(|| err("WAV has no data chunk"))?;
        let bytes_per_sample = match (tag, bits) {
            (1, 16) => 2,
            (1, 24) => 3,
            (1, 32) | (3, 32) => 4,
            _ => {
                return Err(err(format!(
                    "unsupported WAV format tag {tag} / {bits} bit"
                )))
            }
        };
        if !data
            .len()
            .is_multiple_of(bytes_per_sample * usize::from(channels.max(1)))
        {
            return Err(err(
                "WAV data length is not a whole number of sample frames",
            ));
        }
        let samples: Vec<f32> = match (tag, bits) {
            (1, 16) => data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
                .collect(),
            (1, 24) => data
                .as_chunks::<3>()
                .0
                .iter()
                .map(|b| (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0)
                .collect(),
            (1, 32) => data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| i32::from_le_bytes(*b) as f32 / 2_147_483_648.0)
                .collect(),
            (3, 32) => data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect(),
            _ => {
                return Err(err(format!(
                    "unsupported WAV format tag {tag} / {bits} bit"
                )))
            }
        };
        Self::new(sample_rate, channels, samples)
    }
}

/// One [`LipSyncFrame`] per video frame (`fps`), analysed from the audio slice that starts
/// at that frame. Deterministic: same bytes and fps give identical frames.
pub fn lipsync_frames_from_wav(
    audio: &WavAudio,
    fps: u32,
) -> Result<Vec<LipSyncFrame>, AvatarError> {
    frames(
        audio,
        fps,
        PcmLipSyncAnalyzer::new(audio.sample_rate, audio.channels),
    )
}

/// [`lipsync_frames_from_wav`] with a per-voice vowel profile
/// (`izumi_avatar_core::vowel_profiles::profile_for`); much more accurate on high-pitched voices.
pub fn lipsync_frames_from_wav_with_profile(
    audio: &WavAudio,
    fps: u32,
    profile: &'static VowelProfile,
) -> Result<Vec<LipSyncFrame>, AvatarError> {
    frames(
        audio,
        fps,
        PcmLipSyncAnalyzer::with_profile(audio.sample_rate, audio.channels, profile),
    )
}

fn frames(
    audio: &WavAudio,
    fps: u32,
    mut analyzer: PcmLipSyncAnalyzer,
) -> Result<Vec<LipSyncFrame>, AvatarError> {
    if fps == 0 {
        return Err(err("fps must be > 0"));
    }
    let ch = usize::from(audio.channels);
    let total_frames = audio.samples.len() / ch;
    let frame_count =
        (total_frames as u64 * u64::from(fps)).div_ceil(u64::from(audio.sample_rate)) as usize;
    let mut out = Vec::with_capacity(frame_count);
    for i in 0..frame_count {
        let start = (i as u64 * u64::from(audio.sample_rate) / u64::from(fps)) as usize;
        let end = ((i as u64 + 1) * u64::from(audio.sample_rate) / u64::from(fps)) as usize;
        let end = end.min(total_frames);
        out.push(if start >= end {
            LipSyncFrame::CLOSED
        } else {
            analyzer.analyze_interleaved(&audio.samples[start * ch..end * ch])
        });
    }
    Ok(out)
}

/// Default half-window for [`smooth_viseme_labels`]: `1` = 3-frame window (33 ms at 30 fps).
pub const DEFAULT_VISEME_SMOOTHING_RADIUS: usize = 1;

/// Offline-only temporal smoothing of the `viseme` label (podcast render path).
///
/// `radius` is the half-window (`1` → 3 frames, `0` → no-op). This is a **label** filter: it
/// never touches `mouth_open_y`, `mouth_form`, `rms` or the frame count, so the mouth still opens
/// and closes on the same frame it was detected. Frames whose label is `Sil` are treated as hard
/// boundaries: they are never relabelled, and no talking frame is ever relabelled to `Sil`, so
/// pauses keep their exact in/out timing (`RT-06` barge-in behaviour is unaffected because this
/// function is not used by the real-time analyzer at all).
pub fn smooth_viseme_labels(frames: &mut [LipSyncFrame], radius: usize) {
    if radius == 0 || frames.len() < 3 {
        return;
    }
    let original: Vec<Viseme> = frames.iter().map(|f| f.viseme).collect();
    for (i, frame) in frames.iter_mut().enumerate() {
        if original[i] == Viseme::Sil {
            continue;
        }
        let lo = i.saturating_sub(radius);
        let hi = (i + radius).min(original.len() - 1);
        // Majority vote over the talking frames in the window; `Sil` never votes and ties keep
        // the frame's own label so a genuinely alternating stretch is not overwritten.
        let mut winner = original[i];
        let mut winner_votes = 0usize;
        for label in Viseme::VOWELS {
            let votes = original[lo..=hi].iter().filter(|v| **v == label).count();
            if votes > winner_votes {
                winner = label;
                winner_votes = votes;
            } else if votes == winner_votes && label == original[i] && votes > 0 {
                winner = label;
            }
        }
        frame.viseme = winner;
    }
}

/// [`lipsync_frames_from_wav_with_profile`] followed by [`smooth_viseme_labels`] (offline only).
pub fn lipsync_frames_from_wav_with_profile_smoothed(
    audio: &WavAudio,
    fps: u32,
    profile: &'static VowelProfile,
    smoothing_radius: usize,
) -> Result<Vec<LipSyncFrame>, AvatarError> {
    let mut out = lipsync_frames_from_wav_with_profile(audio, fps, profile)?;
    smooth_viseme_labels(&mut out, smoothing_radius);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav16(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let data_len = (samples.len() * 2) as u32;
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36 + data_len).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&channels.to_le_bytes());
        v.extend_from_slice(&rate.to_le_bytes());
        v.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
        v.extend_from_slice(&(channels * 2).to_le_bytes());
        v.extend_from_slice(&16u16.to_le_bytes());
        v.extend_from_slice(b"LIST");
        v.extend_from_slice(&3u32.to_le_bytes());
        v.extend_from_slice(&[1, 2, 3, 0]); // odd chunk + pad byte
        v.extend_from_slice(b"data");
        v.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            v.extend_from_slice(&s.to_le_bytes());
        }
        v
    }

    #[test]
    fn parses_pcm16_skipping_odd_chunks_and_rejects_garbage() {
        let a = WavAudio::parse(&wav16(24_000, 1, &[0, 16384, -16384])).expect("ok");
        assert_eq!((a.sample_rate, a.channels), (24_000, 1));
        assert_eq!(a.samples, vec![0.0, 0.5, -0.5]);
        assert!(WavAudio::parse(b"nope").is_err());
        assert!(lipsync_frames_from_wav(&a, 0).is_err());
    }

    #[test]
    fn invalid_audio_never_panics_and_malformed_data_fails_closed() {
        assert!(WavAudio::new(24_000, 0, vec![0.0]).is_err());
        assert!(WavAudio::new(0, 1, vec![0.0]).is_err());
        assert!(WavAudio::new(24_000, 2, vec![0.0; 3]).is_err());

        let good = wav16(24_000, 1, &[1, 2, 3, 4, 5, 6]);
        // Truncated: data chunk declares more bytes than the file holds.
        assert!(WavAudio::parse(&good[..good.len() - 4]).is_err());
        // Odd byte count for PCM16 mono.
        let mut odd = wav16(24_000, 1, &[1, 2, 3]);
        let new_len = (odd.len() - 1) as u32;
        let data_len_pos = odd.len() - 6 - 4;
        odd[data_len_pos..data_len_pos + 4].copy_from_slice(&5u32.to_le_bytes());
        odd.truncate(new_len as usize);
        assert!(WavAudio::parse(&odd).is_err());
        // Zero channels in the header.
        let mut zero = wav16(24_000, 1, &[1, 2]);
        zero[22..24].copy_from_slice(&0u16.to_le_bytes());
        assert!(WavAudio::parse(&zero).is_err());
    }

    #[test]
    fn frames_follow_loudness_and_are_deterministic() {
        let rate = 24_000_u32;
        let mut pcm = vec![0_i16; rate as usize / 2]; // 0.5 s silence
        pcm.extend((0..rate as usize / 2).map(|n| {
            (f32::sin(2.0 * std::f32::consts::PI * 700.0 * n as f32 / rate as f32) * 16000.0) as i16
        }));
        let audio = WavAudio::parse(&wav16(rate, 1, &pcm)).expect("ok");
        assert!((audio.duration_secs() - 1.0).abs() < 1e-3);
        let a = lipsync_frames_from_wav(&audio, 30).expect("ok");
        let b = lipsync_frames_from_wav(&audio, 30).expect("ok");
        assert_eq!(a, b);
        assert_eq!(a.len(), 30);
        assert!(a[5].mouth_open_y < 0.01, "silent half is closed");
        assert!(a[25].mouth_open_y > 0.1, "loud half opens the mouth");
    }

    fn frame(viseme: Viseme, open: f32, rms: f32) -> LipSyncFrame {
        LipSyncFrame {
            mouth_open_y: open,
            mouth_form: -0.2,
            rms,
            silence_exceeded_400ms: false,
            viseme,
            viseme_confidence: 0.6,
        }
    }

    #[test]
    fn smoothing_keeps_sil_boundaries_and_never_invents_silence() {
        let labels = [
            Viseme::Sil,
            Viseme::Sil,
            Viseme::A,
            Viseme::E,
            Viseme::A,
            Viseme::I,
            Viseme::U,
            Viseme::Sil,
            Viseme::O,
            Viseme::U,
            Viseme::O,
            Viseme::Sil,
        ];
        let mut frames: Vec<LipSyncFrame> = labels.iter().map(|v| frame(*v, 0.3, 0.2)).collect();
        smooth_viseme_labels(&mut frames, DEFAULT_VISEME_SMOOTHING_RADIUS);

        for (i, label) in labels.iter().enumerate() {
            if *label == Viseme::Sil {
                assert_eq!(frames[i].viseme, Viseme::Sil, "frame {i} must stay silent");
            } else {
                assert_ne!(frames[i].viseme, Viseme::Sil, "frame {i} must stay talking");
            }
        }
        // The isolated A inside A,E,A is voted to A; the isolated U inside O,U,O to O.
        assert_eq!(frames[3].viseme, Viseme::A);
        assert_eq!(frames[9].viseme, Viseme::O);
        let flips_before = labels.windows(2).filter(|w| w[0] != w[1]).count();
        let flips_after = frames
            .windows(2)
            .filter(|w| w[0].viseme != w[1].viseme)
            .count();
        assert!(
            flips_after < flips_before,
            "{flips_after} !< {flips_before}"
        );
    }

    #[test]
    fn smoothing_leaves_mouth_and_energy_untouched_and_radius_zero_is_a_noop() {
        let labels = [Viseme::A, Viseme::E, Viseme::I, Viseme::O];
        let mut frames: Vec<LipSyncFrame> = labels
            .iter()
            .enumerate()
            .map(|(i, v)| frame(*v, 0.1 * i as f32, 0.05 * i as f32))
            .collect();
        let before = frames.clone();

        smooth_viseme_labels(&mut frames, 0);
        assert_eq!(frames, before, "radius 0 must not touch a single frame");

        smooth_viseme_labels(&mut frames, DEFAULT_VISEME_SMOOTHING_RADIUS);
        for (old, new) in before.iter().zip(frames.iter()) {
            assert_eq!(old.mouth_open_y, new.mouth_open_y);
            assert_eq!(old.mouth_form, new.mouth_form);
            assert_eq!(old.rms, new.rms);
            assert_eq!(old.viseme_confidence, new.viseme_confidence);
        }
    }
}
