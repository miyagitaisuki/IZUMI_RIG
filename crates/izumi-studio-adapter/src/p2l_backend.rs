use izumi_avatar_core::backend::{RigBackend, MAX_STEP_DT_SECS};
use izumi_avatar_core::error::AvatarError;
use izumi_avatar_core::mixer::MixerLayer;
use izumi_avatar_core::pose::HAND_POSE_GROUP;
use p2l_runtime::behavior::Behaviors;
use p2l_runtime::clip::{Effects, Player};
use p2l_runtime::eval::{render_commands, Evaluator};
use p2l_runtime::expression::ExpressionPlayer;
use p2l_runtime::physics::Physics;
use p2l_runtime::png::{self, Image};
use p2l_runtime::pose::PosePlayer;
use p2l_runtime::render::{render, Affine, GroupStyle, Scene};
use p2l_runtime::rig::{Child, Composite, RenderGroup, RenderNode, Rig, TextureKind};

/// `p2l-runtime` supports 16 motion clip layers (`0..16`).
const P2L_MAX_LAYERS: usize = 16;

/// Pure-Rust `p2l-runtime` backend implementing `RigBackend` for `IZUMI_STUDIO_RUST` (`RT-07`).
pub struct P2lRigBackend {
    rig: Rig,
    evaluator: Evaluator,
    behaviors: Behaviors,
    poses: PosePlayer,
    expressions: ExpressionPlayer,
    physics: Physics,
    layers: [Player; P2L_MAX_LAYERS],
    layer_priorities: [u8; P2L_MAX_LAYERS],
    effects: Effects,
    defaults: Vec<f32>,
    values: Vec<f32>,
    overrides: Vec<Option<f32>>,
    textures: Vec<Option<Image>>,
}

impl P2lRigBackend {
    /// Loads a `.p2lrt` v1/v2 model with CRC verification and deterministic behavior seed.
    pub fn from_p2lrt_bytes(bytes: &[u8], seed: u32) -> Result<Self, AvatarError> {
        let rig = Rig::read_with(bytes, true)
            .map_err(|e| AvatarError::Backend(format!("p2lrt read failed: {}", e.0)))?;

        let mut evaluator = Evaluator::new();
        let defaults = rig.defaults();
        let values = defaults.clone();
        evaluator.evaluate(&rig, &values);

        let mut behaviors = Behaviors::default();
        behaviors.seed(seed);

        let poses = PosePlayer::new(&rig);
        let expressions = ExpressionPlayer::new();
        let physics = Physics::new(&rig);
        let overrides = vec![None; rig.parameters.len()];

        let textures = rig
            .textures
            .iter()
            .map(|tex| match tex.kind {
                TextureKind::Png => png::decode(&tex.data),
                TextureKind::Ktx2 | TextureKind::External => None,
            })
            .collect();

        Ok(Self {
            rig,
            evaluator,
            behaviors,
            poses,
            expressions,
            physics,
            layers: std::array::from_fn(|_| Player::new()),
            layer_priorities: [0; P2L_MAX_LAYERS],
            effects: Effects::default(),
            defaults,
            values,
            overrides,
            textures,
        })
    }

    /// Returns the rig's canvas dimensions `(width, height)` in pixels.
    pub fn canvas_size(&self) -> (f32, f32) {
        (self.rig.canvas.width, self.rig.canvas.height)
    }

    /// Renders the current evaluated pose into a straight `RGBA8` (`width * height * 4`) buffer.
    pub fn render_rgba8(&self, width: u32, height: u32) -> Result<Vec<u8>, AvatarError> {
        let w = usize::try_from(width)
            .map_err(|_| AvatarError::Backend("render width overflow".to_owned()))?;
        let h = usize::try_from(height)
            .map_err(|_| AvatarError::Backend("render height overflow".to_owned()))?;
        if w == 0 || h == 0 {
            return Err(AvatarError::Backend(
                "render dimensions must be > 0".to_owned(),
            ));
        }
        let pixel_count = w
            .checked_mul(h)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| AvatarError::Backend("render buffer size overflow".to_owned()))?;

        let commands = render_commands(&self.rig, &self.evaluator.pose);
        let tex_refs: Vec<Option<&Image>> = self.textures.iter().map(Option::as_ref).collect();

        let mut composites: Vec<&Composite> = self.rig.parts.iter().map(|p| &p.composite).collect();
        apply_render_tree_composites(&self.rig.render, &mut composites);

