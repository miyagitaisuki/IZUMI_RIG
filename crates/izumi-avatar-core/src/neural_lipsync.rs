//! Pure-Rust neural audio lip-sync ported from `hyperlogue/catchlight` (v0.14.0,
//! commit `7751ea753247b58c37532001e42f94765db2b7c3`, dual-licensed `MIT OR Apache-2.0`).
//!
//! Source files referenced:
//! - `crates/catchlight-extension-expressions/src/lipsync/fft.rs`
//! - `crates/catchlight-extension-expressions/src/lipsync/fitted.rs`
//! - `crates/catchlight-extension-expressions/src/lipsync/mod.rs`
//! - `crates/catchlight-extension-expressions/src/lipsync/shapes.bin` (27,224 bytes)
//!
//! # Honest Scope Note
//! The embedded `shapes.bin` network was fitted on synthesized English and Mandarin speech
//! aligned to 4 acoustic mouth shapes (`open`, `wide`, `round`, `fricative`) at 512-sample
//! hops (24 kHz). Here we deterministically map those shapes—and the full 21-label viseme
//! vocabulary used by Catchlight character models—into `IZUMI_RIG`'s existing 6-viseme
//! [`Viseme`] schema (`A`, `I`, `U`, `E`, `O`, `Sil`) without modifying [`LipSyncFrame`].

use std::sync::LazyLock;

use crate::error::AvatarError;
use crate::lipsync::{inertia_step, LipSyncFrame, SILENCE_PAUSE_SECS, SILENCE_THRESHOLD_DBFS};
use crate::viseme::Viseme;

/// Number of acoustic shapes predicted by `shapes.bin`.
pub const NEURAL_SHAPES: usize = 4;
const OPEN: usize = 0;
const WIDE: usize = 1;
const ROUND: usize = 2;
const FRICATIVE: usize = 3;

const BANDS: usize = 32;
const FEATURES: usize = BANDS + 2;
const CONTEXT: usize = 4;
const HIDDEN: usize = 48;
const INPUTS: usize = FEATURES * CONTEXT;
const FITTED_HOP_SECONDS: f32 = 512.0 / 24_000.0;
const PEAK_KEPT: f32 = 0.9;
const CERTAIN: f32 = 0.9;

const HIGH_HZ: f32 = 3000.0;
const SILENT_MEAN_SQ: f32 = 1e-8;
const PURE_SHARE: f32 = 0.98;
const HANN_POWER: f32 = 0.375;

const SMOOTH_ATTACK_SECS: f32 = 0.025;
const SMOOTH_RELEASE_SECS: f32 = 0.03;
const SMOOTH_BLEND_SECS: f32 = 0.04;
const SMOOTH_REST: f32 = 0.25;

const FLOOR_SINK_SECONDS: f32 = 0.1;
const FLOOR_RISE_DB_PER_SECOND: f32 = 4.0;
const LOUD_SINK_DB_PER_SECOND: f32 = 4.0;
const GATE_DB: f32 = 6.0;
const FULL_BELOW_LOUD_DB: f32 = 3.0;
const RANGE_DB: f32 = 24.0;
const QUIETEST_DB: f32 = -100.0;

/// Minimum supported sample rate (Hz): spectral bands span up to ~4 kHz.
pub const MIN_NEURAL_SAMPLE_RATE: u32 = 8_000;

/// Embedded weights from `hyperlogue/catchlight` `shapes.bin` (`MIT OR Apache-2.0`).
const SHAPES_DATA: &[u8; 4
     * (BANDS
         + 2
         + HIDDEN * INPUTS
         + HIDDEN
         + NEURAL_SHAPES * HIDDEN
         + NEURAL_SHAPES)] = include_bytes!("shapes.bin");

struct Network {
    edges: [f32; BANDS + 2],
    input: Vec<[f32; HIDDEN]>,
    hidden_bias: [f32; HIDDEN],
    output: [[f32; HIDDEN]; NEURAL_SHAPES],
    output_bias: [f32; NEURAL_SHAPES],
}

