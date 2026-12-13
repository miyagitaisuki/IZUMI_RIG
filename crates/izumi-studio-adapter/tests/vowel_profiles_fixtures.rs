//! Regression: the shipped per-voice profiles must classify the real AivisSpeech vowel
//! fixtures. The profiles were fitted on these same takes, so this guards against regressions in
//! the feature extraction / profile table, not against over-fitting: the honest
//! leave-one-take-out numbers come from `examples/vowel_train.rs`.

use izumi_avatar_core::viseme::Viseme;
use izumi_avatar_core::vowel::VowelEstimator;
use izumi_avatar_core::vowel_profiles::profile_for;
use izumi_studio_adapter::wav_lipsync::{
    lipsync_frames_from_wav_with_profile, lipsync_frames_from_wav_with_profile_smoothed, WavAudio,
    DEFAULT_VISEME_SMOOTHING_RADIUS,
};
use std::path::PathBuf;

const VOWELS: [&str; 5] = ["a", "i", "u", "e", "o"];

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/voices")
}

fn accuracy(voice: &str, vowel: &str, expected: Viseme) -> f32 {
    let profile = profile_for(voice).expect("profile");
    let (mut hit, mut total) = (0_usize, 0_usize);
    for t in 1..=3 {
        let p = dir().join(voice).join(format!("vowel_{vowel}_t{t}.wav"));
        let audio = WavAudio::parse(&std::fs::read(&p).expect("fixture")).expect("wav");
        let rate = audio.sample_rate();
        let s = audio.samples();
        let peak = s.iter().fold(0.0_f32, |m, x| m.max(x.abs()));
        let edge = (0.1 * rate as f32) as usize;
        let (win, hop) = ((0.04 * rate as f32) as usize, (0.01 * rate as f32) as usize);
        let mut est = VowelEstimator::with_profile(rate, profile);
        let mut pos = edge;
        while pos + win <= s.len() - edge {
            let w = &s[pos..pos + win];
            pos += hop;
            let rms = (w.iter().map(|x| x * x).sum::<f32>() / w.len() as f32).sqrt();
            if rms < 0.05 * peak {
                continue;
            }
            if let Some(e) = est.estimate(w) {
                total += 1;
                hit += usize::from(e.dominant() == expected);
            }
        }
    }
    assert!(total > 20, "{voice}/{vowel}: only {total} windows");
    hit as f32 / total as f32
}

#[test]
fn per_voice_profiles_classify_every_vowel() {
    // (voice, minimum accuracy per vowel). fumi's vowels are only ~0.3 s long and う/い are a known
    // gap (about 66% / 76%, below the 80% goal): the floor records today's level, it is not a target.
    for (voice, floor) in [
        ("nagi", 0.90),
        ("izumi", 0.90),
        ("hana", 0.80),
        ("fumi", 0.60),
    ] {
        for (v, expected) in VOWELS.iter().zip(Viseme::VOWELS) {
            let acc = accuracy(voice, v, expected);
            assert!(acc >= floor, "{voice}/{v}: {acc:.2} < {floor}");
        }
    }
}

#[test]
fn wav_path_with_profile_reports_the_right_viseme() {
    let p = dir().join("izumi/vowel_a_t1.wav");
    let audio = WavAudio::parse(&std::fs::read(p).expect("fixture")).expect("wav");
    let frames =
        lipsync_frames_from_wav_with_profile(&audio, 30, profile_for("izumi").expect("profile"))
            .expect("frames");
    let voiced: Vec<_> = frames.iter().filter(|f| f.viseme != Viseme::Sil).collect();
    assert!(voiced.len() >= 10);
    let a = voiced.iter().filter(|f| f.viseme == Viseme::A).count();
    assert!(
        a * 10 >= voiced.len() * 8,
        "{a}/{} frames are A",
        voiced.len()
    );
}

#[test]
fn nagi_real_sentence_smoothed_covers_all_vowels_and_pauses() {
    let p = dir().join("nagi/nagi_aiueo.wav");
    let audio = WavAudio::parse(&std::fs::read(p).expect("fixture")).expect("wav");
    let frames = lipsync_frames_from_wav_with_profile_smoothed(
        &audio,
        30,
        profile_for("nagi").expect("nagi profile"),
        DEFAULT_VISEME_SMOOTHING_RADIUS,
    )
    .expect("smoothed frames");

    assert!(frames.len() >= 90);
    assert!(frames.iter().any(|f| f.viseme == Viseme::Sil));
    for v in Viseme::VOWELS {
        assert!(
            frames.iter().any(|f| f.viseme == v),
            "expected {v:?} in nagi_aiueo.wav"
        );
    }
}