        let group_masks: Vec<Vec<u32>> = composites
            .iter()
            .map(|comp| expand_masks(&self.rig, comp))
            .collect();
        let groups: Vec<GroupStyle<'_>> = composites
            .iter()
            .zip(group_masks.iter())
            .map(|(comp, masks)| GroupStyle {
                blend: comp.blend,
                alpha_blend: comp.alpha_blend,
                invert_mask: comp.invert_mask,
                masks: masks.as_slice(),
            })
            .collect();

        let scene = Scene {
            rig: &self.rig,
            pose: &self.evaluator.pose,
            commands: &commands,
            textures: &tex_refs,
            groups: &groups,
        };

        let cw = self.rig.canvas.width.max(1.0);
        let ch = self.rig.canvas.height.max(1.0);
        let scale = ((w as f32) / cw).min((h as f32) / ch);
        let transform = Affine {
            a: scale,
            b: 0.0,
            c: 0.0,
            d: scale,
            tx: ((w as f32) - cw * scale) * 0.5,
            ty: ((h as f32) - ch * scale) * 0.5,
        };

        let mut f32_buf = vec![0.0_f32; pixel_count];
        render(&scene, transform, w, h, &mut f32_buf, false);

        // `p2l_runtime::render::render` writes premultiplied float RGBA; convert to straight RGBA8.
        let mut out = Vec::with_capacity(pixel_count);
        for px in f32_buf.as_chunks::<4>().0 {
            let a = px[3].clamp(0.0, 1.0);
            let (r, g, b) = if a > 1e-6 {
                (
                    (px[0] / a).clamp(0.0, 1.0),
                    (px[1] / a).clamp(0.0, 1.0),
                    (px[2] / a).clamp(0.0, 1.0),
                )
            } else {
                (0.0, 0.0, 0.0)
            };
            out.push((r * 255.0).round() as u8);
            out.push((g * 255.0).round() as u8);
            out.push((b * 255.0).round() as u8);
            out.push((a * 255.0).round() as u8);
        }
        Ok(out)
    }

    fn find_clip_index(&self, clip_id: &str) -> Option<usize> {
        self.rig
            .clips
            .iter()
            .position(|c| c.id == clip_id || c.name == clip_id)
    }

    fn find_pose_entry(&self, group_name: &str, entry_name: &str) -> Option<(usize, usize)> {
        let is_default_hand_group = group_name.is_empty() || group_name == HAND_POSE_GROUP;
        for (g_idx, group) in self.rig.poses.iter().enumerate() {
            for (e_idx, &(part_idx, _)) in group.entries.iter().enumerate() {
                if let Some(part) = self.rig.parts.get(part_idx) {
                    let matches_entry = part.id == entry_name || part.name == entry_name;
                    let matches_group = is_default_hand_group
                        || part.id.contains(group_name)
                        || part.name.contains(group_name);
                    if matches_entry && matches_group {
                        return Some((g_idx, e_idx));
                    }
                }
            }
        }
        None
    }
}

fn apply_render_tree_composites<'a>(group: &'a RenderGroup, composites: &mut Vec<&'a Composite>) {
    if let (Some(part_idx), Some(comp)) = (group.part, &group.composite) {
        if let Some(slot) = composites.get_mut(part_idx) {
            *slot = comp;
        }
    }
    for child in &group.children {
        if let RenderNode::Group(sub) = child {
            apply_render_tree_composites(sub, composites);
        }
    }
}

fn collect_part_meshes(rig: &Rig, part_idx: usize, out: &mut Vec<u32>) {
    let Some(part) = rig.parts.get(part_idx) else {
        return;
    };
    for &child in &part.children {
        match child {
            Child::Mesh(m) => {
                if let Ok(idx) = u32::try_from(m) {
                    out.push(idx);
                }
            }
            Child::Part(sub) => collect_part_meshes(rig, sub, out),
        }
    }
}

fn expand_masks(rig: &Rig, comp: &Composite) -> Vec<u32> {
    let mut masks = Vec::new();
    for &m in &comp.masked_by {
        if let Ok(idx) = u32::try_from(m) {
            masks.push(idx);
        }
    }
    for &p in &comp.masked_by_parts {
        collect_part_meshes(rig, p, &mut masks);
    }
    masks
}

impl RigBackend for P2lRigBackend {
    fn set_behaviors(&mut self, flags: u32) -> Result<(), AvatarError> {
        self.behaviors.enabled = flags;
        Ok(())
    }

