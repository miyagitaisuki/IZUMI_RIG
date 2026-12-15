use crate::backend::{RigBackend, MAX_STEP_DT_SECS};
use crate::controller::AvatarController;
use crate::error::AvatarError;
use crate::lipsync::{LipSyncFrame, PcmLipSyncAnalyzer};
use crate::mixer::CoreClip;
use crate::pose::HandPose;
use std::collections::VecDeque;

/// Minimum anticipation lead time in seconds (`150 ms`).
pub const ANTICIPATION_MIN_SECS: f32 = 0.15;
/// Maximum anticipation lead time in seconds (`250 ms`).
pub const ANTICIPATION_MAX_SECS: f32 = 0.25;
/// Minimum cooldown between two hand gestures in seconds (`2.5 s`).
pub const HAND_GESTURE_COOLDOWN_SECS: f32 = 2.5;

/// Gaze target for `look_at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookTarget {
    User,
    Board,
}

/// Cue inputs fed into `PerformanceDirector`.
#[derive(Debug, Clone, PartialEq)]
pub enum DirectorCue {
    ExplicitScript {
        text: String,
        utterance_duration_secs: f32,
    },
    SlideTransition,
    SilencePauseOver400ms,
}

/// Pending scheduled action after anticipation lead-in.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduledGesture {
    pub execute_at_secs: f32,
    pub hand_pose: Option<HandPose>,
    pub clip: Option<CoreClip>,
    pub look_target: Option<LookTarget>,
}

/// Deterministic `SplitMix64` PRNG for Remotion frame-level determinism (`RT-07`).
#[derive(Debug, Clone)]
pub struct SeededRng {
    state: u64,
}

impl SeededRng {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Returns a deterministic `f32` in `[0.0, 1.0)`.
    pub fn next_unit_f32(&mut self) -> f32 {
        let top24 = (self.next_u64() >> 40) as u32;
        (top24 as f32) / ((1_u32 << 24) as f32)
    }
}

/// Rule-based & tag-driven AI performance director (`EC-05`, `EC-06`, `RT-06`).
#[derive(Debug, Clone)]
pub struct PerformanceDirector {
    rng: SeededRng,
    clock_secs: f32,
    last_hand_gesture_secs: f32,
    look_target: LookTarget,
    in_silence_pause: bool,
    queue: VecDeque<ScheduledGesture>,
}

impl PerformanceDirector {
    pub fn new(seed: u64) -> Self {
        Self {
            rng: SeededRng::new(seed),
            clock_secs: 0.0,
            // Allow immediate first hand gesture at t = 0.0.
            last_hand_gesture_secs: -HAND_GESTURE_COOLDOWN_SECS,
            look_target: LookTarget::User,
            in_silence_pause: false,
            queue: VecDeque::new(),
        }
    }

    pub fn look_target(&self) -> LookTarget {
        self.look_target
    }

    pub fn pending_count(&self) -> usize {
        self.queue.len()
    }

    /// Computes anticipation lead time (`0.0` if utterance < `150 ms` per `EC-06`).
    pub fn anticipation_secs(&mut self, utterance_duration_secs: f32) -> f32 {
        if !utterance_duration_secs.is_finite() || utterance_duration_secs < ANTICIPATION_MIN_SECS {
            return 0.0;
        }
        let jitter = self.rng.next_unit_f32();
        ANTICIPATION_MIN_SECS + jitter * (ANTICIPATION_MAX_SECS - ANTICIPATION_MIN_SECS)
    }

    /// Processes a cue, prioritizing explicit tags over the 3 fallback rules.
    pub fn submit_cue<B: RigBackend>(
        &mut self,
        cue: DirectorCue,
        ctrl: &mut AvatarController<B>,
    ) -> Result<(), AvatarError> {
        match cue {
            DirectorCue::SlideTransition => {
                self.schedule_gesture(
                    0.0,
                    Some(HandPose::Point),
                    Some(CoreClip::BodyTurnBoardL),
                    Some(LookTarget::Board),
                );
            }
            DirectorCue::SilencePauseOver400ms => {
                let next_look = if self.look_target == LookTarget::User {
                    LookTarget::Board
                } else {
                    LookTarget::User
                };
                self.apply_look_target(next_look, ctrl)?;
            }
            DirectorCue::ExplicitScript {
                text,
                utterance_duration_secs,
            } => {
                let mut had_explicit_gesture = false;
                let lead = self.anticipation_secs(utterance_duration_secs);

                for token in extract_bracket_tags(&text) {
                    if is_expression_code(&token) {
                        ctrl.apply_expression_tag(&token)?;
                    } else if let Some(pose) = parse_hand_gesture_tag(&token) {
                        had_explicit_gesture = true;
                        self.schedule_gesture(lead, Some(pose), None, None);
                    } else if let Some(clip) = parse_clip_gesture_tag(&token) {
                        had_explicit_gesture = true;
                        self.schedule_gesture(lead, None, Some(clip), None);
                    } else if let Some(look) = parse_look_tag(&token) {
                        self.apply_look_target(look, ctrl)?;
                    }
                }

                if !had_explicit_gesture {
                    if text.contains('?') || text.contains('？') {
                        self.schedule_gesture(lead, None, Some(CoreClip::HeadTiltCurious), None);
                    } else if text.contains('!') || text.contains('！') {
                        self.schedule_gesture(lead, None, Some(CoreClip::BodyBounce), None);
                    }
                }
            }
        }
        self.flush_due(ctrl)
    }

