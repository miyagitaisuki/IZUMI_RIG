use crate::viseme::Viseme;
use crate::vowel::{VowelEstimator, VowelProfile};

/// Noise gate threshold in dBFS (`-45 dBFS`): below this level mouth stays closed.
pub const SILENCE_THRESHOLD_DBFS: f32 = -45.0;

/// Minimum continuous silence duration (seconds) to trigger blink/gaze shift.
pub const SILENCE_PAUSE_SECS: f32 = 0.4;

/// Fast opening rate for asymmetric facial inertia (`Chặng 1`, jaw/eyelid snap open).
pub const INERTIA_K_OPEN: f32 = 11.5;
/// Slow closing rate for asymmetric facial inertia (soft-tissue damping on release).
pub const INERTIA_K_CLOSE: f32 = 7.5;

/// Output parameters computed for one 30 Hz lip-sync frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LipSyncFrame {
    pub mouth_open_y: f32,
    pub mouth_form: f32,
    pub rms: f32,
    pub silence_exceeded_400ms: bool,
    /// Dominant viseme (`Sil` when closed or no vowel could be classified).
    pub viseme: Viseme,
    /// `0.0..=1.0`; how strongly `viseme` is trusted (exact timeline sources report `1.0`).
    pub viseme_confidence: f32,
}

impl LipSyncFrame {
    pub const CLOSED: Self = Self {
        mouth_open_y: 0.0,
        mouth_form: 0.0,
        rms: 0.0,
        silence_exceeded_400ms: false,
        viseme: Viseme::Sil,
        viseme_confidence: 0.0,
    };
}

/// Computes dynamic 30 Hz window size in interleaved samples (`(sample_rate * channels) / 30`).
pub fn dynamic_window_samples(sample_rate: u32, channels: u16) -> usize {
    let sr = usize::try_from(sample_rate).unwrap_or(0);
    let ch = usize::from(channels);
    (sr.saturating_mul(ch) / 30).max(1)
}

/// One asymmetric-inertia step for a facial parameter (`Chặng 1` clean-room dynamics).
///
/// `prev` moves toward `target` by `Δv = 1 - exp(-k·Δt)` with `k = 11.5` while
/// opening and `k = 7.5` while closing, so jaw/eyelid snaps open fast but releases
/// with soft-tissue damping. The exponential form is frame-rate independent: two
/// half-`dt` steps land exactly where one full-`dt` step lands.
///
/// `opening` should be `target > prev`; a non-positive or non-finite `dt_secs`
/// leaves `prev` unchanged (fail-closed for the real-time tick).
pub fn inertia_step(prev: f32, target: f32, dt_secs: f32, opening: bool) -> f32 {
    if !prev.is_finite() || !target.is_finite() || !dt_secs.is_finite() || dt_secs <= 0.0 {
        return prev;
    }
    let k = if opening {
        INERTIA_K_OPEN
    } else {
        INERTIA_K_CLOSE
    };
    let alpha = 1.0 - (-k * dt_secs).exp();
    prev + (target - prev) * alpha
}

/// Pure-Rust PCM RMS + dual-band Goertzel spectral analyzer (`EC-07`, `RT-06`).
#[derive(Debug, Clone)]
pub struct PcmLipSyncAnalyzer {
    sample_rate: u32,
    channels: u16,
    silence_accum_secs: f32,
    noise_gate_linear: f32,
    vowel: VowelEstimator,
    mono: Vec<f32>,
    /// Last emitted `mouth_open_y`; voiced frames ease from here (`Chặng 1` inertia).
    last_open_y: f32,
}

impl PcmLipSyncAnalyzer {
    pub fn new(sample_rate: u32, channels: u16) -> Self {
        // 10^(-45/20) ~= 0.005623413
        let noise_gate_linear = 10.0_f32.powf(SILENCE_THRESHOLD_DBFS / 20.0);
        Self {
            sample_rate: sample_rate.max(1),
            channels: channels.max(1),
            silence_accum_secs: 0.0,
            noise_gate_linear,
            vowel: VowelEstimator::new(sample_rate),
            mono: Vec::new(),
            last_open_y: 0.0,
        }
    }

    /// Like [`Self::new`] but classifies vowels with a per-voice [`VowelProfile`]
    /// (see [`crate::vowel_profiles::profile_for`]).
    pub fn with_profile(sample_rate: u32, channels: u16, profile: &'static VowelProfile) -> Self {
        let mut a = Self::new(sample_rate, channels);
        a.vowel = VowelEstimator::with_profile(sample_rate, profile);
        a
    }

