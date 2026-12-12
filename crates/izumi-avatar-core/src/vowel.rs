//! Real-time Japanese vowel (A/I/U/E/O) estimation from a short PCM window.
//!
//! Method: pre-emphasis + Hann window, LPC (autocorrelation + Levinson-Durbin) spectral envelope
//! evaluated on a 25 Hz grid (200..3200 Hz) -- an envelope, unlike a raw spectrum, does not lock
//! onto pitch harmonics at high F0 -- then a first/second formant peak pick (F1 in 250..950 Hz, F2 as the next local
//! maximum above it, up to 2800 Hz). The (F1, F2) pair is scored against typical Japanese vowel
//! formants. Prototype values are literature-style averages and were only validated against
//! synthetic source-filter vowels (F0 100-250 Hz); above ~250 Hz F0 results are unreliable.
//! Tune [`PROTOTYPES`] with real TTS output.

use crate::viseme::Viseme;

/// `(F1 Hz, F2 Hz)` prototypes in [`Viseme::VOWELS`] order.
pub const PROTOTYPES: [(f32, f32); 5] = [
    (750.0, 1250.0), // a
    (320.0, 2300.0), // i
    (350.0, 1350.0), // u (unrounded in Japanese)
    (500.0, 1950.0), // e
    (500.0, 900.0),  // o
];
const SIGMA_F1: f32 = 120.0;
const SIGMA_F2: f32 = 300.0;

const GRID_LO_HZ: f32 = 200.0;
const GRID_STEP_HZ: f32 = 25.0;
const GRID_LEN: usize = 121; // 200..=3200 Hz
const F1_RANGE: (f32, f32) = (250.0, 950.0);
const F2_MAX_HZ: f32 = 2800.0;
const F2_MIN_GAP_HZ: f32 = 250.0;
const MIN_NYQUIST_HZ: f32 = 3400.0;
const MERGED_F2_OFFSET_HZ: f32 = 400.0;
const MERGED_CONF: f32 = 0.45;

/// Result of one estimation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VowelEstimate {
    /// Soft weights in [`Viseme::VOWELS`] order, summing to 1.
    pub weights: [f32; 5],
    /// `0.0` (not vowel-like / unreliable) .. `1.0`.
    pub confidence: f32,
    pub f1_hz: f32,
    pub f2_hz: f32,
}

impl VowelEstimate {
    pub fn dominant(&self) -> Viseme {
        let mut best = 0;
        for (i, w) in self.weights.iter().enumerate() {
            if *w > self.weights[best] {
                best = i;
            }
        }
        Viseme::VOWELS[best]
    }
}

/// Reusable estimator (keeps scratch buffers; no allocation after the first call per size).
#[derive(Debug, Clone)]
pub struct VowelEstimator {
    sample_rate: u32,
    scratch: Vec<f32>,
}

