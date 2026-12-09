use serde::{Deserialize, Serialize};

/// Maximum elbow/arm bend angle in degrees to prevent inner-edge mesh folding.
pub const MAX_ARM_ANGLE_DEG: f32 = 90.0;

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
