use izumi_avatar_core::backend::MockRigBackend;
use izumi_avatar_core::director::DirectorCue;
use izumi_studio_adapter::remotion::{
    normalize_asset_rel_path, render_sequence_sha256, FrameInput, RemotionRenderConfig,
};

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
    });
    for _ in 1..8 {
        frames.push(FrameInput {
            cue: None,
            pcm_samples: &speech,
        });
    }
    frames.push(FrameInput {
        cue: Some(DirectorCue::SlideTransition),
        pcm_samples: &silence,
    });
    frames.push(FrameInput {
        cue: None,
        pcm_samples: &silence,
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
    }];
    let h_diff = render_sequence_sha256(MockRigBackend::default(), cfg, 24_000, 1, &alt_frames)
        .expect("render diff");
    assert_ne!(h1, h_diff);
}
