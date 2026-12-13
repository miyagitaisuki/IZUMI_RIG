use izumi_avatar_core::backend::MockRigBackend;
use izumi_avatar_core::director::DirectorCue;
use izumi_avatar_core::pose::HandPose;
use izumi_talk_bridge::audio_tap::create_audio_tap_pair;
use izumi_talk_bridge::ipc_loop::{TalkSession, VecChannelSink, DEFAULT_LATENCY_COMPENSATION_MS};
use izumi_talk_bridge::live_budget::{verify_rt08_ram_budget, LiveModelSlot, WebGlContextGuard};

#[test]
fn talk_bridge_end_to_end_cue_lipsync_barge_in_and_budget() {
    let sr = 24_000;
    let (mut tx, rx, tel) = create_audio_tap_pair(sr, 4096);
    let mut session = TalkSession::new(
        MockRigBackend::default(),
        42,
        sr,
        1,
        rx,
        DEFAULT_LATENCY_COMPENSATION_MS,
    )
    .expect("create TalkSession");
    let mut sink = VecChannelSink::default();

    // Explicit [E04][G:point] sets E04 immediately and schedules hand_point after 150-250 ms.
    session
        .submit_cue(DirectorCue::ExplicitScript {
            text: "[E04][G:point]こんにちは！".to_owned(),
            utterance_duration_secs: 0.4,
        })
        .expect("submit cue");

    let mut now_ms = 0_u64;
    for _ in 0..8 {
        for _ in 0..800 {
            let _ = tx.process_sample(0.25);
        }
        now_ms += 33;
        session.step_30hz(now_ms, &mut sink).expect("step 30hz");
    }

    let speaking = sink.packets.last().expect("speaking packet");
    assert_eq!(speaking.expression, "E04");
    assert_eq!(speaking.hand_pose, "hand_point");
    assert!(speaking.mouth_open_y > 0.1);
    assert_eq!(speaking.timestamp_ms, now_ms + 50);
    assert!(speaking
        .active_clips
        .iter()
        .any(|c| c.clip_name == "idle_breath"));

    // Audio-side barge-in signal triggers TalkSession::step_30hz() via take_ipc_barge_in().
    tel.request_barge_in();
    now_ms += 33;
    session
        .step_30hz(now_ms, &mut sink)
        .expect("step after audio-side barge-in");
    let after = sink.packets.last().expect("barge-in packet");
    assert!(after.barge_in_active);
    assert!(after.mouth_open_y.abs() < f32::EPSILON);
    assert_eq!(after.hand_pose, HandPose::Rest.entry_name());
    assert!(after
        .active_clips
        .iter()
        .any(|c| c.clip_name == "head_tilt_listen"));

    let mut faded = 1.0_f32;
    for _ in 0..120 {
        faded = tx.process_sample(0.4);
    }
    assert!(faded.abs() < f32::EPSILON);
    tx.on_eof();
    assert!((tx.process_sample(0.4) - 0.4).abs() < 1e-6);
    assert_eq!(tel.underrun_count(), 0);

    // RT-08 + EC-11 live budget & single-active-model enforcement.
    let mut slot = LiveModelSlot::default();
    assert!(slot.load("izumi", 2049).is_err());
    slot.load("izumi", 2048).expect("load izumi");
    assert!(slot.load("hana", 2048).is_err());
    slot.switch("hana", 2048).expect("switch hana");
    assert_eq!(slot.active_model_id(), Some("hana"));

    let mut guard = WebGlContextGuard::default();
    guard.slot_mut().load("fumi", 2048).expect("load fumi");
    guard.on_context_lost();
    assert!(guard.is_render_paused());
    assert_eq!(guard.on_context_restored().as_deref(), Some("fumi"));

    let cycles = [
        400_000_000,
        410_000_000,
        415_000_000,
        412_000_000,
        418_000_000,
        420_000_000,
        419_000_000,
        422_000_000,
        421_000_000,
        425_000_000,
    ];
    verify_rt08_ram_budget(&cycles, 28_672).expect("within RT-08 budget");
    assert!(verify_rt08_ram_budget(&cycles, 28_673).is_err());
    assert!(verify_rt08_ram_budget(&cycles[..9], 28_672).is_err());
}