    pub fn window_sample_count(&self) -> usize {
        dynamic_window_samples(self.sample_rate, self.channels)
    }

    /// Resets state on EOF or Barge-In, returning a closed mouth frame (`0.0`).
    pub fn reset_closed(&mut self) -> LipSyncFrame {
        self.silence_accum_secs = 0.0;
        self.last_open_y = 0.0;
        LipSyncFrame::CLOSED
    }

    /// Analyzes one interleaved PCM chunk (`f32` in `[-1.0, 1.0]`).
    pub fn analyze_interleaved(&mut self, samples: &[f32]) -> LipSyncFrame {
        let ch = usize::from(self.channels);
        let frame_count = samples.len() / ch;
        if frame_count == 0 {
            return LipSyncFrame::CLOSED;
        }

        let nyquist_ok = (self.sample_rate as f32) * 0.5 > 1900.0;
        let mut low_state = GoertzelState::new(self.sample_rate, 380.0);
        let mut high_state = GoertzelState::new(self.sample_rate, 1900.0);

        self.mono.clear();
        let mut valid_samples = 0_usize;
        let mut sum_sq = 0.0_f32;
        for frame in samples.chunks_exact(ch) {
            let mut acc = 0.0_f32;
            let mut frame_valid = 0_usize;
            for &s in frame {
                if s.is_finite() {
                    let clamped = s.clamp(-1.0, 1.0);
                    acc += clamped;
                    sum_sq += clamped * clamped;
                    frame_valid += 1;
                    valid_samples += 1;
                }
            }
            let m = if frame_valid > 0 {
                acc / (frame_valid as f32)
            } else {
                0.0
            };
            if nyquist_ok {
                low_state.push(m);
                high_state.push(m);
            }
            self.mono.push(m);
        }

        let rms = if valid_samples > 0 {
            (sum_sq / (valid_samples as f32)).sqrt()
        } else {
            0.0
        };
        let chunk_secs = (frame_count as f32) / (self.sample_rate as f32);

        if rms < self.noise_gate_linear {
            self.silence_accum_secs =
                (self.silence_accum_secs + chunk_secs).min(SILENCE_PAUSE_SECS + 1.0);
            // Silence snaps shut immediately: no inertia lag, so `RT-06` barge-in
            // still closes the mouth within one tick.
            self.last_open_y = 0.0;
            return LipSyncFrame {
                mouth_open_y: 0.0,
                mouth_form: 0.0,
                rms,
                silence_exceeded_400ms: self.silence_accum_secs > SILENCE_PAUSE_SECS,
                viseme: Viseme::Sil,
                viseme_confidence: 0.0,
            };
        }

        self.silence_accum_secs = 0.0;
        let normalized = ((rms - self.noise_gate_linear) / 0.25).clamp(0.0, 1.0);
        let mouth_form = if nyquist_ok {
            let low_e = low_state.power();
            let high_e = high_state.power();
            let total = low_e + high_e;
            if total > 1e-12 {
                ((high_e - low_e) / total).clamp(-1.0, 1.0)
            } else {
                0.0
            }
        } else {
            0.0
        };

        // Blend the vowel classification over the legacy two-band estimate by confidence, so a
        // non-vowel signal (confidence ~0) behaves exactly as before.
        let (viseme, confidence, mouth_form, mouth_target) = match self.vowel.estimate(&self.mono) {
            Some(est) if est.confidence > 0.0 => {
                let c = est.confidence;
                let (mut form, mut open) = (0.0_f32, 0.0_f32);
                for (w, v) in est.weights.iter().zip(Viseme::VOWELS) {
                    form += w * v.form();
                    open += w * v.openness();
                }
                (
                    est.dominant(),
                    c,
                    mouth_form * (1.0 - c) + form * c,
                    normalized * ((1.0 - c) + open * c),
                )
            }
            _ => (Viseme::Sil, 0.0, mouth_form, normalized),
        };

        // `Chặng 1` asymmetric inertia: ease the voiced target from the last emitted
        // value (fast open, damped close). A voiced onset from silence snaps
        // immediately — lip-sync must not lag the first audible tick (`EC-07`
        // first-frame responsiveness) — and silence never reaches this path, so
        // the noise-gate close stays immediate (`RT-06` barge-in).
        let mouth_open_y = if self.last_open_y <= 0.0 {
            mouth_target
        } else {
            let opening = mouth_target > self.last_open_y;
            inertia_step(self.last_open_y, mouth_target, chunk_secs, opening)
        };
        self.last_open_y = mouth_open_y;

        LipSyncFrame {
            mouth_open_y,
            mouth_form,
            rms,
            silence_exceeded_400ms: false,
            viseme,
            viseme_confidence: confidence,
        }
    }
}