    /// Advances director clock and applies due gestures, keeping step duration synced with rig.
    pub fn tick<B: RigBackend>(
        &mut self,
        dt_secs: f32,
        ctrl: &mut AvatarController<B>,
    ) -> Result<(), AvatarError> {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return Ok(());
        }
        let mut remaining = dt_secs.min(60.0);
        while remaining > 1e-6 {
            let step = remaining.min(MAX_STEP_DT_SECS);
            self.clock_secs += step;
            self.flush_due(ctrl)?;
            ctrl.step(step)?;
            remaining -= step;
        }
        Ok(())
    }

    /// Pushes `LipSyncFrame` to mouth overrides and edge-triggers `SilencePauseOver400ms`.
    pub fn apply_lipsync<B: RigBackend>(
        &mut self,
        frame: LipSyncFrame,
        ctrl: &mut AvatarController<B>,
    ) -> Result<(), AvatarError> {
        ctrl.backend_mut()
            .set_parameter_override("ParamMouthOpenY", frame.mouth_open_y)?;
        ctrl.backend_mut()
            .set_parameter_override("ParamMouthForm", frame.mouth_form)?;
        if frame.silence_exceeded_400ms && !self.in_silence_pause {
            self.in_silence_pause = true;
            self.submit_cue(DirectorCue::SilencePauseOver400ms, ctrl)?;
        } else if !frame.silence_exceeded_400ms {
            self.in_silence_pause = false;
        }
        Ok(())
    }

    /// Handles Barge-In immediately: clears queue, resets hand to `hand_rest`, closes mouth,
    /// triggers `head_tilt_listen`, and looks at user (`EC-05`, `RT-06`).
    pub fn on_barge_in<B: RigBackend>(
        &mut self,
        ctrl: &mut AvatarController<B>,
        analyzer: &mut PcmLipSyncAnalyzer,
    ) -> Result<(), AvatarError> {
        let step = 1.0 / 30.0;
        self.queue.clear();
        self.in_silence_pause = false;
        self.apply_look_target(LookTarget::User, ctrl)?;
        ctrl.set_hand_pose(HandPose::Rest)?;
        // Priority 4 allows subsequent MicroAccents clips in the next turn to replace cleanly.
        ctrl.play_core_clip(CoreClip::HeadTiltListen, 4)?;
        let closed = analyzer.reset_closed();
        self.apply_lipsync(closed, ctrl)?;
        self.clock_secs += step;
        self.last_hand_gesture_secs = self.clock_secs - HAND_GESTURE_COOLDOWN_SECS;
        ctrl.step(step)
    }

    fn apply_look_target<B: RigBackend>(
        &mut self,
        target: LookTarget,
        ctrl: &mut AvatarController<B>,
    ) -> Result<(), AvatarError> {
        self.look_target = target;
        let (eye_x, head_yaw) = match target {
            LookTarget::User => (0.0_f32, 0.0_f32),
            LookTarget::Board => (-0.6_f32, -8.0_f32),
        };
        ctrl.backend_mut()
            .set_parameter_override("ParamEyeBallX", eye_x)?;
        ctrl.backend_mut()
            .set_parameter_override("ParamAngleX", head_yaw)?;
        Ok(())
    }

    fn schedule_gesture(
        &mut self,
        lead_secs: f32,
        hand_pose: Option<HandPose>,
        clip: Option<CoreClip>,
        look_target: Option<LookTarget>,
    ) {
        self.queue.push_back(ScheduledGesture {
            execute_at_secs: self.clock_secs + lead_secs,
            hand_pose,
            clip,
            look_target,
        });
    }

    fn flush_due<B: RigBackend>(
        &mut self,
        ctrl: &mut AvatarController<B>,
    ) -> Result<(), AvatarError> {
        let mut remaining = VecDeque::new();
        while let Some(item) = self.queue.pop_front() {
            if item.execute_at_secs <= self.clock_secs + 1e-6 {
                if let Some(pose) = item.hand_pose {
                    if self.clock_secs - self.last_hand_gesture_secs + 1e-6
                        >= HAND_GESTURE_COOLDOWN_SECS
                    {
                        ctrl.set_hand_pose(pose)?;
                        self.last_hand_gesture_secs = self.clock_secs;
                    }
                }
                if let Some(clip) = item.clip {
                    ctrl.play_core_clip(clip, 4)?;
                }
                if let Some(look) = item.look_target {
                    self.apply_look_target(look, ctrl)?;
                }
            } else {
                remaining.push_back(item);
            }
        }
        self.queue = remaining;
        Ok(())
    }
}

