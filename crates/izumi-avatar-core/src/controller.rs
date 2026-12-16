use crate::backend::{RigBackend, MAX_STEP_DT_SECS};
use crate::error::AvatarError;
use crate::expression::{parse_expression_tag, ExpressionId};
use crate::mixer::{sanitize_behavior_flags, CoreClip, DEFAULT_BEHAVIOR_FLAGS};
use crate::pose::{clamp_arm_angle_deg, HandPose, HAND_POSE_GROUP};

/// Diagnostic report emitted when loading a `.p2lrt` model (`EC-12`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadDiagnostics {
    pub missing_clips: Vec<String>,
    pub missing_poses: Vec<String>,
    pub missing_expressions: Vec<String>,
}

/// Outcome of a fail-safe clip, pose, or expression operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionOutcome {
    Applied,
    FallbackApplied,
    SkippedNoOp,
}

/// High-level 2.5D avatar controller enforcing `P2L_BREATH` off, arm clamping, and fail-safes.
pub struct AvatarController<B: RigBackend> {
    backend: B,
    diagnostics: LoadDiagnostics,
    current_expression: Option<ExpressionId>,
    current_hand_pose: HandPose,
    arm_l_angle_deg: f32,
    arm_r_angle_deg: f32,
}

impl<B: RigBackend> AvatarController<B> {
    /// Initializes the rig with `P2L_BREATH` disabled, `P2L_LIP_SYNC` enabled,
    /// and audits `.p2lrt` (`EC-12`).
    pub fn new(mut backend: B) -> Result<Self, AvatarError> {
        backend.set_behaviors(sanitize_behavior_flags(DEFAULT_BEHAVIOR_FLAGS))?;

        let mut diagnostics = LoadDiagnostics::default();
        for clip in CoreClip::ALL {
            let name = clip.clip_name();
            if !backend.has_clip(name) {
                diagnostics.missing_clips.push(name.to_owned());
            }
        }
        for pose in HandPose::ALL {
            let entry = pose.entry_name();
            if !backend.has_pose(HAND_POSE_GROUP, entry) {
                diagnostics.missing_poses.push(entry.to_owned());
            }
        }
        for expr in ExpressionId::ALL {
            let code = expr.code();
            if !backend.has_expression(code) {
                diagnostics.missing_expressions.push(code.to_owned());
            }
        }

        if backend.has_clip(CoreClip::IdleBreath.clip_name()) {
            backend.play_layer(
                CoreClip::IdleBreath.default_layer(),
                CoreClip::IdleBreath.clip_name(),
                1,
            )?;
        }
        if backend.has_pose(HAND_POSE_GROUP, HandPose::Rest.entry_name()) {
            backend.pose_show(HAND_POSE_GROUP, HandPose::Rest.entry_name())?;
        }
        let current_expression = if backend.has_expression(ExpressionId::E01.code()) {
            backend.set_expression(ExpressionId::E01.code())?;
            Some(ExpressionId::E01)
        } else {
            None
        };

        Ok(Self {
            backend,
            diagnostics,
            current_expression,
            current_hand_pose: HandPose::Rest,
            arm_l_angle_deg: 0.0,
            arm_r_angle_deg: 0.0,
        })
    }