impl VowelEstimator {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(1),
            scratch: Vec::new(),
        }
    }

    /// Estimates the vowel of a mono window. `None` if the sample rate is too low (Nyquist below
    /// ~3.4 kHz), the window is too short, or no plausible F1/F2 pair exists.
    pub fn estimate(&mut self, mono: &[f32]) -> Option<VowelEstimate> {
        let sr = self.sample_rate as f32;
        if sr * 0.5 < MIN_NYQUIST_HZ || mono.len() < 64 {
            return None;
        }
        let n = mono.len();
        self.scratch.clear();
        self.scratch.reserve(n);
        let mut prev = 0.0_f32;
        for (i, &x) in mono.iter().enumerate() {
            let pre = x - 0.97 * prev;
            prev = x;
            let hann =
                0.5 - 0.5 * (2.0 * std::f32::consts::PI * (i as f32) / (n as f32 - 1.0)).cos();
            self.scratch.push(pre * hann);
        }

        let smooth = lpc_envelope(&self.scratch, sr)?;

        let bin = |hz: f32| ((hz - GRID_LO_HZ) / GRID_STEP_HZ).round() as usize;
        let (f1_lo, f1_hi) = (bin(F1_RANGE.0), bin(F1_RANGE.1));
        // F1 must be a true local maximum (a slope rising toward a higher formant is not F1).
        let k1 = (f1_lo..=f1_hi)
            .filter(|&k| k > 0 && smooth[k] >= smooth[k - 1] && smooth[k] > smooth[k + 1])
            .max_by(|&a, &b| smooth[a].total_cmp(&smooth[b]))?;
        let p1 = smooth[k1];
        if p1 <= 1e-12 {
            return None;
        }
        let f1 = GRID_LO_HZ + GRID_STEP_HZ * (k1 as f32);

        let f2_lo = bin(f1 + F2_MIN_GAP_HZ).max(bin(800.0));
        let f2_hi = bin(F2_MAX_HZ);
        // Strongest *local maximum* (a skirt of F1 is not a formant). If F1 and F2 are so close
        // that LPC merges them into one broad peak (typical for /o/), assume a merged pair with
        // reduced confidence instead of giving up.
        let separate = (f2_lo.max(1)..=f2_hi.min(GRID_LEN - 2))
            .filter(|&k| smooth[k] >= smooth[k - 1] && smooth[k] > smooth[k + 1])
            .max_by(|&a, &b| smooth[a].total_cmp(&smooth[b]));
        let (f2, peak_conf) = match separate {
            Some(k2) => {
                let f2 = GRID_LO_HZ + GRID_STEP_HZ * (k2 as f32);
                // F2 peak must not be buried more than ~25 dB under F1.
                let db = 10.0 * (smooth[k2] / p1).max(1e-12).log10();
                (f2, ((db + 25.0) / 15.0).clamp(0.0, 1.0))
            }
            None => (f1 + MERGED_F2_OFFSET_HZ, MERGED_CONF),
        };
        if peak_conf <= 0.0 {
            return None;
        }

        let mut d = [0.0_f32; 5];
        let mut dmin = f32::MAX;
        for (i, (pf1, pf2)) in PROTOTYPES.iter().enumerate() {
            let a = (f1 - pf1) / SIGMA_F1;
            let b = (f2 - pf2) / SIGMA_F2;
            d[i] = a * a + b * b;
            dmin = dmin.min(d[i]);
        }
        let mut weights = [0.0_f32; 5];
        let mut sum = 0.0;
        for (w, di) in weights.iter_mut().zip(d) {
            *w = (-(di - dmin) * 0.5).exp();
            sum += *w;
        }
        for w in &mut weights {
            *w /= sum;
        }
        let confidence = peak_conf * (-dmin / 8.0).exp();
        Some(VowelEstimate {
            weights,
            confidence,
            f1_hz: f1,
            f2_hz: f2,
        })
    }
}

const LPC_ORDER: usize = 18;