struct GoertzelState {
    coeff: f32,
    s_prev: f32,
    s_prev2: f32,
}

impl GoertzelState {
    fn new(sample_rate: u32, target_hz: f32) -> Self {
        let sr = sample_rate as f32;
        let omega = 2.0 * std::f32::consts::PI * (target_hz / sr);
        Self {
            coeff: 2.0 * omega.cos(),
            s_prev: 0.0,
            s_prev2: 0.0,
        }
    }

    fn push(&mut self, sample: f32) {
        let s = sample + self.coeff * self.s_prev - self.s_prev2;
        self.s_prev2 = self.s_prev;
        self.s_prev = s;
    }

    fn power(&self) -> f32 {
        (self.s_prev2 * self.s_prev2 + self.s_prev * self.s_prev
            - self.coeff * self.s_prev * self.s_prev2)
            .max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_wave(freq_hz: f32, sample_rate: u32, duration_secs: f32, amp: f32) -> Vec<f32> {
        let n = (sample_rate as f32 * duration_secs) as usize;
        (0..n)
            .map(|i| {
                let t = (i as f32) / (sample_rate as f32);
                amp * (2.0 * std::f32::consts::PI * freq_hz * t).sin()
            })
            .collect()
    }

    #[test]
    fn ec07_dynamic_window_varies_with_sample_rate_and_channels() {
        assert_eq!(dynamic_window_samples(16_000, 1), 533);
        assert_eq!(dynamic_window_samples(24_000, 1), 800);
        assert_eq!(dynamic_window_samples(48_000, 2), 3200);
        assert_eq!(dynamic_window_samples(0, 0), 1);
    }

    #[test]
    fn ec07_stereo_and_low_nyquist_edge_cases() {
        // Stereo: one silent channel + one active channel above -45 dBFS must still open mouth.
        let mut stereo = PcmLipSyncAnalyzer::new(48_000, 2);
        let win = stereo.window_sample_count();
        assert_eq!(win, 3200);
        let mut interleaved = Vec::with_capacity(win);
        for _ in 0..(win / 2) {
            interleaved.push(0.0_f32);
            interleaved.push(0.10_f32);
        }
        let frame = stereo.analyze_interleaved(&interleaved);
        assert!(frame.mouth_open_y > 0.1);

        // Low sample rate (<= 3800 Hz): Nyquist blocks 1900 Hz, mouth_form must stay neutral (0.0).
        let mut low_sr = PcmLipSyncAnalyzer::new(2_000, 1);
        let wave = sine_wave(380.0, 2_000, 0.1, 0.2);
        let low_frame = low_sr.analyze_interleaved(&wave);
        assert!(low_frame.mouth_open_y > 0.1);
        assert!(low_frame.mouth_form.abs() < f32::EPSILON);
    }

    #[test]
    fn rt06_pcm_lipsync_silence_formants_and_eof() {
        let sr = 24_000;
        let mut analyzer = PcmLipSyncAnalyzer::new(sr, 1);
        let win = analyzer.window_sample_count();
        assert_eq!(win, 800);

        // Low-formant Japanese u/o (~380 Hz) -> mouth_open_y > 0, mouth_form < 0.
        let uo_wave = sine_wave(380.0, sr, 0.1, 0.15);
        let uo_frame = analyzer.analyze_interleaved(&uo_wave[..win]);
        assert!(uo_frame.mouth_open_y > 0.1);
        assert!(uo_frame.mouth_form < -0.3);
        assert!(!uo_frame.silence_exceeded_400ms);

        // High-formant Japanese i/e (~1900 Hz) -> mouth_open_y > 0, mouth_form > 0.
        let ie_wave = sine_wave(1900.0, sr, 0.1, 0.15);
        let ie_frame = analyzer.analyze_interleaved(&ie_wave[..win]);
        assert!(ie_frame.mouth_open_y > 0.1);
        assert!(ie_frame.mouth_form > 0.3);

        // Silence boundary near -45 dBFS (~0.005623): 0.004 stays closed, 0.3s < 0.4s < 0.43s.
        let quiet = vec![0.004_f32; win];
        let mut last = LipSyncFrame::CLOSED;
        for _ in 0..9 {
            last = analyzer.analyze_interleaved(&quiet);
        }
        assert!(last.mouth_open_y.abs() < f32::EPSILON);
        assert!(!last.silence_exceeded_400ms);

        for _ in 0..4 {
            last = analyzer.analyze_interleaved(&quiet);
        }
        assert!(last.silence_exceeded_400ms);

        // EOF / reset closes mouth immediately and clears accumulated silence.
        let eof = analyzer.reset_closed();
        assert!(eof.mouth_open_y.abs() < f32::EPSILON);
        assert!(eof.mouth_form.abs() < f32::EPSILON);
        let after_reset = analyzer.analyze_interleaved(&quiet);
        assert!(!after_reset.silence_exceeded_400ms);
    }

    #[test]
    fn realtime_vowel_blends_into_form_and_open_and_tone_keeps_legacy() {
        use crate::viseme::Viseme;
        use crate::vowel::tests::synth_vowel;
        let sr = 24_000;
        let mut an = PcmLipSyncAnalyzer::new(sr, 1);
        let win = an.window_sample_count();
        let mut check = |v: Viseme, form_sign: f32| {
            let wave = synth_vowel(v, 160.0, sr, 0.2);
            let f = an.analyze_interleaved(&wave[800..800 + win]);
            assert_eq!(f.viseme, v);
            assert!(f.viseme_confidence > 0.5);
            if form_sign != 0.0 {
                assert!(
                    f.mouth_form * form_sign > 0.2,
                    "{v:?} form={}",
                    f.mouth_form
                );
            }
            f
        };
        let a = check(Viseme::A, 0.0); // /a/ is width-neutral
        let i = check(Viseme::I, 1.0);
        let u = check(Viseme::U, -1.0);
        assert!(a.mouth_open_y > i.mouth_open_y, "a opens wider than i");
        assert!(a.mouth_open_y > u.mouth_open_y, "a opens wider than u");
        // A plain sine has no formant structure: viseme stays Sil and legacy path is unchanged.
        let tone = sine_wave(380.0, sr, 0.1, 0.15);
        let f = an.analyze_interleaved(&tone[..win]);
        assert!(f.viseme_confidence < 0.5 && f.mouth_form < -0.3);
    }

    #[test]
    fn inertia_opens_fast_closes_slow_and_ignores_bad_dt() {
        let dt = 1.0 / 30.0;
        let opened = inertia_step(0.0, 1.0, dt, true);
        let closed = inertia_step(1.0, 0.0, dt, false);
        // Each branch must apply its own rate constant (exact `exp` form is pinned
        // down separately by `inertia_is_frame_rate_independent`).
        let expected_open = 1.0 - (-INERTIA_K_OPEN * dt).exp();
        let expected_close = (-INERTIA_K_CLOSE * dt).exp();
        assert!((opened - expected_open).abs() < 1e-6);
        assert!((closed - expected_close).abs() < 1e-6);
        assert!(opened > 1.0 - closed, "opening must outrun closing");
        // Fail-closed: bad dt leaves the value untouched (real-time tick safety).
        assert_eq!(inertia_step(0.4, 1.0, 0.0, true), 0.4);
        assert_eq!(inertia_step(0.4, 1.0, -0.1, true), 0.4);
        assert_eq!(inertia_step(0.4, 1.0, f32::NAN, true), 0.4);
    }

    #[test]
    fn inertia_is_frame_rate_independent() {
        // Two 60 Hz half-steps must land where one 30 Hz full step lands.
        let full = inertia_step(0.2, 0.9, 1.0 / 30.0, true);
        let half = inertia_step(0.2, 0.9, 1.0 / 60.0, true);
        let two_halves = inertia_step(half, 0.9, 1.0 / 60.0, true);
        assert!((full - two_halves).abs() < 1e-5, "{full} vs {two_halves}");
    }

    #[test]
    fn voiced_frames_ease_monotonically_but_silence_snaps_shut() {
        let sr = 24_000;
        let mut an = PcmLipSyncAnalyzer::new(sr, 1);
        let win = an.window_sample_count();
        let loud = sine_wave(1900.0, sr, 0.1, 0.15);
        // Identical input twice: exponential approach must rise monotonically.
        let f1 = an.analyze_interleaved(&loud[..win]);
        let f2 = an.analyze_interleaved(&loud[..win]);
        assert!(f1.mouth_open_y > 0.0, "first voiced frame opens");
        assert!(f2.mouth_open_y >= f1.mouth_open_y, "converges upward");
        // Silence still snaps shut immediately (RT-06 barge-in safety, no inertia lag).
        let quiet = vec![0.004_f32; win];
        let s = an.analyze_interleaved(&quiet);
        assert!(s.mouth_open_y.abs() < f32::EPSILON);
        assert_eq!(s.viseme, Viseme::Sil);
    }
}