static NETWORK: LazyLock<Network> = LazyLock::new(|| {
    let mut values = SHAPES_DATA
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&chunk| f32::from_le_bytes(chunk));
    let mut next = || values.next().unwrap_or(0.0);
    let edges = std::array::from_fn(|_| next());
    let by_unit: Vec<[f32; INPUTS]> = (0..HIDDEN)
        .map(|_| std::array::from_fn(|_| next()))
        .collect();
    let input = (0..INPUTS)
        .map(|i| std::array::from_fn(|unit| by_unit[unit][i]))
        .collect();
    let hidden_bias = std::array::from_fn(|_| next());
    let output = std::array::from_fn(|_| std::array::from_fn(|_| next()));
    let output_bias = std::array::from_fn(|_| next());
    Network {
        edges,
        input,
        hidden_bias,
        output,
        output_bias,
    }
});

/// Maps a standard 21-viseme label (Catchlight / Oculus-style + common aliases)
/// deterministically into `IZUMI_RIG`'s 6-viseme [`Viseme`] schema.
///
/// Unknown labels and closures (`sil`, `pp`, `nn`, `cl`, etc.) map to [`Viseme::Sil`].
#[must_use]
pub fn map_viseme_21_to_izumi(label: &str) -> Viseme {
    match label.trim().to_ascii_lowercase().as_str() {
        "aa" | "ae" | "ah" | "a" => Viseme::A,
        "ih" | "iy" | "i" => Viseme::I,
        "uw" | "uh" | "u" => Viseme::U,
        "eh" | "er" | "e" => Viseme::E,
        "oh" | "ao" | "o" => Viseme::O,
        "ss" | "sh" | "ch" | "ff" | "th" => Viseme::I,
        "dd" | "kk" | "rr" => Viseme::E,
        "sil" | "pp" | "nn" | "n" | "cl" | "pau" | "mm" => Viseme::Sil,
        _ => Viseme::Sil,
    }
}

/// Maps Catchlight's 4 smoothed acoustic shape weights (`[open, wide, round, fricative]`)
/// and normalized loudness `open_level` (`0..=1`) into a single dominant [`Viseme`] and
/// confidence score (`0..=1`).
#[must_use]
pub fn map_shapes_to_viseme(weights: [f32; NEURAL_SHAPES], open_level: f32) -> (Viseme, f32) {
    let total: f32 = weights
        .iter()
        .copied()
        .filter(|w| w.is_finite() && *w > 0.0)
        .sum();
    if open_level <= 0.01 || total <= 1e-4 {
        return (Viseme::Sil, 1.0);
    }

    let mut best_idx = OPEN;
    let mut best_w = -1.0_f32;
    for (idx, &w) in weights.iter().enumerate() {
        let val = if w.is_finite() { w } else { 0.0 };
        if val > best_w {
            best_w = val;
            best_idx = idx;
        }
    }

    let confidence = (best_w / total).clamp(0.0, 1.0);
    let viseme = match best_idx {
        OPEN => {
            if weights[WIDE] > weights[OPEN] * 0.45 && weights[WIDE] > weights[ROUND] {
                Viseme::E
            } else if weights[ROUND] > weights[OPEN] * 0.45 {
                Viseme::O
            } else {
                Viseme::A
            }
        }
        WIDE => {
            if weights[OPEN] > weights[WIDE] * 0.45 {
                Viseme::E
            } else {
                Viseme::I
            }
        }
        ROUND => {
            if weights[OPEN] > weights[ROUND] * 0.45 {
                Viseme::O
            } else {
                Viseme::U
            }
        }
        FRICATIVE => {
            if open_level > 0.25 {
                Viseme::I
            } else {
                Viseme::Sil
            }
        }
        _ => Viseme::Sil,
    };

    (viseme, confidence)
}

#[derive(Debug, Clone)]
struct Fft {
    twiddles: Vec<(f32, f32)>,
    reversed: Vec<usize>,
}

impl Fft {
    fn new(n: usize) -> Self {
        let bits = n.trailing_zeros();
        let reversed = (0..n)
            .map(|i| i.reverse_bits() >> (usize::BITS - bits))
            .collect();
        let turns: Vec<(f32, f32)> = (0..n / 2)
            .map(|k| {
                let angle = -std::f32::consts::TAU * k as f32 / n as f32;
                (angle.cos(), angle.sin())
            })
            .collect();
        let mut twiddles = Vec::with_capacity(n.saturating_sub(1));
        let mut half = 1;
        while half < n {
            let stride = n / (2 * half);
            twiddles.extend((0..half).map(|k| turns[k * stride]));
            half *= 2;
        }
        Self { twiddles, reversed }
    }

