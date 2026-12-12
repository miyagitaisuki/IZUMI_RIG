//! Offline viseme timeline from a VOICEVOX-compatible `/audio_query` JSON.
//!
//! Reads `accent_phrases[].moras[]` (`consonant`, `consonant_length`, `vowel`, `vowel_length`)
//! and `pause_mora`, so mouth shapes follow the phonemes frame-exactly instead of being guessed
//! from the waveform.
//!
//! IMPORTANT: AivisSpeech Engine documents `consonant_length` / `vowel_length` as unsupported and
//! returns `0.0` for them. [`VisemeTimeline::from_audio_query_json`] therefore rejects a query
//! without real timings (`no usable phoneme timings`) instead of silently producing a
//! motionless mouth. Use the real-time analyzer on the rendered PCM for such engines.

use izumi_avatar_core::error::AvatarError;
use izumi_avatar_core::lipsync::{LipSyncFrame, SILENCE_PAUSE_SECS};
use izumi_avatar_core::viseme::Viseme;
use serde_json::Value;

/// Openness factor while only the consonant is being articulated.
const CONSONANT_OPENNESS: f32 = 0.5;
/// Openness factor for devoiced vowels (uppercase `A I U E O`).
const DEVOICED_OPENNESS: f32 = 0.6;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Segment {
    start: f32,
    end: f32,
    viseme: Viseme,
    openness_scale: f32,
}

/// Frame-exact viseme timeline (seconds from the start of the synthesized audio).
#[derive(Debug, Clone, PartialEq)]
pub struct VisemeTimeline {
    segments: Vec<Segment>,
}

fn err(msg: impl Into<String>) -> AvatarError {
    AvatarError::Backend(msg.into())
}

fn is_bilabial(consonant: &str) -> bool {
    matches!(consonant, "m" | "b" | "p" | "my" | "by" | "py")
}

fn num(v: Option<&Value>) -> f32 {
    v.and_then(Value::as_f64).map_or(0.0, |x| {
        if x.is_finite() && x > 0.0 {
            x as f32
        } else {
            0.0
        }
    })
}

impl VisemeTimeline {
    /// Parses a VOICEVOX-compatible audio query. Durations are `length / speedScale`; the pause
    /// mora is additionally multiplied by `pauseLengthScale`; `prePhonemeLength` /
    /// `postPhonemeLength` become leading/trailing silence. Because engines differ in these
    /// details, call [`Self::fit_to_duration`] with the real WAV length.
    pub fn from_audio_query_json(json: &str) -> Result<Self, AvatarError> {
        let q: Value =
            serde_json::from_str(json).map_err(|e| err(format!("audio_query json: {e}")))?;
        let phrases = q
            .get("accent_phrases")
            .and_then(Value::as_array)
            .ok_or_else(|| err("audio_query has no `accent_phrases` array"))?;
        let speed = match num(q.get("speedScale")) {
            s if s > 0.0 => s,
            _ => 1.0,
        };
        let pause_scale = match q.get("pauseLengthScale").and_then(Value::as_f64) {
            Some(s) if s.is_finite() && s >= 0.0 => s as f32,
            _ => 1.0,
        };

        let mut segments = Vec::new();
        let mut t = 0.0_f32;
        let mut push = |t: &mut f32, len: f32, viseme: Viseme, scale: f32| {
            if len > 0.0 {
                segments.push(Segment {
                    start: *t,
                    end: *t + len,
                    viseme,
                    openness_scale: scale,
                });
                *t += len;
            }
        };

        push(&mut t, num(q.get("prePhonemeLength")), Viseme::Sil, 0.0);
        let mut voiced_secs = 0.0_f32;
        for phrase in phrases {
            let moras = phrase.get("moras").and_then(Value::as_array);
            for mora in moras.into_iter().flatten() {
                let vowel_label = mora.get("vowel").and_then(Value::as_str).unwrap_or("");
                let viseme = Viseme::from_phoneme(vowel_label);
                let consonant = mora.get("consonant").and_then(Value::as_str);
                let c_len = num(mora.get("consonant_length")) / speed;
                let v_len = num(mora.get("vowel_length")) / speed;
                voiced_secs += c_len + v_len;
                match consonant {
                    Some(c) if is_bilabial(c) => push(&mut t, c_len, Viseme::Sil, 0.0),
                    Some(_) => push(&mut t, c_len, viseme, CONSONANT_OPENNESS),
                    None => {}
                }
                let scale = if vowel_label.chars().all(|c| c.is_ascii_uppercase())
                    && viseme != Viseme::Sil
                {
                    DEVOICED_OPENNESS
                } else {
                    1.0
                };
                push(&mut t, v_len, viseme, scale);
            }
            if let Some(p) = phrase.get("pause_mora").filter(|p| !p.is_null()) {
                let len = num(p.get("vowel_length")) / speed * pause_scale;
                push(&mut t, len, Viseme::Sil, 0.0);
            }
        }
        if voiced_secs <= 0.0 {
            return Err(err(
                "no usable phoneme timings: all consonant_length/vowel_length are 0 or missing \
                 (AivisSpeech does not support them; use the real-time PCM analyzer instead)",
            ));
        }
        push(&mut t, num(q.get("postPhonemeLength")), Viseme::Sil, 0.0);
        Ok(Self { segments })
    }

