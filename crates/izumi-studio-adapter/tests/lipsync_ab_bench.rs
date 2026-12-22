//! Quantitative A/B comparison between `LipSyncBackend::Lpc` (default & profiled)
//! and `LipSyncBackend::Neural` (Catchlight 27 KB `shapes.bin`) on:
//! 1. Synthetic two-sine fixture (`REQ-06`),
//! 2. Real AivisSpeech vowel takes across all 4 cast voices (`nagi`, `izumi`, `hana`, `fumi`),
//! 3. Real full-sentence `*_aiueo.wav` fixtures.

use std::path::PathBuf;
use std::time::Instant;

use izumi_avatar_core::lipsync::LipSyncFrame;
use izumi_avatar_core::viseme::Viseme;
use izumi_avatar_core::vowel_profiles::profile_for;
use izumi_studio_adapter::wav_lipsync::{
    lipsync_frames_from_wav_with_backend, lipsync_frames_from_wav_with_profile, LipSyncBackend,
    WavAudio,
};

const VOICES: [&str; 4] = ["nagi", "izumi", "hana", "fumi"];
const VOWELS: [(&str, Viseme); 5] = [
    ("a", Viseme::A),
    ("i", Viseme::I),
    ("u", Viseme::U),
    ("e", Viseme::E),
    ("o", Viseme::O),
];

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/voices")
}

fn add_formant_vowel(out: &mut Vec<f32>, sr: u32, secs: f32, f1: f32, f2: f32, amp: f32) {
    let n = (sr as f32 * secs) as usize;
    for i in 0..n {
        let t = i as f32 / sr as f32;
        let s = amp
            * (0.65 * (std::f32::consts::TAU * f1 * t).sin()
                + 0.35 * (std::f32::consts::TAU * f2 * t).sin());
        out.push(s);
    }
}

fn add_silence(out: &mut Vec<f32>, sr: u32, secs: f32) {
    let n = (sr as f32 * secs) as usize;
    out.resize(out.len() + n, 0.0);
}

fn viseme_counts(frames: &[LipSyncFrame]) -> [usize; 6] {
    let mut c = [0_usize; 6];
    for f in frames {
        let idx = match f.viseme {
            Viseme::A => 0,
            Viseme::I => 1,
            Viseme::U => 2,
            Viseme::E => 3,
            Viseme::O => 4,
            Viseme::Sil => 5,
        };
        c[idx] += 1;
    }
    c
}

#[test]
fn ab_benchmark_lpc_vs_neural_on_japanese_like_fixture() {
    let sr = 24_000_u32;
    let fps = 30_u32;
    let mut pcm = Vec::new();
    add_silence(&mut pcm, sr, 0.4);
    add_formant_vowel(&mut pcm, sr, 0.5, 730.0, 1090.0, 0.30);
    add_formant_vowel(&mut pcm, sr, 0.5, 270.0, 2290.0, 0.30);
    add_formant_vowel(&mut pcm, sr, 0.5, 300.0, 870.0, 0.30);
    add_formant_vowel(&mut pcm, sr, 0.5, 530.0, 1840.0, 0.30);
    add_formant_vowel(&mut pcm, sr, 0.5, 570.0, 840.0, 0.30);
    add_silence(&mut pcm, sr, 0.4);

    let duration_secs = pcm.len() as f64 / f64::from(sr);
    let audio = WavAudio::new(sr, 1, pcm).expect("valid wav");

    let t0 = Instant::now();
    let lpc =
        lipsync_frames_from_wav_with_backend(&audio, fps, LipSyncBackend::Lpc).expect("lpc run");
    let lpc_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let t1 = Instant::now();
    let neural = lipsync_frames_from_wav_with_backend(&audio, fps, LipSyncBackend::Neural)
        .expect("neural run");
    let neural_ms = t1.elapsed().as_secs_f64() * 1000.0;

    let lpc_c = viseme_counts(&lpc);
    let neu_c = viseme_counts(&neural);

    let lpc_sil_head = lpc[..10].iter().filter(|f| f.viseme == Viseme::Sil).count();
    let lpc_sil_tail = lpc[lpc.len() - 10..]
        .iter()
        .filter(|f| f.viseme == Viseme::Sil)
        .count();
    let neu_sil_head = neural[..10]
        .iter()
        .filter(|f| f.viseme == Viseme::Sil)
        .count();
    let neu_sil_tail = neural[neural.len() - 10..]
        .iter()
        .filter(|f| f.viseme == Viseme::Sil)
        .count();

    println!("### Synthetic 2-sine fixture");
    println!("| Backend | Duration (s) | Frames | Time (ms) | ms/sec | A/I/U/E/O/Sil | Sil head/10 | Sil tail/10 |");
    println!("|---|---|---|---|---|---|---|---|");
    println!(
        "| Lpc | {:.2} | {} | {:.3} | {:.3} | {}/{}/{}/{}/{}/{} | {} | {} |",
        duration_secs,
        lpc.len(),
        lpc_ms,
        lpc_ms / duration_secs,
        lpc_c[0],
        lpc_c[1],
        lpc_c[2],
        lpc_c[3],
        lpc_c[4],
        lpc_c[5],
        lpc_sil_head,
        lpc_sil_tail
    );
    println!(
        "| Neural | {:.2} | {} | {:.3} | {:.3} | {}/{}/{}/{}/{}/{} | {} | {} |",
        duration_secs,
        neural.len(),
        neural_ms,
        neural_ms / duration_secs,
        neu_c[0],
        neu_c[1],
        neu_c[2],
        neu_c[3],
        neu_c[4],
        neu_c[5],
        neu_sil_head,
        neu_sil_tail
    );

    assert_eq!(lpc.len(), neural.len());
    assert_eq!(lpc_sil_head, 10);
    assert_eq!(neu_sil_head, 10);
    assert_eq!(lpc_sil_tail, 10);
    assert_eq!(neu_sil_tail, 10);
}

