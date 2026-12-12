use crate::audio_tap::{AudioTapConsumer, LockFreeAudioTelemetry};
use izumi_avatar_core::backend::RigBackend;
use izumi_avatar_core::controller::AvatarController;
use izumi_avatar_core::director::{DirectorCue, LookTarget, PerformanceDirector};
use izumi_avatar_core::error::AvatarError;
use izumi_avatar_core::expression::ExpressionId;
use izumi_avatar_core::lipsync::{LipSyncFrame, PcmLipSyncAnalyzer, SILENCE_THRESHOLD_DBFS};
use izumi_avatar_core::mixer::MixerLayer;
use serde::Serialize;
use std::collections::BTreeMap;

/// Default audio-to-UI latency compensation (`50 ms`, within `40-60 ms`).
pub const DEFAULT_LATENCY_COMPENSATION_MS: u16 = 50;
/// Minimum allowed latency compensation (`40 ms`).
pub const MIN_LATENCY_COMPENSATION_MS: u16 = 40;
/// Maximum allowed latency compensation (`60 ms`).
pub const MAX_LATENCY_COMPENSATION_MS: u16 = 60;

/// Active mixer clip snapshot transmitted to `p2l_runtime.wasm` over IPC.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ActiveClipState {
    pub layer: u8,
    pub clip_name: String,
    pub priority: u8,
}

/// Serializable 30 Hz frame packet sent over `tauri::ipc::Channel` to WebView2 `ui/`.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TalkFramePacket {
    pub timestamp_ms: u64,
    pub mouth_open_y: f32,
    pub mouth_form: f32,
    pub expression: String,
    /// Dominant viseme: `a/i/u/e/o/sil`.
    pub viseme: String,
    pub hand_pose: String,
    pub look_target: String,
    pub active_clips: Vec<ActiveClipState>,
    pub barge_in_active: bool,
}

/// Sink abstraction for `tauri::ipc::Channel<TalkFramePacket>::send`.
pub trait TalkChannelSink {
    fn send_frame(&mut self, packet: TalkFramePacket) -> Result<(), AvatarError>;
}

/// In-memory sink for testing and offline inspection.
#[derive(Debug, Default)]
pub struct VecChannelSink {
    pub packets: Vec<TalkFramePacket>,
}

impl TalkChannelSink for VecChannelSink {
    fn send_frame(&mut self, packet: TalkFramePacket) -> Result<(), AvatarError> {
        self.packets.push(packet);
        Ok(())
    }
}

/// Wraps any `RigBackend` to mirror active layer clips into `TalkFramePacket`.
pub struct TrackingBackend<B: RigBackend> {
    inner: B,
    active_clips: BTreeMap<u8, (String, u8)>,
}

impl<B: RigBackend> TrackingBackend<B> {
    pub fn new(inner: B) -> Self {
        Self {
            inner,
            active_clips: BTreeMap::new(),
        }
    }

    pub fn inner(&self) -> &B {
        &self.inner
    }

    pub fn active_clips(&self) -> Vec<ActiveClipState> {
        self.active_clips
            .iter()
            .map(|(&layer, (clip_name, priority))| ActiveClipState {
                layer,
                clip_name: clip_name.clone(),
                priority: *priority,
            })
            .collect()
    }
}

impl<B: RigBackend> RigBackend for TrackingBackend<B> {
    fn set_behaviors(&mut self, flags: u32) -> Result<(), AvatarError> {
        self.inner.set_behaviors(flags)
    }

    fn play_layer(
        &mut self,
        layer: MixerLayer,
        clip_name: &str,
        priority: u8,
    ) -> Result<(), AvatarError> {
        self.inner.play_layer(layer, clip_name, priority)?;
        let key = layer as u8;
        let should_update = self
            .active_clips
            .get(&key)
            .is_none_or(|(_, active_prio)| priority >= *active_prio);
        if should_update {
            self.active_clips
                .insert(key, (clip_name.to_owned(), priority));
        }
        Ok(())
    }

    fn set_expression(&mut self, code: &str) -> Result<(), AvatarError> {
        self.inner.set_expression(code)
    }

    fn pose_show(&mut self, group: &str, entry: &str) -> Result<(), AvatarError> {
        self.inner.pose_show(group, entry)
    }

    fn set_parameter_override(&mut self, param: &str, value: f32) -> Result<(), AvatarError> {
        self.inner.set_parameter_override(param, value)
    }