fn extract_bracket_tags(text: &str) -> Vec<String> {
    let mut tags = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('[') {
        let after_start = &rest[start + 1..];
        if let Some(end) = after_start.find(']') {
            let inner = &after_start[..end];
            let clean = match inner.rfind('[') {
                Some(nested) => &inner[nested + 1..],
                None => inner,
            };
            tags.push(clean.trim().to_owned());
            rest = &after_start[end + 1..];
        } else {
            break;
        }
    }
    tags
}

fn is_expression_code(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() >= 2
        && (bytes[0] == b'E' || bytes[0] == b'e')
        && bytes[1..].iter().all(u8::is_ascii_digit)
}

fn parse_hand_gesture_tag(tag: &str) -> Option<HandPose> {
    match tag.to_ascii_lowercase().as_str() {
        "g:rest" => Some(HandPose::Rest),
        "g:open" => Some(HandPose::Open),
        "g:point" => Some(HandPose::Point),
        "g:count" => Some(HandPose::Count),
        "g:chin" => Some(HandPose::Chin),
        _ => None,
    }
}

fn parse_clip_gesture_tag(tag: &str) -> Option<CoreClip> {
    match tag.to_ascii_lowercase().as_str() {
        "g:sigh" => Some(CoreClip::BodySigh),
        "g:bounce" => Some(CoreClip::BodyBounce),
        "g:nod" => Some(CoreClip::HeadNod),
        "g:lean" => Some(CoreClip::BodyLeanForward),
        "g:shake" => Some(CoreClip::HeadShake),
        "g:turn" => Some(CoreClip::BodyTurnBoardL),
        _ => None,
    }
}

