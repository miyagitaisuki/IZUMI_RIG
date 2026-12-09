use crate::error::AvatarError;
use crate::mixer::{MixerLayer, P2L_BREATH};
use crate::pose::{HandPose, HAND_POSE_GROUP};
use std::collections::{BTreeMap, BTreeSet};

/// Maximum single-step delta time (seconds) to avoid XPBD physics blow-up.
pub const MAX_STEP_DT_SECS: f32 = 0.05;

/// Abstraction over `p2l-runtime` C/Rust ABI 1.4 (`ffi.rs`).
pub trait RigBackend {
    fn set_behaviors(&mut self, flags: u32) -> Result<(), AvatarError>;
    fn play_layer(
        &mut self,
        layer: MixerLayer,
        clip_name: &str,
        priority: u8,
    ) -> Result<(), AvatarError>;
    fn set_expression(&mut self, code: &str) -> Result<(), AvatarError>;
    fn pose_show(&mut self, group: &str, entry: &str) -> Result<(), AvatarError>;
    fn set_parameter_override(&mut self, param: &str, value: f32) -> Result<(), AvatarError>;
    fn update(&mut self, dt_secs: f32) -> Result<(), AvatarError>;
    fn has_clip(&self, clip_name: &str) -> bool;
    fn has_pose(&self, group: &str, entry: &str) -> bool;
    fn has_expression(&self, code: &str) -> bool;
}

/// Deterministic in-memory simulation of `p2l-runtime` ABI 1.4 stage order:
/// `STAGE_CLIPS -> STAGE_EXPRESSIONS -> overrides -> STAGE_BEHAVIORS -> STAGE_POSES`.
#[derive(Debug, Clone)]
pub struct MockRigBackend {
    pub behavior_flags: u32,
    pub available_clips: BTreeSet<String>,
    pub available_poses: BTreeSet<String>,
    pub available_expressions: BTreeSet<String>,
    pub expression_params: BTreeMap<String, BTreeMap<String, f32>>,
    pub active_clips: BTreeMap<u8, (String, u8)>,
    pub active_expression: String,
    pub pose_opacities: BTreeMap<String, f32>,
    pub params: BTreeMap<String, f32>,
    pub overrides: BTreeMap<String, f32>,
    pub elapsed_secs: f32,
}

impl Default for MockRigBackend {
    fn default() -> Self {
        let clips = [
            "idle_breath",
            "body_bounce",
            "body_sigh",
            "body_turn_board_L",
            "head_nod",
            "head_tilt_curious",
            "head_tilt_listen",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();

        let mut pose_opacities = BTreeMap::new();
        let mut available_poses = BTreeSet::new();
        for p in HandPose::ALL {
            let name = p.entry_name().to_owned();
            pose_opacities.insert(name.clone(), if p == HandPose::Rest { 1.0 } else { 0.0 });
            available_poses.insert(name);
        }

        let available_expressions = (1..=10)
            .map(|i| format!("E{i:02}"))
            .collect::<BTreeSet<_>>();

        Self {
            // p2l-runtime defaults to BLINK | BREATH unless overridden.
            behavior_flags: 1 | P2L_BREATH,
            available_clips: clips,
            available_poses,
            available_expressions,
            expression_params: BTreeMap::new(),
            active_clips: BTreeMap::new(),
            active_expression: "E01".to_owned(),
            pose_opacities,
            params: BTreeMap::new(),
            overrides: BTreeMap::new(),
            elapsed_secs: 0.0,
        }
    }
}

impl MockRigBackend {
    /// Expected deterministic `body_sigh` curve for `RT-04`.
    pub fn expected_sigh_curve(t: f32) -> f32 {
        (t * std::f32::consts::PI).sin().abs() * 0.95
    }

    fn expected_idle_breath_curve(t: f32) -> f32 {
        0.5 + 0.25 * (t * 1.5).sin()
    }
}

impl RigBackend for MockRigBackend {
    fn set_behaviors(&mut self, flags: u32) -> Result<(), AvatarError> {
        self.behavior_flags = flags;
        Ok(())
    }

    fn play_layer(
        &mut self,
        layer: MixerLayer,
        clip_name: &str,
        priority: u8,
    ) -> Result<(), AvatarError> {
        if !self.available_clips.contains(clip_name) {
            return Err(AvatarError::Backend(format!("missing clip `{clip_name}`")));
        }
        let key = layer as u8;
        if let Some((_, active_prio)) = self.active_clips.get(&key) {
            if priority < *active_prio {
                return Ok(());
            }
        }
        self.active_clips
            .insert(key, (clip_name.to_owned(), priority));
        Ok(())
    }

    fn set_expression(&mut self, code: &str) -> Result<(), AvatarError> {
        if !self.available_expressions.contains(code) {
            return Err(AvatarError::Backend(format!("missing expression `{code}`")));
        }
        self.active_expression = code.to_owned();
        Ok(())
    }

    fn pose_show(&mut self, group: &str, entry: &str) -> Result<(), AvatarError> {
        if group != HAND_POSE_GROUP || !self.available_poses.contains(entry) {
            return Err(AvatarError::Backend(format!(
                "missing pose `{group}/{entry}`"
            )));
        }
        for (name, opacity) in &mut self.pose_opacities {
            *opacity = if name == entry { 1.0 } else { 0.0 };
        }
        Ok(())
    }

    fn set_parameter_override(&mut self, param: &str, value: f32) -> Result<(), AvatarError> {
        self.overrides.insert(param.to_owned(), value);
        Ok(())
    }

    fn update(&mut self, dt_secs: f32) -> Result<(), AvatarError> {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return Ok(());
        }
        self.elapsed_secs += dt_secs.min(MAX_STEP_DT_SECS);
        let t = self.elapsed_secs;

        // 1. STAGE_CLIPS: higher layer overrides lower layers on ParamBreath.
        if let Some((clip, _)) = self.active_clips.get(&(MixerLayer::BaseIdle as u8)) {
            if clip == "idle_breath" {
                self.params.insert(
                    "ParamBreath".to_owned(),
                    Self::expected_idle_breath_curve(t),
                );
            }
        }
        if let Some((clip, _)) = self.active_clips.get(&(MixerLayer::BodyDynamics as u8)) {
            if clip == "body_sigh" {
                self.params
                    .insert("ParamBreath".to_owned(), Self::expected_sigh_curve(t));
            }
        }

        // 2. STAGE_EXPRESSIONS
        if let Some(expr_map) = self.expression_params.get(&self.active_expression) {
            for (k, v) in expr_map {
                self.params.insert(k.clone(), *v);
            }
        }

        // 3. overrides
        for (k, v) in &self.overrides {
            self.params.insert(k.clone(), *v);
        }

        // 4. STAGE_BEHAVIORS: procedural BREATH overwrites ParamBreath if enabled!
        if (self.behavior_flags & P2L_BREATH) != 0 {
            let proc_breath = 0.5 + 0.5 * (t * 2.0).cos();
            self.params.insert("ParamBreath".to_owned(), proc_breath);
        }

        Ok(())
    }

    fn has_clip(&self, clip_name: &str) -> bool {
        self.available_clips.contains(clip_name)
    }

    fn has_pose(&self, group: &str, entry: &str) -> bool {
        group == HAND_POSE_GROUP && self.available_poses.contains(entry)
    }

    fn has_expression(&self, code: &str) -> bool {
        self.available_expressions.contains(code)
    }
}
