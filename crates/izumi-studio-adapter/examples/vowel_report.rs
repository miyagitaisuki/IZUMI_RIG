//! Measures the LPC vowel estimator on the sustained-vowel fixtures
//! (`tests/fixtures/voices/<voice>/vowel_<v>_t<1..3>.wav`) and prints, per voice x vowel,
//! the median F1/F2, classification accuracy and mean confidence. It changes nothing: use the
//! numbers to decide whether `vowel::PROTOTYPES` needs tuning.
//!
//! ```text
//! cargo run --release -p izumi-studio-adapter --example vowel_report [fixtures_dir] [--decimate N]
//! ```
//!
//! `--decimate N` low-pass filters and keeps every Nth sample before estimating, to test how the
//! estimator depends on the sample rate (the fixtures are 44.1 kHz).

use izumi_avatar_core::viseme::Viseme;
use izumi_avatar_core::vowel::VowelEstimator;
use izumi_studio_adapter::wav_lipsync::WavAudio;
use std::collections::BTreeMap;
use std::path::PathBuf;

const VOICES: [&str; 4] = ["nagi", "izumi", "hana", "fumi"];
const VOWELS: [&str; 5] = ["a", "i", "u", "e", "o"];
/// `prePhonemeLength` / `postPhonemeLength` reported by the engine for these utterances.
const EDGE_SECS: f32 = 0.1;
const WINDOW_SECS: f32 = 0.040;
const HOP_SECS: f32 = 0.010;

#[derive(Default)]
struct Cell {
    f1: Vec<f32>,
    f2: Vec<f32>,
    conf: Vec<f32>,
    hits: usize,
    total: usize,
    windows_seen: usize,
    wrong: BTreeMap<&'static str, usize>,
}

fn median(v: &mut [f32]) -> f32 {
    if v.is_empty() {
        return f32::NAN;
    }
    v.sort_by(f32::total_cmp);
    v[v.len() / 2]
}

/// Windowed-sinc low-pass (cutoff 0.45 of the new Nyquist-limited rate) then keep every `n`th.
fn decimate(x: &[f32], n: usize) -> Vec<f32> {
    if n <= 1 {
        return x.to_vec();
    }
    let half = 8 * n;
    let fc = 0.45 / n as f32;
    let taps: Vec<f32> = (0..=2 * half)
        .map(|i| {
            let t = i as f32 - half as f32;
            let sinc = if t == 0.0 {
                2.0 * fc
            } else {
                (2.0 * std::f32::consts::PI * fc * t).sin() / (std::f32::consts::PI * t)
            };
            let w = 0.5 - 0.5 * (std::f32::consts::PI * i as f32 / half as f32).cos();
            sinc * w
        })
        .collect();
    let gain: f32 = taps.iter().sum();
    (0..x.len() / n)
        .map(|k| {
            let c = k * n;
            taps.iter()
                .enumerate()
                .filter_map(|(i, h)| {
                    (c + i)
                        .checked_sub(half)
                        .and_then(|j| x.get(j))
                        .map(|v| v * h)
                })
                .sum::<f32>()
                / gain
        })
        .collect()
}

fn analyse(
    path: &std::path::Path,
    expected: Viseme,
    dec: usize,
    cell: &mut Cell,
) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let audio = WavAudio::parse(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let rate = audio.sample_rate() / dec as u32;
    let sr = rate as f32;
    let decimated = decimate(audio.samples(), dec);
    let s = decimated.as_slice();
    let peak = s.iter().fold(0.0_f32, |m, x| m.max(x.abs())).max(1e-6);
    let start = (EDGE_SECS * sr) as usize;
    let end = s.len().saturating_sub((EDGE_SECS * sr) as usize);
    let win = (WINDOW_SECS * sr) as usize;
    let hop = ((HOP_SECS * sr) as usize).max(1);
    let mut est = VowelEstimator::new(rate);
    let mut pos = start;
    while pos + win <= end {
        let w = &s[pos..pos + win];
        pos += hop;
        let rms = (w.iter().map(|x| x * x).sum::<f32>() / w.len() as f32).sqrt();
        if rms < 0.05 * peak {
            continue; // fade-in/out of the sustained vowel
        }
        cell.windows_seen += 1;
        let Some(e) = est.estimate(w) else { continue };
        cell.total += 1;
        cell.f1.push(e.f1_hz);
        cell.f2.push(e.f2_hz);
        cell.conf.push(e.confidence);
        let got = e.dominant();
        if got == expected {
            cell.hits += 1;
        } else {
            *cell.wrong.entry(got.as_str()).or_default() += 1;
        }
    }
    Ok(())
}

fn main() -> Result<(), String> {
    let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/voices");
    let mut dec = 1_usize;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--decimate" {
            dec = args
                .next()
                .and_then(|v| v.parse().ok())
                .filter(|&n| n >= 1)
                .ok_or("--decimate needs an integer >= 1")?;
        } else {
            dir = PathBuf::from(a);
        }
    }
    println!(
        "{:<6} {:<2} {:>6} {:>6} {:>6} {:>6} {:>6} {:>7} {:>5}  wrong",
        "voice", "v", "F1med", "F2med", "acc%", "conf", "n", "usable%", "takes"
    );
    let mut grand = (0_usize, 0_usize);
    for voice in VOICES {
        for v in VOWELS {
            let expected = Viseme::from_phoneme(v);
            let mut cell = Cell::default();
            let mut takes = 0;
            for t in 1..=3 {
                let p = dir.join(voice).join(format!("vowel_{v}_t{t}.wav"));
                if p.exists() {
                    analyse(&p, expected, dec, &mut cell)?;
                    takes += 1;
                }
            }
            let acc = 100.0 * cell.hits as f32 / cell.total.max(1) as f32;
            let usable = 100.0 * cell.total as f32 / cell.windows_seen.max(1) as f32;
            let conf = cell.conf.iter().sum::<f32>() / cell.conf.len().max(1) as f32;
            let wrong: Vec<String> = cell.wrong.iter().map(|(k, n)| format!("{k}:{n}")).collect();
            println!(
                "{voice:<6} {v:<2} {:>6.0} {:>6.0} {acc:>6.1} {conf:>6.2} {:>6} {usable:>7.1} {takes:>5}  {}",
                median(&mut cell.f1),
                median(&mut cell.f2),
                cell.total,
                wrong.join(" ")
            );
            grand.0 += cell.hits;
            grand.1 += cell.total;
        }
    }
    println!(
        "overall accuracy: {:.1}% over {} windows",
        100.0 * grand.0 as f32 / grand.1.max(1) as f32,
        grand.1
    );
    Ok(())
}