fn parse_look_tag(tag: &str) -> Option<LookTarget> {
    match tag.to_ascii_lowercase().as_str() {
        "look:board" => Some(LookTarget::Board),
        "look:user" => Some(LookTarget::User),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::MockRigBackend;
    use crate::expression::ExpressionId;
    use crate::mixer::MixerLayer;

    #[test]
    fn ec06_anticipation_cooldown_and_tag_filtering() {
        let mut dir = PerformanceDirector::new(42);
        let mut ctrl = AvatarController::new(MockRigBackend::default()).expect("init");

        // Utterance < 150 ms skips anticipation.
        assert!(dir.anticipation_secs(0.10).abs() < f32::EPSILON);
        let lead = dir.anticipation_secs(1.2);
        assert!((ANTICIPATION_MIN_SECS..=ANTICIPATION_MAX_SECS).contains(&lead));

        // First hand gesture applies immediately at t = 0.0; [END] must not clobber [E02].
        dir.submit_cue(
            DirectorCue::ExplicitScript {
                text: "[E02][END][G:point]ここを見て".to_owned(),
                utterance_duration_secs: 0.1,
            },
            &mut ctrl,
        )
        .expect("first gesture");
        assert_eq!(ctrl.current_expression(), Some(ExpressionId::E02));
        assert_eq!(ctrl.current_hand_pose(), HandPose::Point);

        // Second hand gesture 1.0s later (< 2.5s cooldown) must be suppressed.
        dir.tick(1.0, &mut ctrl).expect("tick 1s");
        dir.submit_cue(
            DirectorCue::ExplicitScript {
                text: "[G:open]はい".to_owned(),
                utterance_duration_secs: 0.1,
            },
            &mut ctrl,
        )
        .expect("suppressed gesture");
        assert_eq!(ctrl.current_hand_pose(), HandPose::Point);

        // After 2.5s total cooldown, queued gesture with anticipation (>= 0.15s) waits then runs.
        dir.tick(1.5, &mut ctrl).expect("tick 1.5s");
        dir.submit_cue(
            DirectorCue::ExplicitScript {
                text: "[G:open]はい".to_owned(),
                utterance_duration_secs: 1.0,
            },
            &mut ctrl,
        )
        .expect("queued gesture");
        assert_eq!(ctrl.current_hand_pose(), HandPose::Point);
        assert_eq!(dir.pending_count(), 1);

        dir.tick(0.3, &mut ctrl).expect("flush anticipated gesture");
        assert_eq!(ctrl.current_hand_pose(), HandPose::Open);
        assert_eq!(dir.pending_count(), 0);
    }

    #[test]
    fn fallback_rules_and_silence_edge_trigger() {
        let mut dir = PerformanceDirector::new(9);
        let mut ctrl = AvatarController::new(MockRigBackend::default()).expect("init");
        let mut analyzer = PcmLipSyncAnalyzer::new(24_000, 1);
        let win = analyzer.window_sample_count();

        // Fallback '?' triggers head_tilt_curious when no explicit [G:*] is present.
        dir.submit_cue(
            DirectorCue::ExplicitScript {
                text: "わかりますか？".to_owned(),
                utterance_duration_secs: 0.1,
            },
            &mut ctrl,
        )
        .expect("question fallback");
        let (clip, _) = ctrl
            .backend()
            .active_clips
            .get(&(MixerLayer::MicroAccents as u8))
            .expect("MicroAccents");
        assert_eq!(clip, "head_tilt_curious");

        // Silence > 0.4s triggers look_target toggle only once on rising edge (not 30 Hz).
        let quiet = vec![0.0005_f32; win];
        for _ in 0..16 {
            let f = analyzer.analyze_interleaved(&quiet);
            dir.apply_lipsync(f, &mut ctrl).expect("silence lipsync");
        }
        assert_eq!(dir.look_target(), LookTarget::Board);
        // Overrides reach `params` only on the next backend update.
        ctrl.step(1.0 / 30.0).expect("step after look override");
        let eye_x = ctrl
            .backend()
            .params
            .get("ParamEyeBallX")
            .copied()
            .expect("ParamEyeBallX");
        assert!(eye_x < -0.1);
    }

    #[test]
    fn rt06_ec05_barge_in_closes_mouth_clears_queue_and_listens() {
        let mut dir = PerformanceDirector::new(7);
        let mut ctrl = AvatarController::new(MockRigBackend::default()).expect("init");
        let mut analyzer = PcmLipSyncAnalyzer::new(24_000, 1);

        // Put hand in Point first so reset to Rest is non-tautological.
        dir.submit_cue(
            DirectorCue::ExplicitScript {
                text: "[G:point]ここを見て".to_owned(),
                utterance_duration_secs: 0.1,
            },
            &mut ctrl,
        )
        .expect("apply point");
        assert_eq!(ctrl.current_hand_pose(), HandPose::Point);

        // Queue a pending gesture with anticipation and simulate active speech.
        dir.submit_cue(
            DirectorCue::ExplicitScript {
                text: "[LOOK:board][G:open]説明します".to_owned(),
                utterance_duration_secs: 1.5,
            },
            &mut ctrl,
        )
        .expect("queue gesture");
        assert!(dir.pending_count() >= 1);

        let speech = vec![0.15_f32; analyzer.window_sample_count()];
        let speaking_frame = analyzer.analyze_interleaved(&speech);
        dir.apply_lipsync(speaking_frame, &mut ctrl)
            .expect("lipsync");
        ctrl.step(1.0 / 30.0).expect("step speaking");
        let open_while_speaking = ctrl
            .backend()
            .params
            .get("ParamMouthOpenY")
            .copied()
            .expect("ParamMouthOpenY");
        assert!(open_while_speaking > 0.1);

        // Barge-In interrupts immediately.
        dir.on_barge_in(&mut ctrl, &mut analyzer).expect("barge-in");
        assert_eq!(dir.pending_count(), 0);
        assert_eq!(dir.look_target(), LookTarget::User);
        assert_eq!(ctrl.current_hand_pose(), HandPose::Rest);

        let mouth_after = ctrl
            .backend()
            .params
            .get("ParamMouthOpenY")
            .copied()
            .expect("ParamMouthOpenY after barge-in");
        assert!(mouth_after.abs() < f32::EPSILON);

        let (clip, _) = ctrl
            .backend()
            .active_clips
            .get(&(MixerLayer::MicroAccents as u8))
            .expect("MicroAccents clip");
        assert_eq!(clip, "head_tilt_listen");

        // Advancing past anticipation window must not resurrect cancelled [G:open].
        dir.tick(0.3, &mut ctrl).expect("tick after barge-in");
        assert_eq!(ctrl.current_hand_pose(), HandPose::Rest);

        // Subsequent MicroAccents clip in next turn must not be blocked by HeadTiltListen.
        dir.submit_cue(
            DirectorCue::ExplicitScript {
                text: "[G:nod]はい".to_owned(),
                utterance_duration_secs: 0.1,
            },
            &mut ctrl,
        )
        .expect("next turn nod");
        let (next_clip, _) = ctrl
            .backend()
            .active_clips
            .get(&(MixerLayer::MicroAccents as u8))
            .expect("MicroAccents next clip");
        assert_eq!(next_clip, "head_nod");
    }

    #[test]
    fn rt07_seeded_rng_is_deterministic() {
        let mut a = SeededRng::new(12345);
        let mut b = SeededRng::new(12345);
        for _ in 0..16 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
    }
}