    fn update(&mut self, dt_secs: f32) -> Result<(), AvatarError> {
        self.inner.update(dt_secs)
    }

    fn has_clip(&self, clip_name: &str) -> bool {
        self.inner.has_clip(clip_name)
    }

    fn has_pose(&self, group: &str, entry: &str) -> bool {
        self.inner.has_pose(group, entry)
    }

    fn has_expression(&self, code: &str) -> bool {
        self.inner.has_expression(code)
    }
}

/// Coordinates 30 Hz lip-sync, `PerformanceDirector`, and `tauri::ipc::Channel` emission.
pub struct TalkSession<B: RigBackend> {
    ctrl: AvatarController<TrackingBackend<B>>,
    director: PerformanceDirector,
    analyzer: PcmLipSyncAnalyzer,
    audio_rx: AudioTapConsumer,
    telemetry: LockFreeAudioTelemetry,
    latency_comp_ms: u64,
    channels: usize,
    noise_gate_linear: f32,
    silent_tick_buf: Vec<f32>,
}

impl<B: RigBackend> TalkSession<B> {
    pub fn new(
        backend: B,
        seed: u64,
        sample_rate: u32,
        channels: u16,
        audio_rx: AudioTapConsumer,
        latency_compensation_ms: u16,
    ) -> Result<Self, AvatarError> {
        let ctrl = AvatarController::new(TrackingBackend::new(backend))?;
        let telemetry = audio_rx.telemetry().clone();
        let comp = u64::from(
            latency_compensation_ms.clamp(MIN_LATENCY_COMPENSATION_MS, MAX_LATENCY_COMPENSATION_MS),
        );
        let analyzer = PcmLipSyncAnalyzer::new(sample_rate, channels);
        let silent_tick_buf = vec![0.0_f32; analyzer.window_sample_count()];
        let noise_gate_linear = 10.0_f32.powf(SILENCE_THRESHOLD_DBFS / 20.0);
        Ok(Self {
            ctrl,
            director: PerformanceDirector::new(seed),
            analyzer,
            audio_rx,
            telemetry,
            latency_comp_ms: comp,
            channels: usize::from(channels.max(1)),
            noise_gate_linear,
            silent_tick_buf,
        })
    }

    pub fn controller(&self) -> &AvatarController<TrackingBackend<B>> {
        &self.ctrl
    }

    pub fn director(&self) -> &PerformanceDirector {
        &self.director
    }

    pub fn submit_cue(&mut self, cue: DirectorCue) -> Result<(), AvatarError> {
        self.director.submit_cue(cue, &mut self.ctrl)
    }

    /// Runs one 30 Hz tick, reading non-blocking PCM from `rtrb` and emitting `TalkFramePacket`.
    pub fn step_30hz(
        &mut self,
        now_ms: u64,
        sink: &mut impl TalkChannelSink,
    ) -> Result<(), AvatarError> {
        if self.telemetry.take_ipc_barge_in() {
            return self.barge_in_inner(now_ms, sink, false);
        }

        let win = self.analyzer.window_sample_count();
        let samples = self.audio_rx.drain_latest_window(win);
        let frame = if samples.len() < self.channels {
            let rms = self.telemetry.load_rms();
            if rms >= self.noise_gate_linear {
                LipSyncFrame {
                    mouth_open_y: ((rms - self.noise_gate_linear) / 0.25).clamp(0.0, 1.0),
                    mouth_form: 0.0,
                    rms,
                    silence_exceeded_400ms: false,
                    ..LipSyncFrame::CLOSED
                }
            } else {
                // Feed silent tick through PcmLipSyncAnalyzer so 400ms silence timer advances.
                self.analyzer.analyze_interleaved(&self.silent_tick_buf)
            }
        } else {
            self.analyzer.analyze_interleaved(samples)
        };

        self.director.apply_lipsync(frame, &mut self.ctrl)?;
        self.director.tick(1.0 / 30.0, &mut self.ctrl)?;

        sink.send_frame(self.build_packet(now_ms, frame, false))
    }

    /// Executes immediate Barge-In (`<= 1` tick): zeroes audio, clears queue, `head_tilt_listen`.
    pub fn barge_in(
        &mut self,
        now_ms: u64,
        sink: &mut impl TalkChannelSink,
    ) -> Result<(), AvatarError> {
        self.barge_in_inner(now_ms, sink, true)
    }

