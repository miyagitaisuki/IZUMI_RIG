/// `p2l-runtime` behavior bitflags (`runtime/src/behavior.rs`).
pub const P2L_BLINK: u32 = 1 << 0;
pub const P2L_BREATH: u32 = 1 << 1;
pub const P2L_LIP_SYNC: u32 = 1 << 3;

/// Mandatory default behavior flags: `P2L_BREATH` MUST stay off so `body_sigh` is not clobbered.
pub const DEFAULT_BEHAVIOR_FLAGS: u32 = P2L_BLINK | P2L_LIP_SYNC;

/// Returns sanitized behavior flags with `P2L_BREATH` stripped and `P2L_LIP_SYNC` preserved.
pub const fn sanitize_behavior_flags(flags: u32) -> u32 {
    (flags & !P2L_BREATH) | P2L_LIP_SYNC
}

/// 4-layer motion stack indices within `p2l-runtime`'s 16-layer mixer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MixerLayer {
    BaseIdle = 0,
    BodyDynamics = 1,
    TeachingHands = 2,
    MicroAccents = 3,
}

/// Core non-locomotion clip names expected in `.p2lrt` v2 bundles (15 clips across 4 layers).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoreClip {
    IdleBreath,
    EyeBlink,
    LookAt,
    BodyBounce,
    BodySigh,
    BodyTurnBoardL,
    BodyLeanForward,
    HandOpen,
    HandPoint,
    HandCount,
    HandChin,
    HeadNod,
    HeadTiltCurious,
    HeadTiltListen,
    HeadShake,
}

impl CoreClip {
    pub const ALL: [Self; 15] = [
        Self::IdleBreath,
        Self::EyeBlink,
        Self::LookAt,
        Self::BodyBounce,
        Self::BodySigh,
        Self::BodyTurnBoardL,
        Self::BodyLeanForward,
        Self::HandOpen,
        Self::HandPoint,
        Self::HandCount,
        Self::HandChin,
        Self::HeadNod,
        Self::HeadTiltCurious,
        Self::HeadTiltListen,
        Self::HeadShake,
    ];

    pub fn clip_name(self) -> &'static str {
        match self {
            Self::IdleBreath => "idle_breath",
            Self::EyeBlink => "EyeBlink",
            Self::LookAt => "look_at",
            Self::BodyBounce => "body_bounce",
            Self::BodySigh => "body_sigh",
            Self::BodyTurnBoardL => "body_turn_board_L",
            Self::BodyLeanForward => "body_lean_forward",
            Self::HandOpen => "hand_open",
            Self::HandPoint => "hand_point",
            Self::HandCount => "hand_count",
            Self::HandChin => "hand_chin",
            Self::HeadNod => "head_nod",
            Self::HeadTiltCurious => "head_tilt_curious",
            Self::HeadTiltListen => "head_tilt_listen",
            Self::HeadShake => "head_shake",
        }
    }

    pub fn default_layer(self) -> MixerLayer {
        match self {
            Self::IdleBreath | Self::EyeBlink | Self::LookAt => MixerLayer::BaseIdle,
            Self::BodyBounce
            | Self::BodySigh
            | Self::BodyTurnBoardL
            | Self::BodyLeanForward => MixerLayer::BodyDynamics,
            Self::HandOpen | Self::HandPoint | Self::HandCount | Self::HandChin => {
                MixerLayer::TeachingHands
            }
            Self::HeadNod
            | Self::HeadTiltCurious
            | Self::HeadTiltListen
            | Self::HeadShake => MixerLayer::MicroAccents,
        }
    }
}