/// LPC power envelope `1 / |A(e^jw)|^2` on the formant grid (`None` for silence/degenerate input).
fn lpc_envelope(x: &[f32], sr: f32) -> Option<[f32; GRID_LEN]> {
    let mut r = [0.0_f64; LPC_ORDER + 1];
    for (lag, rv) in r.iter_mut().enumerate() {
        *rv = x[lag..]
            .iter()
            .zip(x)
            .map(|(a, b)| f64::from(*a) * f64::from(*b))
            .sum();
    }
    if r[0] <= 1e-12 {
        return None;
    }
    r[0] *= 1.0001; // white-noise correction keeps Levinson stable

    let mut a = [0.0_f64; LPC_ORDER + 1];
    a[0] = 1.0;
    let mut err = r[0];
    for i in 1..=LPC_ORDER {
        let mut acc = r[i];
        for j in 1..i {
            acc += a[j] * r[i - j];
        }
        let k = -acc / err;
        let prev = a;
        for j in 1..i {
            a[j] = prev[j] + k * prev[i - j];
        }
        a[i] = k;
        err *= 1.0 - k * k;
        if err <= 1e-12 {
            return None;
        }
    }

    let mut out = [0.0_f32; GRID_LEN];
    for (k, o) in out.iter_mut().enumerate() {
        let w = 2.0 * std::f64::consts::PI * f64::from(GRID_LO_HZ + GRID_STEP_HZ * (k as f32))
            / f64::from(sr);
        let (mut re, mut im) = (0.0_f64, 0.0_f64);
        for (n, an) in a.iter().enumerate() {
            re += an * (w * n as f64).cos();
            im -= an * (w * n as f64).sin();
        }
        *o = (1.0 / (re * re + im * im).max(1e-12)) as f32;
    }
    Some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Source-filter synthetic vowel: impulse train through three two-pole resonators.
    pub(crate) fn synth_vowel(v: Viseme, f0: f32, sr: u32, secs: f32) -> Vec<f32> {
        let (f1, f2) = PROTOTYPES[Viseme::VOWELS.iter().position(|x| *x == v).expect("vowel")];
        let formants = [(f1, 80.0), (f2, 120.0), (2900.0, 200.0)];
        let n = (sr as f32 * secs) as usize;
        let period = (sr as f32 / f0).round() as usize;
        let mut y: Vec<f32> = (0..n)
            .map(|i| if i % period == 0 { 1.0 } else { 0.0 })
            .collect();
        for (f, bw) in formants {
            let r = (-std::f32::consts::PI * bw / sr as f32).exp();
            let theta = 2.0 * std::f32::consts::PI * f / sr as f32;
            let (a1, a2) = (2.0 * r * theta.cos(), -r * r);
            let gain = 1.0 - r;
            let (mut z1, mut z2) = (0.0_f32, 0.0_f32);
            for s in &mut y {
                let out = gain * *s + a1 * z1 + a2 * z2;
                z2 = z1;
                z1 = out;
                *s = out;
            }
        }
        let peak = y.iter().fold(0.0_f32, |m, v| m.max(v.abs())).max(1e-9);
        y.iter().map(|v| v / peak * 0.3).collect()
    }

    #[test]
    fn classifies_synthetic_vowels_across_pitches() {
        let sr = 24_000;
        // Reliable up to F0 ~ 250 Hz (typical female speech); above that the envelope starts
        // following individual pitch harmonics and F1/F2 become ambiguous.
        for f0 in [100.0, 140.0, 200.0, 250.0] {
            for v in Viseme::VOWELS {
                let wave = synth_vowel(v, f0, sr, 0.2);
                let mut est = VowelEstimator::new(sr);
                // Evaluate several 30 Hz windows (800 samples) like the runtime does.
                // Skip the first window: the synthetic filters ring up from zero state there.
                for start in [800, 1600, 2400] {
                    let e = est
                        .estimate(&wave[start..start + 800])
                        .unwrap_or_else(|| panic!("no estimate for {v:?} f0={f0}"));
                    assert_eq!(
                        e.dominant(),
                        v,
                        "f0={f0} start={start} f1={} f2={}",
                        e.f1_hz,
                        e.f2_hz
                    );
                    assert!(e.confidence > 0.25, "{v:?} f0={f0} conf={}", e.confidence);
                }
            }
        }
    }

    #[test]
    fn pure_tone_noise_and_low_sample_rate_are_not_vowels() {
        let sr = 24_000;
        let tone: Vec<f32> = (0..800)
            .map(|i| 0.2 * (2.0 * std::f32::consts::PI * 380.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut est = VowelEstimator::new(sr);
        // A lone tone may look like a merged F1/F2 pair but never with high confidence.
        assert!(est.estimate(&tone).is_none_or(|e| e.confidence < 0.45));
        assert!(est.estimate(&[0.0; 800]).is_none());
        assert!(est.estimate(&tone[..32]).is_none());
        assert!(VowelEstimator::new(6_000).estimate(&tone).is_none());
    }
}
