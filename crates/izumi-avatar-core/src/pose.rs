use serde::{Deserialize, Serialize};

/// Maximum elbow/arm bend angle in degrees to prevent inner-edge mesh folding.
pub const MAX_ARM_ANGLE_DEG: f32 = 90.0;

/// Technical floor for a neutral-pose mouth ArtMesh bounding-box height in px
/// (`Chặng 1`): anything below collapses to a line when the jaw interpolates open.
pub const MIN_MOUTH_NEUTRAL_HEIGHT_PX: f32 = 1.0;
/// Ideal neutral-pose mouth ArtMesh height in px (target after the PSD2Live
/// adaptive-mesh re-bake with `meshSpacing` 16–24 on the face region).
pub const IDEAL_MOUTH_NEUTRAL_HEIGHT_PX: f32 = 8.0;

/// Pose Group name in `p2l-runtime` for exclusive hand swap variants.
pub const HAND_POSE_GROUP: &str = "hand_variants";

/// Exclusive teaching hand variants switched via `p2l_pose_show`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HandPose {
    Rest,
    Open,
    Point,
    Count,
    Chin,
}

impl HandPose {
    pub const ALL: [Self; 5] = [Self::Rest, Self::Open, Self::Point, Self::Count, Self::Chin];

    pub fn entry_name(self) -> &'static str {
        match self {
            Self::Rest => "hand_rest",
            Self::Open => "hand_open",
            Self::Point => "hand_point",
            Self::Count => "hand_count",
            Self::Chin => "hand_chin",
        }
    }
}

/// Clamps an arm joint angle to `[-90.0, 90.0]` degrees (`RT-05`).
pub fn clamp_arm_angle_deg(angle_deg: f32) -> f32 {
    if !angle_deg.is_finite() {
        return 0.0;
    }
    let clamped = angle_deg.clamp(-MAX_ARM_ANGLE_DEG, MAX_ARM_ANGLE_DEG);
    if clamped == 0.0 {
        0.0
    } else {
        clamped
    }
}

/// Returns `true` when a neutral-pose mouth ArtMesh bounding-box height is usable
/// (`Chặng 1` gate: `bounds.height >= 8.0 px` ideal, `>= 1.0 px` technical floor).
/// Non-finite or non-positive heights are rejected (fail-closed on corrupt data).
///
/// Wiring note: no in-repo caller feeds real bounds yet — `ArtMesh` geometry only
/// exists in baked `.cmo3`/`.p2lrt` artifacts outside this repo. The PSD2Live
/// adaptive-mesh re-bake step must call this gate on
/// `ArtMeshMouth`/`ArtMeshMouth_lip_*` neutral `bounds.height` and refuse
/// artifacts below the floor (pub API, so no `dead_code` lint while waiting).
pub fn artmesh_mouth_height_ok(height_px: f32) -> bool {
    height_px.is_finite() && height_px >= MIN_MOUTH_NEUTRAL_HEIGHT_PX
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouth_height_gate_rejects_collapsed_mesh_and_accepts_healthy_mesh() {
        // Known `Chặng 1` defect: `ArtMeshMouth` neutral collapses 11.4 px -> 0.78 px.
        assert!(!artmesh_mouth_height_ok(0.78));
        assert!(artmesh_mouth_height_ok(11.4));
        assert!(artmesh_mouth_height_ok(IDEAL_MOUTH_NEUTRAL_HEIGHT_PX));
        // Fail-closed on corrupt input.
        assert!(!artmesh_mouth_height_ok(0.0));
        assert!(!artmesh_mouth_height_ok(-2.0));
        assert!(!artmesh_mouth_height_ok(f32::NAN));
        assert!(!artmesh_mouth_height_ok(f32::INFINITY));
    }
}