    fn run(&self, re: &mut [f32], im: &mut [f32]) {
        for (i, &j) in self.reversed.iter().enumerate() {
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let n = re.len();
        let mut half = 1;
        while half < n {
            let twiddles = &self.twiddles[half - 1..2 * half - 1];
            for (re_chunk, im_chunk) in re
                .chunks_exact_mut(2 * half)
                .zip(im.chunks_exact_mut(2 * half))
            {
                let (re_a, re_b) = re_chunk.split_at_mut(half);
                let (im_a, im_b) = im_chunk.split_at_mut(half);
                for ((((ra, rb), ia), ib), &(cos, sin)) in
                    re_a.iter_mut().zip(re_b).zip(im_a).zip(im_b).zip(twiddles)
                {
                    let br = *rb * cos - *ib * sin;
                    let bi = *rb * sin + *ib * cos;
                    *rb = *ra - br;
                    *ib = *ia - bi;
                    *ra += br;
                    *ia += bi;
                }
            }
            half *= 2;
        }
    }
}

#[derive(Debug, Clone)]
struct Fitted {
    bands: Vec<Vec<(usize, f32)>>,
    history: Option<[[f32; FEATURES]; CONTEXT]>,
    peak_energy: f32,
    peak_kept: f32,
}

impl Fitted {
    fn new(sample_rate: f32, window: usize, hop_seconds: f32) -> Self {
        let edges = NETWORK.edges;
        let bands = (0..BANDS)
            .map(|b| {
                let [low, mid, high] = [edges[b], edges[b + 1], edges[b + 2]];
                (1..window / 2)
                    .filter_map(|bin| {
                        let hz = bin as f32 * sample_rate / window as f32;
                        let weight = ((hz - low) / (mid - low)).min((high - hz) / (high - mid));
                        (weight > 0.0).then_some((bin, weight))
                    })
                    .collect()
            })
            .collect();
        Self {
            bands,
            history: None,
            peak_energy: 0.0,
            peak_kept: PEAK_KEPT.powf(hop_seconds / FITTED_HOP_SECONDS),
        }
    }

