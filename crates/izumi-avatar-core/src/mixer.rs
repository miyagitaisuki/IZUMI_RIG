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

/// Core clip names expected in `.p2lrt` v2 bundles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoreClip {
    IdleBreath,
    BodyBounce,
    BodySigh,
    BodyTurnBoardL,
    HeadNod,
    HeadTiltCurious,
    HeadTiltListen,
}

impl CoreClip {
    pub const ALL: [Self; 7] = [
        Self::IdleBreath,
        Self::BodyBounce,
        Self::BodySigh,
        Self::BodyTurnBoardL,
        Self::HeadNod,
        Self::HeadTiltCurious,
        Self::HeadTiltListen,
    ];

    pub fn clip_name(self) -> &'static str {
        match self {
            Self::IdleBreath => "idle_breath",
            Self::BodyBounce => "body_bounce",
            Self::BodySigh => "body_sigh",
            Self::BodyTurnBoardL => "body_turn_board_L",
            Self::HeadNod => "head_nod",
            Self::HeadTiltCurious => "head_tilt_curious",
            Self::HeadTiltListen => "head_tilt_listen",
        }
    }

    pub fn default_layer(self) -> MixerLayer {
        match self {
            Self::IdleBreath => MixerLayer::BaseIdle,
            Self::BodyBounce | Self::BodySigh | Self::BodyTurnBoardL => MixerLayer::BodyDynamics,
            Self::HeadNod | Self::HeadTiltCurious | Self::HeadTiltListen => {
                MixerLayer::MicroAccents
            }
        }
    }
}