fn score_vowel_frames(frames: &[LipSyncFrame], expected: Viseme) -> (usize, usize) {
    let mut hit = 0_usize;
    let mut total = 0_usize;
    for f in frames {
        if f.viseme == Viseme::Sil {
            continue;
        }
        total += 1;
        if f.viseme == expected {
            hit += 1;
        }
    }
    (hit, total)
}

#[test]
fn ab_benchmark_real_aivisspeech_four_voices() {
    let root = fixtures_dir();
    let fps = 30_u32;

    println!("\n### Real AivisSpeech vowel takes (60 WAVs, 3 takes x 5 vowels x 4 voices)");
    println!(
        "| Voice | Lpc (default) | Lpc + Profile | Neural (Catchlight 27KB) | Neural A/I/U/E/O |"
    );
    println!("|---|---|---|---|---|");

    for voice in VOICES {
        let profile = profile_for(voice).expect("voice profile");
        let (mut lpc_h, mut lpc_t) = (0_usize, 0_usize);
        let (mut prof_h, mut prof_t) = (0_usize, 0_usize);
        let (mut neu_h, mut neu_t) = (0_usize, 0_usize);
        let mut neu_per_vowel = Vec::new();

        for (v_name, expected) in VOWELS {
            let (mut vh, mut vt) = (0_usize, 0_usize);
            for t in 1..=3 {
                let path = root.join(voice).join(format!("vowel_{v_name}_t{t}.wav"));
                let bytes = std::fs::read(&path).expect("read fixture wav");
                let audio = WavAudio::parse(&bytes).expect("parse wav");

                let lpc_f = lipsync_frames_from_wav_with_backend(&audio, fps, LipSyncBackend::Lpc)
                    .expect("lpc");
                let prof_f = lipsync_frames_from_wav_with_profile(&audio, fps, profile)
                    .expect("lpc profile");
                let neu_f =
                    lipsync_frames_from_wav_with_backend(&audio, fps, LipSyncBackend::Neural)
                        .expect("neural");

                let (h, tot) = score_vowel_frames(&lpc_f, expected);
                lpc_h += h;
                lpc_t += tot;
                let (h, tot) = score_vowel_frames(&prof_f, expected);
                prof_h += h;
                prof_t += tot;
                let (h, tot) = score_vowel_frames(&neu_f, expected);
                neu_h += h;
                neu_t += tot;
                vh += h;
                vt += tot;
            }
            let pct = if vt > 0 {
                100.0 * vh as f64 / vt as f64
            } else {
                0.0
            };
            neu_per_vowel.push(format!("{pct:.0}%"));
        }

        let lpc_pct = if lpc_t > 0 {
            100.0 * lpc_h as f64 / lpc_t as f64
        } else {
            0.0
        };
        let prof_pct = if prof_t > 0 {
            100.0 * prof_h as f64 / prof_t as f64
        } else {
            0.0
        };
        let neu_pct = if neu_t > 0 {
            100.0 * neu_h as f64 / neu_t as f64
        } else {
            0.0
        };
        println!(
            "| `{voice}` | {lpc_pct:.1}% ({lpc_h}/{lpc_t}) | {prof_pct:.1}% ({prof_h}/{prof_t}) | {neu_pct:.1}% ({neu_h}/{neu_t}) | {} |",
            neu_per_vowel.join("/")
        );
        assert!(neu_t > 0, "neural produced voiced frames for {voice}");
    }

    println!("\n### Real AivisSpeech full sentences (`*_aiueo.wav`)");
    println!("| Voice | Duration (s) | Lpc ms/s | Lpc A/I/U/E/O/Sil | Neural ms/s | Neural A/I/U/E/O/Sil |");
    println!("|---|---|---|---|---|---|");

    for voice in VOICES {
        let path = root.join(voice).join(format!("{voice}_aiueo.wav"));
        let bytes = std::fs::read(&path).expect("read sentence wav");
        let audio = WavAudio::parse(&bytes).expect("parse sentence wav");
        let dur = f64::from(audio.duration_secs());

        let t0 = Instant::now();
        let lpc_f =
            lipsync_frames_from_wav_with_backend(&audio, fps, LipSyncBackend::Lpc).expect("lpc");
        let lpc_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = Instant::now();
        let neu_f = lipsync_frames_from_wav_with_backend(&audio, fps, LipSyncBackend::Neural)
            .expect("neural");
        let neu_ms = t1.elapsed().as_secs_f64() * 1000.0;

        let lc = viseme_counts(&lpc_f);
        let nc = viseme_counts(&neu_f);
        println!(
            "| `{voice}` | {dur:.2} | {:.3} | {}/{}/{}/{}/{}/{} | {:.3} | {}/{}/{}/{}/{}/{} |",
            lpc_ms / dur,
            lc[0],
            lc[1],
            lc[2],
            lc[3],
            lc[4],
            lc[5],
            neu_ms / dur,
            nc[0],
            nc[1],
            nc[2],
            nc[3],
            nc[4],
            nc[5],
        );
        assert_eq!(lpc_f.len(), neu_f.len());
    }
}
