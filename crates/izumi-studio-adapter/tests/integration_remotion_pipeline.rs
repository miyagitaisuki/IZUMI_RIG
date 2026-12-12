use izumi_avatar_core::backend::MockRigBackend;
use izumi_avatar_core::director::DirectorCue;
use izumi_avatar_core::vowel::VowelProfile;
use izumi_avatar_core::vowel_profiles::profile_for;
use izumi_studio_adapter::audio_query::VisemeTimeline;
use izumi_studio_adapter::remotion::{
    normalize_asset_rel_path, render_sequence_sha256, render_wav_sequence_sha256,
    render_wav_sequence_sha256_with_profile, FrameInput, RemotionRenderConfig,
};
use izumi_studio_adapter::wav_lipsync::WavAudio;

#[test]
fn studio_adapter_end_to_end_remotion_determinism_and_paths() {
    assert_eq!(
        normalize_asset_rel_path("parts\\eye_irides_l.png").expect("valid path"),
        "parts/eye_irides_l.png"
    );
    assert!(normalize_asset_rel_path("parts/việt_nam.png").is_err());

    let speech = vec![0.22_f32; 800];
    let silence = vec![0.0_f32; 800];
    // 10 frames (333 ms at 30 fps) covers the 150-250 ms anticipation window for [G:open].
    let mut frames = Vec::with_capacity(10);
    frames.push(FrameInput {
        cue: Some(DirectorCue::ExplicitScript {
            text: "[E03][G:open]はじめましょう。".to_owned(),
            utterance_duration_secs: 0.35,
        }),
        pcm_samples: &speech,
        lipsync: None,
    });
    for _ in 1..8 {
        frames.push(FrameInput {
            cue: None,
            pcm_samples: &speech,
            lipsync: None,
        });
    }
    frames.push(FrameInput {
        cue: Some(DirectorCue::SlideTransition),
        pcm_samples: &silence,
        lipsync: None,
    });
    frames.push(FrameInput {
        cue: None,
        pcm_samples: &silence,
        lipsync: None,
    });

    let cfg = RemotionRenderConfig {
        fps: 30,
        width: 16,
        height: 16,
        seed: 2026,
    };
    let h1 = render_sequence_sha256(MockRigBackend::default(), cfg, 24_000, 1, &frames)
        .expect("render run 1");
    let h2 = render_sequence_sha256(MockRigBackend::default(), cfg, 24_000, 1, &frames)
        .expect("render run 2");
    assert_eq!(h1, h2);

    // Negative control: changing expression/seed must yield a different aggregate hash.
    let alt_frames = [FrameInput {
        cue: Some(DirectorCue::ExplicitScript {
            text: "[E05]わかりました。".to_owned(),
            utterance_duration_secs: 0.2,
        }),
        pcm_samples: &speech,
        lipsync: None,
    }];
    let h_diff = render_sequence_sha256(MockRigBackend::default(), cfg, 24_000, 1, &alt_frames)
        .expect("render diff");
    assert_ne!(h1, h_diff);
}

#[test]
fn audio_query_timeline_drives_frames_deterministically() {
    let query = r#"{"accent_phrases":[{"moras":[
      {"text":"ア","consonant":null,"consonant_length":null,"vowel":"a","vowel_length":0.2,"pitch":5.0},
      {"text":"イ","consonant":null,"consonant_length":null,"vowel":"i","vowel_length":0.2,"pitch":5.0}
    ]}],"speedScale":1.0,"prePhonemeLength":0.0,"postPhonemeLength":0.0}"#;
    let timeline = VisemeTimeline::from_audio_query_json(query).expect("timeline");
    let silence = vec![0.0_f32; 800];
    let config = RemotionRenderConfig {
        fps: 30,
        width: 16,
        height: 16,
        seed: 9,
    };
    let build = |tl: &VisemeTimeline| -> Vec<FrameInput<'_>> {
        (0..12)
            .map(|n| FrameInput {
                cue: None,
                pcm_samples: &silence,
                lipsync: Some(tl.frame_at(n as f32 / 30.0)),
            })
            .collect()
    };
    let run = |tl: &VisemeTimeline| {
        render_sequence_sha256(MockRigBackend::default(), config, 24_000, 1, &build(tl))
            .expect("render")
    };
    assert_eq!(run(&timeline), run(&timeline));

    // Silent PCM + exact visemes must differ from the PCM-only path (which would stay closed).
    let pcm_only: Vec<FrameInput<'_>> = (0..12)
        .map(|_| FrameInput {
            cue: None,
            pcm_samples: &silence,
            lipsync: None,
        })
        .collect();
    let closed = render_sequence_sha256(MockRigBackend::default(), config, 24_000, 1, &pcm_only)
        .expect("pcm only");
    assert_ne!(run(&timeline), closed);
}

#[test]
fn rendered_wav_drives_offline_pipeline_deterministically() {
    let rate = 24_000_u32;
    let tone = |amp: f32| -> Vec<f32> {
        (0..rate as usize / 2)
            .map(|n| amp * f32::sin(2.0 * std::f32::consts::PI * 700.0 * n as f32 / rate as f32))
            .collect()
    };
    let mut speech = vec![0.0_f32; rate as usize / 4];
    speech.extend(tone(0.5));
    let speech = WavAudio::new(rate, 1, speech).expect("audio");
    let silent = WavAudio::new(rate, 1, vec![0.0; speech.samples().len()]).expect("audio");
    let config = RemotionRenderConfig {
        fps: 30,
        width: 16,
        height: 16,
        seed: 3,
    };
    let run = |a: &WavAudio| {
        render_wav_sequence_sha256(MockRigBackend::default(), config, a, &[]).expect("render")
    };
    assert_eq!(run(&speech), run(&speech));
    assert_ne!(run(&speech), run(&silent), "audio must move the mouth");
}

#[test]
fn wav_render_with_voice_profile_is_deterministic_and_uses_the_profile() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/voices/izumi/vowel_i_t1.wav");
    let audio = WavAudio::parse(&std::fs::read(path).expect("fixture")).expect("wav");
    let config = RemotionRenderConfig {
        fps: 30,
        width: 16,
        height: 16,
        seed: 3,
    };
    let izumi = profile_for("izumi").expect("profile");
    let run = |p: Option<&'static VowelProfile>| {
        match p {
            Some(p) => render_wav_sequence_sha256_with_profile(
                MockRigBackend::default(),
                config,
                &audio,
                &[],
                p,
            ),
            None => render_wav_sequence_sha256(MockRigBackend::default(), config, &audio, &[]),
        }
        .expect("render")
    };
    assert_eq!(run(Some(izumi)), run(Some(izumi)));
    // The generic estimator mislabels izumi's い (see vowel_report); the profile must change it.
    assert_ne!(run(Some(izumi)), run(None));
}