    pub fn diagnostics(&self) -> &LoadDiagnostics {
        &self.diagnostics
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    pub fn current_expression(&self) -> Option<ExpressionId> {
        self.current_expression
    }

    pub fn current_hand_pose(&self) -> HandPose {
        self.current_hand_pose
    }

    pub fn arm_angles_deg(&self) -> (f32, f32) {
        (self.arm_l_angle_deg, self.arm_r_angle_deg)
    }

    /// Plays a core clip on its designated layer; missing clips fail-safe to no-op (`EC-12`).
    pub fn play_core_clip(
        &mut self,
        clip: CoreClip,
        priority: u8,
    ) -> Result<ActionOutcome, AvatarError> {
        let name = clip.clip_name();
        if !self.backend.has_clip(name) {
            return Ok(ActionOutcome::SkippedNoOp);
        }
        self.backend
            .play_layer(clip.default_layer(), name, priority)?;
        Ok(ActionOutcome::Applied)
    }

    /// Switches exclusive teaching hand pose; missing pose falls back to `hand_rest` (`EC-12`).
    pub fn set_hand_pose(&mut self, pose: HandPose) -> Result<ActionOutcome, AvatarError> {
        let entry = pose.entry_name();
        if self.backend.has_pose(HAND_POSE_GROUP, entry) {
            self.backend.pose_show(HAND_POSE_GROUP, entry)?;
            self.current_hand_pose = pose;
            return Ok(ActionOutcome::Applied);
        }
        let rest = HandPose::Rest.entry_name();
        if self.backend.has_pose(HAND_POSE_GROUP, rest) {
            self.backend.pose_show(HAND_POSE_GROUP, rest)?;
            self.current_hand_pose = HandPose::Rest;
            return Ok(ActionOutcome::FallbackApplied);
        }
        Ok(ActionOutcome::SkippedNoOp)
    }

    /// Sets arm joint angles clamped to `[-90.0, 90.0]` degrees (`RT-05`).
    pub fn set_arm_angles_deg(&mut self, left_deg: f32, right_deg: f32) -> Result<(), AvatarError> {
        self.arm_l_angle_deg = clamp_arm_angle_deg(left_deg);
        self.arm_r_angle_deg = clamp_arm_angle_deg(right_deg);
        self.backend
            .set_parameter_override("ParamArmL", self.arm_l_angle_deg)?;
        self.backend
            .set_parameter_override("ParamArmR", self.arm_r_angle_deg)?;
        Ok(())
    }

    /// Applies an expression tag (`[E01]`..`[E10]`); unknown tags fail-safe to `E01` (`EC-08`).
    pub fn apply_expression_tag(&mut self, raw_tag: &str) -> Result<ActionOutcome, AvatarError> {
        let parsed = parse_expression_tag(raw_tag);
        let code = parsed.id.code();
        if self.backend.has_expression(code) {
            self.backend.set_expression(code)?;
            self.current_expression = Some(parsed.id);
            return Ok(if parsed.fell_back_to_neutral {
                ActionOutcome::FallbackApplied
            } else {
                ActionOutcome::Applied
            });
        }
        if self.backend.has_expression(ExpressionId::E01.code()) {
            self.backend.set_expression(ExpressionId::E01.code())?;
            self.current_expression = Some(ExpressionId::E01);
            return Ok(ActionOutcome::FallbackApplied);
        }
        Ok(ActionOutcome::SkippedNoOp)
    }

    /// Advances simulation safely, ignoring non-positive/NaN steps and clamping spikes.
    pub fn step(&mut self, dt_secs: f32) -> Result<(), AvatarError> {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return Ok(());
        }
        self.backend.update(dt_secs.min(MAX_STEP_DT_SECS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::MockRigBackend;
    use crate::error::AvatarError;
    use crate::expression::ExpressionManifest;
    use crate::mixer::{DEFAULT_BEHAVIOR_FLAGS, P2L_BREATH, P2L_LIP_SYNC};

    #[test]
    fn rt04_breath_disabled_allows_body_sigh_curve() {
        let backend = MockRigBackend::default();
        let mut ctrl = AvatarController::new(backend).expect("init controller");

        assert_eq!(ctrl.backend().behavior_flags & P2L_BREATH, 0);
        assert_ne!(ctrl.backend().behavior_flags & P2L_LIP_SYNC, 0);

        let outcome = ctrl
            .play_core_clip(CoreClip::BodySigh, 5)
            .expect("play body_sigh");
        assert_eq!(outcome, ActionOutcome::Applied);

        for step_idx in 1..=30 {
            ctrl.step(1.0 / 30.0).expect("step");
            let t = step_idx as f32 / 30.0;
            let got = ctrl
                .backend()
                .params
                .get("ParamBreath")
                .copied()
                .expect("ParamBreath present");
            let expected = MockRigBackend::expected_sigh_curve(t);
            assert!((got - expected).abs() < 1e-4);
        }

        // Negative control: re-enabling P2L_BREATH must clobber the body_sigh curve.
        ctrl.backend_mut()
            .set_behaviors(DEFAULT_BEHAVIOR_FLAGS | P2L_BREATH)
            .expect("enable P2L_BREATH");
        ctrl.step(1.0 / 30.0).expect("step with breath");
        let t_clobbered = 31.0 / 30.0;
        let clobbered = ctrl
            .backend()
            .params
            .get("ParamBreath")
            .copied()
            .expect("ParamBreath present");
        let expected_sigh = MockRigBackend::expected_sigh_curve(t_clobbered);
        assert!((clobbered - expected_sigh).abs() > 1e-2);
    }

    #[test]
    fn rt05_hand_swap_exclusive_and_arm_angle_clamped() {
        let mut ctrl = AvatarController::new(MockRigBackend::default()).expect("init");

        for pose in HandPose::ALL {
            let outcome = ctrl.set_hand_pose(pose).expect("pose_show");
            assert_eq!(outcome, ActionOutcome::Applied);
            assert_eq!(ctrl.current_hand_pose(), pose);

            for other in HandPose::ALL {
                let opacity = ctrl
                    .backend()
                    .pose_opacities
                    .get(other.entry_name())
                    .copied()
                    .expect("pose entry exists");
                if other == pose {
                    assert!((opacity - 1.0).abs() < f32::EPSILON);
                } else {
                    assert!(opacity.abs() < f32::EPSILON);
                }
            }
        }

        for (in_l, in_r, exp_l, exp_r) in [
            (-45.0, 45.0, -45.0, 45.0),
            (-90.0, 90.0, -90.0, 90.0),
            (135.0, -140.0, 90.0, -90.0),
            (f32::NAN, f32::INFINITY, 0.0, 0.0),
        ] {
            ctrl.set_arm_angles_deg(in_l, in_r).expect("set arms");
            ctrl.step(1.0 / 30.0).expect("step arms");
            let (l, r) = ctrl.arm_angles_deg();
            assert!((l - exp_l).abs() < f32::EPSILON);
            assert!((r - exp_r).abs() < f32::EPSILON);
            let backend_l = ctrl
                .backend()
                .params
                .get("ParamArmL")
                .copied()
                .expect("ParamArmL in backend");
            let backend_r = ctrl
                .backend()
                .params
                .get("ParamArmR")
                .copied()
                .expect("ParamArmR in backend");
            assert!((backend_l - exp_l).abs() < f32::EPSILON);
            assert!((backend_r - exp_r).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn rt09_expressions_e01_e10_schema_and_activation() {
        let mut entries = String::from(r#"{"expressions":{"#);
        for (idx, id) in ExpressionId::ALL.iter().enumerate() {
            if idx > 0 {
                entries.push(',');
            }
            entries.push_str(&format!(
                r#""{}":{{"name":"{}","parameters":{{"ParamMouthForm":0.5}}}}"#,
                id.code(),
                id.canonical_name()
            ));
        }
        entries.push_str("}}");

        let manifest = ExpressionManifest::from_json_str(&entries).expect("valid E01-E10");
        assert_eq!(manifest.expressions.len(), 10);

        // Missing E10 must fail validation.
        let incomplete = r#"{"expressions":{"E01":{"name":"neutral"}}}"#;
        let missing_err =
            ExpressionManifest::from_json_str(incomplete).expect_err("missing E02..E10");
        assert!(matches!(missing_err, AvatarError::MissingExpression(_)));

        let mut ctrl = AvatarController::new(MockRigBackend::default()).expect("init");
        for id in ExpressionId::ALL {
            let tag = format!("[{}]", id.code());
            let outcome = ctrl.apply_expression_tag(&tag).expect("apply expr");
            assert_eq!(outcome, ActionOutcome::Applied);
            assert_eq!(ctrl.current_expression(), Some(id));
            assert_eq!(ctrl.backend().active_expression, id.code());
        }

        // EC-08: Unknown or malformed tags fall back safely to E01 without panic.
        for bad_tag in ["[E11]", "[E01", "[[E01]]", ""] {
            let bad = ctrl.apply_expression_tag(bad_tag).expect("fallback E01");
            assert_eq!(bad, ActionOutcome::FallbackApplied);
            assert_eq!(ctrl.current_expression(), Some(ExpressionId::E01));
            assert_eq!(ctrl.backend().active_expression, "E01");
        }
    }

    #[test]
    fn ec12_missing_clip_and_pose_fail_safe() {
        let mut backend = MockRigBackend::default();
        backend.available_clips.remove("body_sigh");
        backend.available_poses.remove("hand_count");
        backend.available_expressions.remove("E01");

        let mut ctrl = AvatarController::new(backend).expect("init with missing items");
        assert_eq!(ctrl.diagnostics().missing_clips, vec!["body_sigh"]);
        assert_eq!(ctrl.diagnostics().missing_poses, vec!["hand_count"]);
        assert_eq!(ctrl.diagnostics().missing_expressions, vec!["E01"]);
        assert_eq!(ctrl.current_expression(), None);

        let clip_res = ctrl
            .play_core_clip(CoreClip::BodySigh, 5)
            .expect("missing clip no-op");
        assert_eq!(clip_res, ActionOutcome::SkippedNoOp);

        let pose_res = ctrl
            .set_hand_pose(HandPose::Count)
            .expect("missing pose falls back to hand_rest");
        assert_eq!(pose_res, ActionOutcome::FallbackApplied);
        assert_eq!(ctrl.current_hand_pose(), HandPose::Rest);

        // NaN dt must not poison elapsed_secs.
        ctrl.step(f32::NAN).expect("ignore NaN dt");
        assert!(ctrl.backend().elapsed_secs.is_finite());
    }

    #[test]
    fn rt04_all_15_clips_four_layers_no_locomotion() {
        use crate::mixer::MixerLayer;
        use std::collections::BTreeSet;

        assert!(CoreClip::ALL.len() >= 12);
        let mut layers = BTreeSet::new();
        let mut ctrl = AvatarController::new(MockRigBackend::default()).expect("init");
        for clip in CoreClip::ALL {
            let name = clip.clip_name().to_ascii_lowercase();
            assert!(
                !name.contains("walk") && !name.contains("run") && !name.contains("locomotion")
            );
            layers.insert(clip.default_layer() as u8);
            assert_eq!(
                ctrl.play_core_clip(clip, 5).expect("play"),
                ActionOutcome::Applied
            );
        }
        assert_eq!(
            layers,
            BTreeSet::from([
                MixerLayer::BaseIdle as u8,
                MixerLayer::BodyDynamics as u8,
                MixerLayer::TeachingHands as u8,
                MixerLayer::MicroAccents as u8,
            ])
        );
    }
}