    fn barge_in_inner(
        &mut self,
        now_ms: u64,
        sink: &mut impl TalkChannelSink,
        trigger_audio_fade: bool,
    ) -> Result<(), AvatarError> {
        if trigger_audio_fade {
            self.telemetry.request_barge_in();
            let _ = self.telemetry.take_ipc_barge_in();
        }
        self.audio_rx.discard_pending();
        self.director
            .on_barge_in(&mut self.ctrl, &mut self.analyzer)?;
        sink.send_frame(self.build_packet(now_ms, LipSyncFrame::CLOSED, true))
    }

    fn build_packet(
        &self,
        now_ms: u64,
        frame: LipSyncFrame,
        barge_in_active: bool,
    ) -> TalkFramePacket {
        let expr = self
            .ctrl
            .current_expression()
            .unwrap_or(ExpressionId::E01)
            .code()
            .to_owned();
        let look = match self.director.look_target() {
            LookTarget::User => "user",
            LookTarget::Board => "board",
        };
        TalkFramePacket {
            timestamp_ms: now_ms.saturating_add(self.latency_comp_ms),
            mouth_open_y: frame.mouth_open_y,
            mouth_form: frame.mouth_form,
            expression: expr,
            viseme: frame.viseme.as_str().to_owned(),
            hand_pose: self.ctrl.current_hand_pose().entry_name().to_owned(),
            look_target: look.to_owned(),
            active_clips: self.ctrl.backend().active_clips(),
            barge_in_active,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_tap::create_audio_tap_pair;
    use izumi_avatar_core::backend::MockRigBackend;
    use izumi_avatar_core::pose::HandPose;

    #[test]
    fn rt06_talk_session_barge_in_closes_mouth_within_one_tick() {
        let sr = 24_000;
        let (mut tx, rx, tel) = create_audio_tap_pair(sr, 4096);
        let mut session = TalkSession::new(
            MockRigBackend::default(),
            101,
            sr,
            1,
            rx,
            DEFAULT_LATENCY_COMPENSATION_MS,
        )
        .expect("init talk session");
        let mut sink = VecChannelSink::default();

        session
            .submit_cue(DirectorCue::ExplicitScript {
                text: "[E02][G:point]こんにちは".to_owned(),
                utterance_duration_secs: 0.1,
            })
            .expect("submit cue");
        for _ in 0..800 {
            let _ = tx.process_sample(0.2);
        }

        session.step_30hz(100, &mut sink).expect("step speaking");
        let first = sink.packets.last().expect("first packet");
        assert!(first.mouth_open_y > 0.1);
        assert_eq!(first.timestamp_ms, 150);
        assert_eq!(first.hand_pose, "hand_point");
        assert!(!first.active_clips.is_empty());
        assert_eq!(tel.underrun_count(), 0);

        session.barge_in(133, &mut sink).expect("barge-in");
        let after = sink.packets.last().expect("barge-in packet");
        assert!(after.barge_in_active);
        assert!(after.mouth_open_y.abs() < f32::EPSILON);
        assert_eq!(after.hand_pose, HandPose::Rest.entry_name());
        assert_eq!(after.look_target, "user");
        assert!(after
            .active_clips
            .iter()
            .any(|c| c.clip_name == "head_tilt_listen"));
        // Audio thread must still observe the Barge-In epoch bump on its next sample.
        let faded = tx.process_sample(0.5);
        assert!((faded - 0.5).abs() < 1e-6);
        let mut final_sample = 1.0_f32;
        for _ in 0..120 {
            final_sample = tx.process_sample(0.5);
        }
        assert!(final_sample.abs() < f32::EPSILON);
        assert_eq!(tel.underrun_count(), 0);
    }

    #[test]
    fn empty_rtrb_below_noise_gate_advances_400ms_silence_timer() {
        let sr = 24_000;
        let (_tx, rx, tel) = create_audio_tap_pair(sr, 4096);
        tel.store_rms(0.001);
        let mut session = TalkSession::new(
            MockRigBackend::default(),
            7,
            sr,
            1,
            rx,
            DEFAULT_LATENCY_COMPENSATION_MS,
        )
        .expect("init talk session");
        let mut sink = VecChannelSink::default();

        for i in 0_u32..15 {
            session
                .step_30hz(u64::from(i) * 33, &mut sink)
                .expect("step silent");
        }
        let last = sink.packets.last().expect("last packet");
        assert!(last.mouth_open_y.abs() < f32::EPSILON);
        assert_eq!(last.look_target, "board");
    }
}