    /// Total length in seconds implied by the query.
    pub fn total_secs(&self) -> f32 {
        self.segments.last().map_or(0.0, |s| s.end)
    }

    /// Uniformly rescales the timeline to the actual audio length (seconds).
    pub fn fit_to_duration(&mut self, actual_secs: f32) -> Result<(), AvatarError> {
        let total = self.total_secs();
        if !(actual_secs.is_finite() && actual_secs > 0.0 && total > 0.0) {
            return Err(err("fit_to_duration needs positive durations"));
        }
        let k = actual_secs / total;
        for s in &mut self.segments {
            s.start *= k;
            s.end *= k;
        }
        Ok(())
    }

    /// Lip-sync frame at time `t` (seconds). Past the end the mouth is closed.
    pub fn frame_at(&self, t: f32) -> LipSyncFrame {
        let idx = self
            .segments
            .partition_point(|s| s.end <= t)
            .min(self.segments.len().saturating_sub(1));
        let Some(seg) = self.segments.get(idx).filter(|s| t >= s.start && t < s.end) else {
            return LipSyncFrame {
                silence_exceeded_400ms: true,
                ..LipSyncFrame::CLOSED
            };
        };
        if seg.viseme == Viseme::Sil {
            // Walk back over contiguous silence to know how long the pause has lasted.
            let mut run_start = seg.start;
            for prev in self.segments[..idx].iter().rev() {
                if prev.viseme != Viseme::Sil {
                    break;
                }
                run_start = prev.start;
            }
            return LipSyncFrame {
                silence_exceeded_400ms: t - run_start > SILENCE_PAUSE_SECS,
                ..LipSyncFrame::CLOSED
            };
        }
        LipSyncFrame {
            mouth_open_y: seg.viseme.openness() * seg.openness_scale,
            mouth_form: seg.viseme.form(),
            rms: 0.0,
            silence_exceeded_400ms: false,
            viseme: seg.viseme,
            viseme_confidence: 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "こんにちは" style query: ko-N-ni-chi-wa, pause, with real timings.
    const QUERY: &str = r#"{
      "accent_phrases":[{"moras":[
        {"text":"コ","consonant":"k","consonant_length":0.05,"vowel":"o","vowel_length":0.10,"pitch":5.0},
        {"text":"ン","consonant":null,"consonant_length":null,"vowel":"N","vowel_length":0.08,"pitch":5.0},
        {"text":"マ","consonant":"m","consonant_length":0.04,"vowel":"a","vowel_length":0.12,"pitch":5.0},
        {"text":"ス","consonant":"s","consonant_length":0.06,"vowel":"U","vowel_length":0.05,"pitch":5.0}
      ],"accent":1,"pause_mora":{"text":"、","consonant":null,"consonant_length":null,"vowel":"pau","vowel_length":0.5,"pitch":0.0},"is_interrogative":false}],
      "speedScale":1.0,"pauseLengthScale":1.0,"prePhonemeLength":0.1,"postPhonemeLength":0.1}"#;

    #[test]
    fn maps_moras_to_frame_exact_visemes() {
        let tl = VisemeTimeline::from_audio_query_json(QUERY).expect("parse");
        // pre 0.1 | k 0.05 | o 0.10 | N 0.08 | m 0.04 | a 0.12 | s 0.06 | U 0.05 | pau 0.5 | post 0.1
        assert!((tl.total_secs() - 1.2).abs() < 1e-4, "{}", tl.total_secs());
        assert_eq!(tl.frame_at(0.05).viseme, Viseme::Sil); // pre-phoneme silence
        let o = tl.frame_at(0.20);
        assert_eq!(o.viseme, Viseme::O);
        assert!((o.mouth_open_y - 0.7).abs() < 1e-4 && o.mouth_form < 0.0);
        assert!((o.viseme_confidence - 1.0).abs() < f32::EPSILON);
        let k = tl.frame_at(0.12); // consonant k: anticipates /o/ at half opening
        assert_eq!(k.viseme, Viseme::O);
        assert!((k.mouth_open_y - 0.35).abs() < 1e-4);
        assert_eq!(tl.frame_at(0.30).viseme, Viseme::Sil); // N closes
        assert_eq!(tl.frame_at(0.35).viseme, Viseme::Sil); // bilabial m closed
        let a = tl.frame_at(0.45);
        assert_eq!(a.viseme, Viseme::A);
        assert!((a.mouth_open_y - 1.0).abs() < 1e-4);
        let u = tl.frame_at(0.57); // devoiced U
        assert_eq!(u.viseme, Viseme::U);
        assert!((u.mouth_open_y - 0.45 * 0.6).abs() < 1e-4);
    }

    #[test]
    fn pause_triggers_silence_flag_after_400ms_and_end_is_closed() {
        let tl = VisemeTimeline::from_audio_query_json(QUERY).expect("parse");
        // pause spans 0.60..1.10; flag only after 0.4 s of continuous silence.
        assert!(!tl.frame_at(0.9).silence_exceeded_400ms);
        assert!(tl.frame_at(1.05).silence_exceeded_400ms);
        let end = tl.frame_at(5.0);
        assert_eq!(end.viseme, Viseme::Sil);
        assert!(end.mouth_open_y.abs() < f32::EPSILON);
    }

    #[test]
    fn speed_scale_and_fit_to_duration() {
        let fast = QUERY.replace("\"speedScale\":1.0", "\"speedScale\":2.0");
        let mut tl = VisemeTimeline::from_audio_query_json(&fast).expect("parse");
        // mora/pause durations halve; pre/post silence stay as given.
        assert!((tl.total_secs() - 0.7).abs() < 1e-4, "{}", tl.total_secs());
        tl.fit_to_duration(2.0).expect("fit");
        assert!((tl.total_secs() - 2.0).abs() < 1e-4);
        assert!(tl.fit_to_duration(0.0).is_err());
    }

    #[test]
    fn rejects_queries_without_real_timings_like_aivisspeech() {
        let zero = r#"{"accent_phrases":[{"moras":[
          {"text":"ア","consonant":null,"consonant_length":0.0,"vowel":"a","vowel_length":0.0,"pitch":0.0}
        ]}],"speedScale":1.0}"#;
        let e = VisemeTimeline::from_audio_query_json(zero).expect_err("no timings");
        assert!(format!("{e}").contains("no usable phoneme timings"));
        assert!(VisemeTimeline::from_audio_query_json("{}").is_err());
        assert!(VisemeTimeline::from_audio_query_json("not json").is_err());
    }
}