    fn hear(&mut self, power: &[f32], energy: f32, hiss: f32) -> [f32; NEURAL_SHAPES] {
        let mut features = [0.0_f32; FEATURES];
        for (feature, band) in features.iter_mut().zip(&self.bands) {
            let p: f32 = band.iter().map(|&(bin, w)| power[bin] * w).sum();
            *feature = p.max(1e-12).ln();
        }
        let mean = features[..BANDS].iter().sum::<f32>() / BANDS as f32;
        for feature in &mut features[..BANDS] {
            *feature -= mean;
        }
        self.peak_energy = energy.max(self.peak_energy * self.peak_kept);
        features[BANDS] = hiss;
        features[BANDS + 1] = (energy / self.peak_energy.max(1e-12)).sqrt();

        let history = self.history.get_or_insert([features; CONTEXT]);
        history.rotate_right(1);
        history[0] = features;

        let network = &*NETWORK;
        let mut sums = [0.0_f32; HIDDEN];
        for (weights, x) in network.input.iter().zip(history.iter().flatten()) {
            for (sum, w) in sums.iter_mut().zip(weights) {
                *sum += w * x;
            }
        }
        let hidden: [f32; HIDDEN] =
            std::array::from_fn(|unit| (network.hidden_bias[unit] + sums[unit]).tanh());
        let scores: [f32; NEURAL_SHAPES] = std::array::from_fn(|shape| {
            let sum: f32 = network.output[shape]
                .iter()
                .zip(&hidden)
                .map(|(w, x)| w * x)
                .sum();
            network.output_bias[shape] + sum
        });
        mixture(scores)
    }
}

fn one_hot(shape: usize) -> [f32; NEURAL_SHAPES] {
    std::array::from_fn(|i| if i == shape { 1.0 } else { 0.0 })
}

fn mixture(scores: [f32; NEURAL_SHAPES]) -> [f32; NEURAL_SHAPES] {
    let best = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut weights = scores.map(|s| (s - best).exp());
    let total: f32 = weights.iter().sum();
    if total <= 0.0 || !total.is_finite() {
        return one_hot(OPEN);
    }
    for w in &mut weights {
        *w /= total;
    }
    match weights.iter().position(|&w| w >= CERTAIN) {
        Some(sure) => one_hot(sure),
        None => weights,
    }
}

fn window_size(sample_rate: u32) -> usize {
    (sample_rate as usize / 40).next_power_of_two().max(64)
}

fn tone_shape(hz: f32) -> usize {
    if hz > HIGH_HZ {
        FRICATIVE
    } else if hz > 1800.0 {
        WIDE
    } else if hz < 800.0 {
        ROUND
    } else {
        OPEN
    }
}

#[derive(Debug, Clone, Copy)]
struct Loudness {
    floor: f32,
    loud: f32,
}

impl Default for Loudness {
    fn default() -> Self {
        Self {
            floor: -70.0,
            loud: -26.0,
        }
    }
}

impl Loudness {
    fn hear(&mut self, energy: f32, seconds: f32) -> f32 {
        let db = (10.0 * energy.max(1e-12).log10()).max(QUIETEST_DB);
        self.floor = if db < self.floor {
            self.floor + (db - self.floor) * (1.0 - (-seconds / FLOOR_SINK_SECONDS).exp())
        } else {
            (self.floor + FLOOR_RISE_DB_PER_SECOND * seconds).min(db)
        };
        self.loud = (self.loud - LOUD_SINK_DB_PER_SECOND * seconds)
            .max(db)
            .max(self.floor + RANGE_DB);
        let power = |level_db: f32| 10_f32.powf(level_db / 10.0);
        let gate = power(self.floor + GATE_DB);
        let full = power(self.loud - FULL_BELOW_LOUD_DB);
        ((energy - gate) / (full - gate).max(1e-12)).clamp(0.0, 1.0)
    }
}

/// Pure-Rust neural lip-sync analyzer backed by the 27 KB Catchlight `shapes.bin` MLP.
#[derive(Debug, Clone)]
pub struct NeuralLipSyncAnalyzer {
    sample_rate: u32,
    channels: u16,
    pending: Vec<f32>,
    window: Vec<f32>,
    hop_seconds: f32,
    high_bin: usize,
    fft: Fft,
    re: Vec<f32>,
    im: Vec<f32>,
    power: Vec<f32>,
    fitted: Fitted,
    loudness: Loudness,
    level: f32,
    weights: [f32; NEURAL_SHAPES],
    noise_gate_linear: f32,
    silence_accum_secs: f32,
    last_open_y: f32,
}

impl NeuralLipSyncAnalyzer {
    /// Creates a neural analyzer for interleaved PCM at `sample_rate` Hz.
    ///
    /// # Errors
    /// Returns [`AvatarError::Backend`] if `sample_rate < MIN_NEURAL_SAMPLE_RATE` or `channels == 0`.
    pub fn new(sample_rate: u32, channels: u16) -> Result<Self, AvatarError> {
        if channels == 0 {
            return Err(AvatarError::Backend(
                "neural lip-sync requires channels > 0".to_owned(),
            ));
        }
        if sample_rate < MIN_NEURAL_SAMPLE_RATE {
            return Err(AvatarError::Backend(format!(
                "neural lip-sync requires sample_rate >= {MIN_NEURAL_SAMPLE_RATE} Hz, got {sample_rate}"
            )));
        }

        let rate = sample_rate as f32;
        let size = window_size(sample_rate);
        let hop_seconds = (size / 2) as f32 / rate;
        let bin_hz = rate / size as f32;
        let last = (size - 1) as f32;
        let noise_gate_linear = 10.0_f32.powf(SILENCE_THRESHOLD_DBFS / 20.0);

        Ok(Self {
            sample_rate,
            channels,
            pending: Vec::with_capacity(2 * size),
            window: (0..size)
                .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / last).cos())
                .collect(),
            hop_seconds,
            high_bin: (1..size / 2)
                .find(|&bin| bin as f32 * bin_hz > HIGH_HZ)
                .unwrap_or(size / 2),
            fft: Fft::new(size),
            re: vec![0.0; size],
            im: vec![0.0; size],
            power: vec![0.0; size / 2],
            fitted: Fitted::new(rate, size, hop_seconds),
            loudness: Loudness::default(),
            level: 0.0,
            weights: [0.0; NEURAL_SHAPES],
            noise_gate_linear,
            silence_accum_secs: 0.0,
            last_open_y: 0.0,
        })
    }

    /// Resets internal state on EOF or barge-in, returning a closed frame.
    pub fn reset_closed(&mut self) -> LipSyncFrame {
        self.pending.clear();
        self.fitted.history = None;
        self.fitted.peak_energy = 0.0;
        self.loudness = Loudness::default();
        self.level = 0.0;
        self.weights = [0.0; NEURAL_SHAPES];
        self.silence_accum_secs = 0.0;
        self.last_open_y = 0.0;
        LipSyncFrame::CLOSED
    }

    /// Analyzes one interleaved PCM chunk (`f32` in `[-1.0, 1.0]`) and emits a [`LipSyncFrame`].
    pub fn analyze_interleaved(&mut self, samples: &[f32]) -> LipSyncFrame {
        let ch = usize::from(self.channels);
        let frame_count = samples.len() / ch;
        if frame_count == 0 {
            return LipSyncFrame::CLOSED;
        }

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
            let mono = if frame_valid > 0 {
                acc / frame_valid as f32
            } else {
                0.0
            };
            self.pending.push(mono);
        }

        let size = self.window.len();
        let mut read = 0;
        while self.pending.len().saturating_sub(read) >= size {
            self.hear(read);
            read += size / 2;
        }
        self.pending.drain(..read);

        let dt_secs = frame_count as f32 / self.sample_rate as f32;
        let rms = if valid_samples > 0 {
            (sum_sq / valid_samples as f32).sqrt()
        } else {
            0.0
        };

        if rms < self.noise_gate_linear {
            self.silence_accum_secs += dt_secs;
            self.last_open_y = inertia_step(self.last_open_y, 0.0, dt_secs, false);
            return LipSyncFrame {
                mouth_open_y: self.last_open_y,
                mouth_form: 0.0,
                rms,
                silence_exceeded_400ms: self.silence_accum_secs >= SILENCE_PAUSE_SECS,
                viseme: Viseme::Sil,
                viseme_confidence: 1.0,
            };
        }

        self.silence_accum_secs = 0.0;
        let (viseme, confidence) = map_shapes_to_viseme(self.weights, self.level);
        let open_curve = 1.0 - (1.0 - self.level) * (1.0 - self.level);
        let target_open = if viseme == Viseme::Sil {
            0.0
        } else {
            (open_curve * viseme.openness()).clamp(0.0, 1.0)
        };
        let opening = target_open > self.last_open_y;
        self.last_open_y = inertia_step(self.last_open_y, target_open, dt_secs, opening);

        LipSyncFrame {
            mouth_open_y: self.last_open_y,
            mouth_form: viseme.form(),
            rms,
            silence_exceeded_400ms: false,
            viseme,
            viseme_confidence: confidence,
        }
    }

    fn hear(&mut self, from: usize) {
        let size = self.window.len();
        let samples = &self.pending[from..from + size];
        let mean = samples.iter().sum::<f32>() / size as f32;
        let energy = samples.iter().map(|s| (s - mean) * (s - mean)).sum::<f32>() / size as f32;
        for (((re, im), s), w) in self
            .re
            .iter_mut()
            .zip(&mut self.im)
            .zip(samples)
            .zip(&self.window)
        {
            *re = (s - mean) * w;
            *im = 0.0;
        }
        self.fft.run(&mut self.re, &mut self.im);
        for (p, (re, im)) in self.power.iter_mut().zip(self.re.iter().zip(&self.im)) {
            *p = re * re + im * im;
        }
        let total = f32::max(self.power[1..].iter().sum(), 1e-12);
        let hiss = self.power[self.high_bin..].iter().sum::<f32>() / total;
        let mut peak = 1;
        for bin in 2..self.power.len() {
            if self.power[bin] > self.power[peak] {
                peak = bin;
            }
        }
        let around_peak: f32 = self.power[peak - 1..(peak + 2).min(self.power.len())]
            .iter()
            .sum();

        let weighted = total / (HANN_POWER * (size * size / 2) as f32);
        let heard_energy = if energy < SILENT_MEAN_SQ {
            0.0
        } else {
            weighted
        };
        self.level = self.loudness.hear(heard_energy, self.hop_seconds);

        let likely = self.fitted.hear(&self.power, energy, hiss);
        let shape = if hiss > PURE_SHARE {
            one_hot(FRICATIVE)
        } else if around_peak / total > PURE_SHARE {
            let bin_hz = self.sample_rate as f32 / size as f32;
            one_hot(tone_shape(peak as f32 * bin_hz))
        } else {
            likely
        };
        let open = 1.0 - (1.0 - self.level) * (1.0 - self.level);
        self.step(shape.map(|w| w * open));
    }

    fn step(&mut self, targets: [f32; NEURAL_SHAPES]) {
        let tau = if targets.iter().sum::<f32>() < SMOOTH_REST {
            SMOOTH_RELEASE_SECS
        } else if self.weights.iter().sum::<f32>() < SMOOTH_REST {
            SMOOTH_ATTACK_SECS
        } else {
            SMOOTH_BLEND_SECS
        };
        let k = 1.0 - (-self.hop_seconds / tau).exp();
        for (weight, target) in self.weights.iter_mut().zip(targets) {
            *weight += (target - *weight) * k;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_network_is_finite_and_mel_edges_rise() {
        let network = &*NETWORK;
        assert!(network.edges.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(network.edges[0] > 0.0 && network.edges[BANDS + 1] < 4000.0);
        assert!(network
            .input
            .iter()
            .flatten()
            .chain(&network.hidden_bias)
            .chain(network.output.iter().flatten())
            .chain(&network.output_bias)
            .all(|w| w.is_finite()));
    }

    #[test]
    fn fft_matches_direct_dft() {
        let n = 64;
        let signal: Vec<f32> = (0..n)
            .map(|i| (i as f32 * 0.37).sin() + 0.5 * (i as f32 * 1.9).cos())
            .collect();
        let (mut re, mut im) = (signal.clone(), vec![0.0; n]);
        Fft::new(n).run(&mut re, &mut im);
        for k in 0..n {
            let (mut dr, mut di) = (0.0_f32, 0.0_f32);
            for (t, x) in signal.iter().enumerate() {
                let angle = -std::f32::consts::TAU * (k * t) as f32 / n as f32;
                dr += x * angle.cos();
                di += x * angle.sin();
            }
            assert!((re[k] - dr).abs() < 1e-3 && (im[k] - di).abs() < 1e-3);
        }
    }

    #[test]
    fn maps_all_21_visemes_and_silence_boundary() {
        let cases = [
            ("sil", Viseme::Sil),
            ("PP", Viseme::Sil),
            ("nn", Viseme::Sil),
            ("FF", Viseme::I),
            ("TH", Viseme::I),
            ("SS", Viseme::I),
            ("CH", Viseme::I),
            ("DD", Viseme::E),
            ("kk", Viseme::E),
            ("RR", Viseme::E),
            ("aa", Viseme::A),
            ("ae", Viseme::A),
            ("ah", Viseme::A),
            ("E", Viseme::E),
            ("eh", Viseme::E),
            ("er", Viseme::E),
            ("I", Viseme::I),
            ("ih", Viseme::I),
            ("iy", Viseme::I),
            ("O", Viseme::O),
            ("oh", Viseme::O),
            ("ao", Viseme::O),
            ("U", Viseme::U),
            ("uh", Viseme::U),
            ("uw", Viseme::U),
            ("unknown_label", Viseme::Sil),
        ];
        for (label, expected) in cases {
            assert_eq!(map_viseme_21_to_izumi(label), expected, "label={label}");
        }
    }

    #[test]
    fn silence_and_low_sample_rate_behave_safely() {
        assert!(NeuralLipSyncAnalyzer::new(4_000, 1).is_err());
        assert!(NeuralLipSyncAnalyzer::new(24_000, 0).is_err());

        let mut analyzer = NeuralLipSyncAnalyzer::new(24_000, 1).expect("valid rate");
        let silence = vec![0.0_f32; 800];
        let frame = analyzer.analyze_interleaved(&silence);
        assert_eq!(frame.viseme, Viseme::Sil);
        assert_eq!(frame.mouth_open_y, 0.0);

        let non_finite = vec![f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0];
        let nf_frame = analyzer.analyze_interleaved(&non_finite);
        assert_eq!(nf_frame.viseme, Viseme::Sil);
    }

    #[test]
    fn mixture_respects_certainty_threshold() {
        let mixed = mixture([0.0, 1.1, 1.0, -1.0]);
        assert!(mixed[1] > mixed[2] && mixed[2] > 0.25);
        assert!((mixed.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        assert_eq!(mixture([0.0, 5.0, 0.0, 0.0]), [0.0, 1.0, 0.0, 0.0]);
    }
}