    fn set_parameter_override(&mut self, param_id: &str, value: f32) -> Result<(), AvatarError> {
        if !value.is_finite() {
            return Err(AvatarError::Backend(format!(
                "non-finite parameter override for `{param_id}`"
            )));
        }
        let Some(idx) = self
            .rig
            .parameters
            .iter()
            .position(|p| p.id == param_id || p.name == param_id)
        else {
            return Err(AvatarError::Backend(format!(
                "unknown parameter `{param_id}`"
            )));
        };
        let param = &self.rig.parameters[idx];
        self.overrides[idx] = Some(param.normalize(value));
        Ok(())
    }

    fn play_layer(
        &mut self,
        layer: MixerLayer,
        clip_id: &str,
        priority: u8,
    ) -> Result<(), AvatarError> {
        let layer_idx = layer as usize;
        if layer_idx >= P2L_MAX_LAYERS {
            return Err(AvatarError::Backend(format!(
                "invalid mixer layer index `{layer_idx}`"
            )));
        }
        let Some(clip_idx) = self.find_clip_index(clip_id) else {
            return Err(AvatarError::Backend(format!("missing clip `{clip_id}`")));
        };

        if self.layers[layer_idx].playing().is_some()
            && !self.layers[layer_idx].finished(&self.rig)
            && priority < self.layer_priorities[layer_idx]
        {
            return Ok(());
        }
        self.layers[layer_idx].play(clip_idx);
        self.layer_priorities[layer_idx] = priority;
        Ok(())
    }

    fn pose_show(&mut self, group: &str, entry: &str) -> Result<(), AvatarError> {
        let Some((g_idx, e_idx)) = self.find_pose_entry(group, entry) else {
            return Err(AvatarError::Backend(format!(
                "missing pose `{group}/{entry}`"
            )));
        };
        if !self.poses.show(&self.rig, g_idx, e_idx) {
            return Err(AvatarError::Backend(format!(
                "failed to show pose `{group}/{entry}`"
            )));
        }
        Ok(())
    }

    fn set_expression(&mut self, expr_id: &str) -> Result<(), AvatarError> {
        let Some(idx) = self
            .rig
            .expressions
            .iter()
            .position(|e| e.id == expr_id || e.name == expr_id)
        else {
            return Err(AvatarError::MissingExpression(expr_id.to_owned()));
        };
        self.expressions.play(&self.rig, Some(idx));
        Ok(())
    }

    fn update(&mut self, dt_secs: f32) -> Result<(), AvatarError> {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return Ok(());
        }
        let dt = dt_secs.min(MAX_STEP_DT_SECS);

        // Exact p2l-runtime stage order: CLIPS -> EXPRESSIONS -> overrides -> BEHAVIORS -> PHYSICS
        // -> evaluate -> POSES.
        self.values.copy_from_slice(&self.defaults);

        self.effects.part_opacity.clear();
        self.effects.events.clear();
        for (idx, player) in self.layers.iter_mut().enumerate() {
            player.update_layer(&self.rig, dt, 1.0, &mut self.values, &mut self.effects);
            if player.finished(&self.rig) {
                self.layer_priorities[idx] = 0;
            }
        }
        self.poses.set_clip_opacities(&self.effects.part_opacity);

        self.expressions.update(&self.rig, dt, &mut self.values);

        for (slot, &ovr) in self.values.iter_mut().zip(self.overrides.iter()) {
            if let Some(v) = ovr {
                *slot = v;
            }
        }

        self.behaviors.update(&self.rig, dt, &mut self.values);
        self.physics.step(&self.rig, dt, &mut self.values);

        self.evaluator.evaluate(&self.rig, &self.values);
        self.poses.update(&self.rig, dt);
        self.poses.apply(&self.rig, &mut self.evaluator.pose);
        Ok(())
    }

    fn has_clip(&self, clip_id: &str) -> bool {
        self.find_clip_index(clip_id).is_some()
    }

    fn has_pose(&self, group: &str, entry: &str) -> bool {
        self.find_pose_entry(group, entry).is_some()
    }

    fn has_expression(&self, expr_id: &str) -> bool {
        self.rig
            .expressions
            .iter()
            .any(|e| e.id == expr_id || e.name == expr_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_p2lrt_bytes_fail_closed() {
        let res = P2lRigBackend::from_p2lrt_bytes(b"not-a-valid-p2lrt", 1);
        assert!(matches!(res, Err(AvatarError::Backend(_))));
    }
}
