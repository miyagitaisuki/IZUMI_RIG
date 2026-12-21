//! Deterministic 20 Hz secondary physics & 6.0 s breathing excitation (`HD-20261221-pr-r1-breathing-physics`).
//!
//! Pure stack-allocated math (zero heap allocations in `step()`), bit-exact across identical
//! `(dt, target)` sequences, and strictly free of whole-body vertical translation (`range_px = 0`).

/// Fixed simulation rate (20 Hz) for secondary physics chains.
pub const SECONDARY_PHYSICS_SIM_FPS: f32 = 20.0;

/// Fixed simulation timestep (`1 / 20 s = 0.05 s`).
pub const SECONDARY_PHYSICS_FIXED_DT: f32 = 1.0 / SECONDARY_PHYSICS_SIM_FPS;

/// Maximum accepted `dt_secs` per call (`0.25 s`) to prevent spring spikes on frame stalls.
pub const SECONDARY_PHYSICS_MAX_DT: f32 = 0.25;

/// Canonical breathing cycle period in seconds (`6.0 s`).
pub const BREATHING_PERIOD_SECS: f32 = 6.0;

/// Clamped parameter bounds derived from Spine 4.2 secondary-motion ranges.
pub const INERTIA_MIN: f32 = 0.43;
pub const INERTIA_MAX: f32 = 1.50;
pub const STRENGTH_MIN: f32 = 23.0;
pub const STRENGTH_MAX: f32 = 69.0;
pub const DAMPING_MIN: f32 = 0.67;
pub const DAMPING_MAX: f32 = 0.87;

/// Clamped secondary physics parameters for a single spring-damper chain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SecondaryPhysicsParams {
    inertia: f32,
    strength: f32,
    damping: f32,
    sim_fps: f32,
}

impl SecondaryPhysicsParams {
    /// Preset for front hair bangs (crisp follow-through, gentle settle).
    pub const HAIR_BANGS: Self = Self {
        inertia: 0.68,
        strength: 47.1,
        damping: 0.85,
        sim_fps: SECONDARY_PHYSICS_SIM_FPS,
    };

    /// Preset for long hair tails and ribbons (slower phase lag, softer damping).
    pub const RIBBON_LONG: Self = Self {
        inertia: 1.10,
        strength: 30.0,
        damping: 0.72,
        sim_fps: SECONDARY_PHYSICS_SIM_FPS,
    };

    /// Preset for collar, chest, and sleeve fabric (tight tracking, minimal overshoot).
    pub const COLLAR_SLEEVE: Self = Self {
        inertia: 0.55,
        strength: 58.0,
        damping: 0.82,
        sim_fps: SECONDARY_PHYSICS_SIM_FPS,
    };

    /// Constructs clamped secondary physics parameters at fixed `sim_fps = 20.0`.
    ///
    /// Non-finite inputs fail-safe to the lower bound of each range.
    #[must_use]
    pub fn new(inertia: f32, strength: f32, damping: f32) -> Self {
        Self {
            inertia: sanitize_clamp(inertia, INERTIA_MIN, INERTIA_MAX, INERTIA_MIN),
            strength: sanitize_clamp(strength, STRENGTH_MIN, STRENGTH_MAX, STRENGTH_MIN),
            damping: sanitize_clamp(damping, DAMPING_MIN, DAMPING_MAX, DAMPING_MIN),
            sim_fps: SECONDARY_PHYSICS_SIM_FPS,
        }
    }

    #[must_use]
    pub const fn inertia(self) -> f32 {
        self.inertia
    }

    #[must_use]
    pub const fn strength(self) -> f32 {
        self.strength
    }

    #[must_use]
    pub const fn damping(self) -> f32 {
        self.damping
    }

    #[must_use]
    pub const fn sim_fps(self) -> f32 {
        self.sim_fps
    }
}

/// Deterministic 20 Hz fixed-timestep damped harmonic oscillator with linear interpolation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SecondaryPhysicsChain {
    params: SecondaryPhysicsParams,
    prev_value: f32,
    curr_value: f32,
    velocity: f32,
    accumulator: f32,
}

impl SecondaryPhysicsChain {
    /// Creates a chain resting at `initial_value` with zero velocity.
    #[must_use]
    pub fn new(params: SecondaryPhysicsParams, initial_value: f32) -> Self {
        let safe_init = if initial_value.is_finite() {
            initial_value
        } else {
            0.0
        };
        Self {
            params,
            prev_value: safe_init,
            curr_value: safe_init,
            velocity: 0.0,
            accumulator: 0.0,
        }
    }

    #[must_use]
    pub const fn params(&self) -> SecondaryPhysicsParams {
        self.params
    }

    /// Returns the current linearly interpolated output value.
    #[must_use]
    pub fn value(&self) -> f32 {
        let fixed_dt = 1.0 / self.params.sim_fps;
        let alpha = (self.accumulator / fixed_dt).clamp(0.0, 1.0);
        self.prev_value + (self.curr_value - self.prev_value) * alpha
    }

    /// Advances the chain by `dt_secs` toward `target` using fixed `1/20 s` ticks
    /// and returns the linearly interpolated output value.
    ///
    /// Performs zero heap allocations. Non-finite or non-positive `dt_secs` leaves
    /// the state unchanged; `dt_secs > 0.25 s` is clamped to `0.25 s`; non-finite
    /// `target` holds the current value safely.
    pub fn step(&mut self, dt_secs: f32, target: f32) -> f32 {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return self.value();
        }
        let safe_target = if target.is_finite() {
            target
        } else {
            self.curr_value
        };
        let clamped_dt = dt_secs.min(SECONDARY_PHYSICS_MAX_DT);
        let fixed_dt = 1.0 / self.params.sim_fps;
        self.accumulator += clamped_dt;

        while self.accumulator >= fixed_dt {
            self.prev_value = self.curr_value;
            self.integrate_fixed_step(fixed_dt, safe_target);
            self.accumulator -= fixed_dt;
        }
        self.value()
    }

    /// Exact closed-form underdamped harmonic oscillator step (`0.67 <= zeta <= 0.87 < 1.0`).
    fn integrate_fixed_step(&mut self, dt: f32, target: f32) {
        let omega = (self.params.strength / self.params.inertia).sqrt();
        let zeta = self.params.damping;
        let omega_d = omega * (1.0 - zeta * zeta).max(1e-6).sqrt();
        let decay = (-zeta * omega * dt).exp();

        let x0 = self.curr_value - target;
        let v0 = self.velocity;
        let c1 = x0;
        let c2 = (v0 + zeta * omega * x0) / omega_d;
        let (sin_wd, cos_wd) = (omega_d * dt).sin_cos();

        let next_x = decay * (c1 * cos_wd + c2 * sin_wd);
        let next_v = decay
            * ((-zeta * omega * c1 + omega_d * c2) * cos_wd
                - (zeta * omega * c2 + omega_d * c1) * sin_wd);

        self.curr_value = target + next_x;
        self.velocity = next_v;
    }
}

/// Output sample produced by [`BreathingExcitation`] for a single point in time.
///
/// Contains only rotational and chest-breathing modifiers — never whole-body Y translation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BreathingSample {
    /// Smooth chest/collar breath factor in `[0.0, 1.0]` on a `6.0 s` cycle.
    pub breath: f32,
    /// Subtle head roll angle (`ParamAngleZ`) in degrees (within `[-3.0, 3.0]`).
    pub head_tilt_deg: f32,
    /// Subtle torso roll angle (`ParamBodyAngleZ`) in degrees.
    pub torso_sway_deg: f32,
    /// Mirrored `(left, right)` shoulder/arm breathing swing values.
    pub shoulders: (f32, f32),
}

/// Deterministic `6.0 s` breathing & micro-sway excitation generator with mirrored shoulders.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BreathingExcitation {
    period_secs: f32,
    elapsed_secs: f32,
    head_tilt_amp_deg: f32,
    torso_sway_amp_deg: f32,
    shoulder_amp: f32,
}

impl Default for BreathingExcitation {
    fn default() -> Self {
        Self::new(0.0)
    }
}

impl BreathingExcitation {
    /// Default gentle head-tilt amplitude (`1.76°`, reduced 20% from `2.2°`, within `±1.5°..±3.0°`).
    pub const DEFAULT_HEAD_TILT_AMP_DEG: f32 = 1.76;
    /// Default subtle torso-sway amplitude (`1.1°`).
    pub const DEFAULT_TORSO_SWAY_AMP_DEG: f32 = 1.1;
    /// Default subtle shoulder/arm breathing swing amplitude.
    pub const DEFAULT_SHOULDER_AMP: f32 = 0.08;

    /// Creates a `6.0 s` breathing excitation generator with an optional initial phase offset.
    #[must_use]
    pub fn new(phase_offset_secs: f32) -> Self {
        let safe_offset = if phase_offset_secs.is_finite() {
            phase_offset_secs.rem_euclid(BREATHING_PERIOD_SECS)
        } else {
            0.0
        };
        Self {
            period_secs: BREATHING_PERIOD_SECS,
            elapsed_secs: safe_offset,
            head_tilt_amp_deg: Self::DEFAULT_HEAD_TILT_AMP_DEG,
            torso_sway_amp_deg: Self::DEFAULT_TORSO_SWAY_AMP_DEG,
            shoulder_amp: Self::DEFAULT_SHOULDER_AMP,
        }
    }

    #[must_use]
    pub const fn period_secs(&self) -> f32 {
        self.period_secs
    }

    /// Returns mirrored `(left, right)` shoulder offsets from a right-shoulder value.
    ///
    /// Non-finite inputs fail-safe to `(0.0, 0.0)`.
    #[must_use]
    pub fn mirrored_shoulder(right: f32) -> (f32, f32) {
        if !right.is_finite() {
            return (0.0, 0.0);
        }
        (-right, right)
    }

    /// Evaluates the breathing sample at `time_secs` without mutating internal clock state.
    #[must_use]
    pub fn sample_at(&self, time_secs: f32) -> BreathingSample {
        let t = if time_secs.is_finite() {
            time_secs
        } else {
            self.elapsed_secs
        };
        let phase = std::f32::consts::TAU * (t / self.period_secs);
        // Smooth [0, 1] inhale/exhale envelope on a 6.0 s period.
        let breath = (0.5 - 0.5 * phase.cos()).clamp(0.0, 1.0);
        // Gentle head roll on a slower harmonic (half breath frequency + soft overtone) within ±3°.
        let head_tilt_deg = (self.head_tilt_amp_deg
            * (0.75 * (phase * 0.5).sin() + 0.25 * (phase * 1.0).sin()))
        .clamp(-3.0, 3.0);
        // Subtle phase-shifted torso sway so chest & head don't move rigidly together.
        let torso_sway_deg = self.torso_sway_amp_deg * (phase * 0.5 - 0.45).sin();
        let right_shoulder = self.shoulder_amp * (breath - 0.5) * 2.0;
        let shoulders = Self::mirrored_shoulder(right_shoulder);
        BreathingSample {
            breath,
            head_tilt_deg,
            torso_sway_deg,
            shoulders,
        }
    }

    /// Advances the internal clock by `dt_secs` (clamped to `0.0..=0.25 s`) and returns the sample.
    pub fn step(&mut self, dt_secs: f32) -> BreathingSample {
        if dt_secs.is_finite() && dt_secs > 0.0 {
            self.elapsed_secs += dt_secs.min(SECONDARY_PHYSICS_MAX_DT);
        }
        self.sample_at(self.elapsed_secs)
    }
}

/// Default indoor air-conditioned cafe wind scale (`20%` of normal outdoor wind).
pub const AMBIENT_WIND_DEFAULT_SCALE: f32 = 0.20;
/// Lower bound for ambient wind scale (`0%`, calm).
pub const AMBIENT_WIND_MIN_SCALE: f32 = 0.0;
/// Upper ceiling for indoor cafe ambient wind scale (`25%` of normal outdoor wind).
pub const AMBIENT_WIND_MAX_SCALE: f32 = 0.25;
/// Calm interval in seconds between periodic gentle cafe breezes (`5.0 s`).
pub const AMBIENT_BREEZE_INTERVAL_SECS: f32 = 5.0;
/// Duration in seconds of each gentle `breeze` gust (`2.2 s`, matching `IZUMI_LIVE2D`).
pub const AMBIENT_BREEZE_DURATION_SECS: f32 = 2.2;
/// Total periodic cycle length (`5.0 s` calm + `2.2 s` breeze = `7.2 s`).
pub const AMBIENT_BREEZE_CYCLE_SECS: f32 =
    AMBIENT_BREEZE_INTERVAL_SECS + AMBIENT_BREEZE_DURATION_SECS;

/// Computes a deterministic 64-bit wind seed from `episode_id` and `character_id`.
///
/// Uses FNV-1a followed by a SplitMix64 avalanche step (zero heap allocations, bit-exact).
#[must_use]
pub fn wind_seed_from_ids(episode_id: &str, character_id: &str) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    let mut h = FNV_OFFSET;
    for &b in episode_id.trim().as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(FNV_PRIME);
    }
    h ^= 0xff;
    h = h.wrapping_mul(FNV_PRIME);
    for &b in character_id.trim().as_bytes() {
        h ^= u64::from(b.to_ascii_lowercase());
        h = h.wrapping_mul(FNV_PRIME);
    }
    splitmix64(h)
}

/// Output sample produced by [`AmbientWind`] for a single point in time.
///
/// Contains only subtle rotational/hair-strand offsets — never whole-body Y translation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AmbientWindSample {
    /// Subtle front-bangs breeze offset in degrees (clamped to `[-0.8, 0.8]`).
    pub bangs_deg: f32,
    /// Subtle long-hair / side-ribbon breeze offset in degrees (clamped to `[-1.0, 1.0]`).
    pub ribbon_deg: f32,
    /// Ultra-subtle collar/sleeve fabric rustle in degrees (clamped to `[-0.4, 0.4]`).
    pub collar_deg: f32,
    /// Smooth `[0.0, 1.0]` intermittent AC-draft / 5 s breeze envelope.
    pub gust_envelope: f32,
}

/// Deterministic indoor "air-conditioned cafe" ambient wind generator.
///
/// Fires a smooth `2.2 s` `sin(u * PI)` breeze every `5.0 s` (`7.2 s` cycle, phase-offset per
/// character seed so hosts never sway in lockstep), modulated by three incommensurate resonant
/// sine frequencies at `15–25%` of normal outdoor breeze amplitude.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AmbientWind {
    seed: u64,
    scale: f32,
    elapsed_secs: f32,
    freq_slow: f32,
    freq_mid: f32,
    freq_fine: f32,
    gust_period: f32,
    phase_slow: f32,
    phase_mid: f32,
    phase_fine: f32,
    phase_gust_a: f32,
    phase_gust_b: f32,
    phase_breeze_offset: f32,
}

impl AmbientWind {
    /// Creates an indoor cafe wind generator from a 64-bit deterministic seed at default scale (`0.20`).
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self::with_scale(seed, AMBIENT_WIND_DEFAULT_SCALE)
    }

    /// Creates an indoor cafe wind generator seeded from `episode_id` and `character_id`.
    #[must_use]
    pub fn for_character(episode_id: &str, character_id: &str) -> Self {
        Self::new(wind_seed_from_ids(episode_id, character_id))
    }

    /// Creates an indoor cafe wind generator with an explicit amplitude scale clamped to `0.0..=0.25`.
    #[must_use]
    pub fn with_scale(seed: u64, scale: f32) -> Self {
        let clamped_scale = sanitize_clamp(
            scale,
            AMBIENT_WIND_MIN_SCALE,
            AMBIENT_WIND_MAX_SCALE,
            AMBIENT_WIND_DEFAULT_SCALE,
        );
        let mut s = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut next_unit = || -> f32 {
            s = splitmix64(s);
            // Map top 24 bits to [0.0, 1.0) deterministically.
            ((s >> 40) as f32) / ((1_u32 << 24) as f32)
        };
        let tau = std::f32::consts::TAU;
        Self {
            seed,
            scale: clamped_scale,
            elapsed_secs: 0.0,
            freq_slow: 0.19 + 0.08 * next_unit(),
            freq_mid: 0.47 + 0.16 * next_unit(),
            freq_fine: 0.93 + 0.26 * next_unit(),
            gust_period: 8.5 + 4.5 * next_unit(),
            phase_slow: tau * next_unit(),
            phase_mid: tau * next_unit(),
            phase_fine: tau * next_unit(),
            phase_gust_a: tau * next_unit(),
            phase_gust_b: tau * next_unit(),
            phase_breeze_offset: AMBIENT_BREEZE_CYCLE_SECS * next_unit(),
        }
    }

    #[must_use]
    pub const fn seed(&self) -> u64 {
        self.seed
    }

    #[must_use]
    pub const fn scale(&self) -> f32 {
        self.scale
    }

    /// Evaluates the ambient wind sample at `time_secs` without mutating internal clock state.
    #[must_use]
    pub fn sample_at(&self, time_secs: f32) -> AmbientWindSample {
        let t = if time_secs.is_finite() {
            time_secs
        } else {
            self.elapsed_secs
        };
        let tau = std::f32::consts::TAU;
        // Periodic 5.0 s calm + 2.2 s gentle breeze (`env = sin(u * PI)`), phase-offset by seed.
        let cycle_t = (t + self.phase_breeze_offset).rem_euclid(AMBIENT_BREEZE_CYCLE_SECS);
        let gust_envelope = if cycle_t >= AMBIENT_BREEZE_INTERVAL_SECS {
            let u = ((cycle_t - AMBIENT_BREEZE_INTERVAL_SECS) / AMBIENT_BREEZE_DURATION_SECS)
                .clamp(0.0, 1.0);
            (u * std::f32::consts::PI).sin().clamp(0.0, 1.0)
        } else {
            let gust_a = (tau * (t / self.gust_period) + self.phase_gust_a).sin();
            let gust_b = (tau * (t / (self.gust_period * 1.618_034)) + self.phase_gust_b).cos();
            let gust_raw = 0.5 + 0.5 * gust_a * (0.65 + 0.35 * gust_b);
            (0.06 * smoothstep(0.36, 0.92, gust_raw)).clamp(0.0, 0.08)
        };

        // Multi-frequency resonant wave (3 incommensurate harmonics, normalized to [-1, 1]).
        let w_slow = (tau * self.freq_slow * t + self.phase_slow).sin();
        let w_mid = (tau * self.freq_mid * t + self.phase_mid).sin();
        let w_fine = (tau * self.freq_fine * t + self.phase_fine).sin();
        let wave_bangs = (0.55 * w_slow + 0.32 * w_mid + 0.13 * w_fine).clamp(-1.0, 1.0);

        // Long hair/ribbons lag slightly behind bangs and respond more to the slower harmonic.
        let w_slow_lag = (tau * self.freq_slow * t + self.phase_slow - 0.55).sin();
        let w_mid_lag = (tau * self.freq_mid * t + self.phase_mid - 0.85).sin();
        let wave_ribbon = (0.68 * w_slow_lag + 0.24 * w_mid_lag + 0.08 * w_fine).clamp(-1.0, 1.0);
        let wave_collar = (0.80 * w_slow_lag + 0.20 * w_mid_lag).clamp(-1.0, 1.0);

        // Bias slightly toward a gentle directional drift during active breezes so hair clearly sways.
        let breeze_dir = 0.35 * gust_envelope;
        let bangs_deg =
            (self.scale * 3.1 * gust_envelope * (wave_bangs + breeze_dir)).clamp(-0.8, 0.8);
        let ribbon_deg =
            (self.scale * 4.0 * gust_envelope * (wave_ribbon + breeze_dir)).clamp(-1.0, 1.0);
        let collar_deg = (self.scale * 1.4 * gust_envelope * wave_collar).clamp(-0.4, 0.4);

        AmbientWindSample {
            bangs_deg,
            ribbon_deg,
            collar_deg,
            gust_envelope,
        }
    }

    /// Advances the internal clock by `dt_secs` (clamped to `0.0..=0.25 s`) and returns the sample.
    pub fn step(&mut self, dt_secs: f32) -> AmbientWindSample {
        if dt_secs.is_finite() && dt_secs > 0.0 {
            self.elapsed_secs += dt_secs.min(SECONDARY_PHYSICS_MAX_DT);
        }
        self.sample_at(self.elapsed_secs)
    }
}

/// Output sample produced by [`AutonomousActing`] ("Tự diễn") for a single frame.
///
/// Strictly omits whole-body Y translation (`range_px = 0`) and fake mouth bursts (`talkBurst`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutonomousActingSample {
    /// Procedural head yaw (`ParamAngleX`) in degrees, clamped to `[-10.0, 10.0]`.
    pub head_yaw_deg: f32,
    /// Procedural head pitch (`ParamAngleY`) in degrees, clamped to `[-6.0, 6.0]`.
    pub head_pitch_deg: f32,
    /// Procedural head roll (`ParamAngleZ`) in degrees, clamped to `[-5.0, 5.0]`.
    pub head_roll_deg: f32,
    /// Coupled torso yaw (`ParamBodyAngleX`) in degrees, clamped to `[-4.0, 4.0]`.
    pub body_yaw_deg: f32,
    /// Coupled torso roll (`ParamBodyAngleZ`) in degrees, clamped to `[-3.0, 3.0]`.
    pub body_roll_deg: f32,
    /// Gentle brow lift/drop (`ParamBrowLY`/`ParamBrowRY`) in `[-0.25, 0.25]`.
    pub brow_y: f32,
    /// Left arm/shoulder organic sway (`ParamArmLSwing`) in `[-0.35, 0.35]`.
    pub arm_l: f32,
    /// Right arm/shoulder phase-lagged organic sway (`ParamArmRSwing`) in `[-0.35, 0.35]`.
    pub arm_r: f32,
    /// Subtle eye horizontal drift (`ParamEyeBallX`) in `[-0.25, 0.25]`.
    pub eye_x: f32,
    /// Subtle eye vertical drift (`ParamEyeBallY`) in `[-0.15, 0.15]`.
    pub eye_y: f32,
}

/// Deterministic always-on "Tự diễn" procedural acting generator ported from `IZUMI_LIVE2D` `demo`
/// mode and scaled (~45–50%) for 9:16 bust-up podcast framing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutonomousActing {
    elapsed_secs: f32,
    phase_a: f32,
    phase_b: f32,
}

impl AutonomousActing {
    /// Creates an autonomous acting generator with deterministic phase offsets derived from `seed`.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        let s1 = splitmix64(seed ^ 0x517c_c1b7_2722_0a95);
        let s2 = splitmix64(s1);
        let u1 = ((s1 >> 40) as f32) / ((1_u32 << 24) as f32);
        let u2 = ((s2 >> 40) as f32) / ((1_u32 << 24) as f32);
        let tau = std::f32::consts::TAU;
        Self {
            elapsed_secs: 0.0,
            phase_a: tau * u1,
            phase_b: tau * u2,
        }
    }

    /// Evaluates the autonomous acting sample at `time_secs` given current `breath` in `[0, 1]`.
    #[must_use]
    pub fn sample_at(&self, time_secs: f32, breath: f32) -> AutonomousActingSample {
        let t = if time_secs.is_finite() {
            time_secs
        } else {
            self.elapsed_secs
        };
        let safe_breath = sanitize_clamp(breath, 0.0, 1.0, 0.5);
        let head_yaw_deg = ((t * 0.72 + self.phase_a).sin() * 6.8
            + (t * 1.45 + self.phase_b).sin() * 1.44)
            .clamp(-8.0, 8.0);
        let head_pitch_deg = ((t * 0.54 + 0.8 + self.phase_a).sin() * 4.16).clamp(-4.8, 4.8);
        let head_roll_deg = ((t * 0.62 + 1.4 + self.phase_b).sin() * 3.6).clamp(-4.0, 4.0);
        let body_yaw_deg = (head_yaw_deg * 0.34).clamp(-4.0, 4.0);
        let body_roll_deg = (head_roll_deg * 0.38).clamp(-3.0, 3.0);
        let brow_y = ((t * 0.9 + self.phase_b).sin() * 0.14 + (safe_breath - 0.42) * 0.08)
            .clamp(-0.25, 0.25);
        let arm_l = ((t * 1.15 + self.phase_a).sin() * 0.14 + (safe_breath - 0.45) * 0.12)
            .clamp(-0.35, 0.35);
        let arm_r = ((t * 1.15 + 0.65 + self.phase_a).sin() * 0.14 + (safe_breath - 0.45) * 0.12)
            .clamp(-0.35, 0.35);
        let eye_x = ((t * 1.15 + self.phase_a).sin() * 0.18).clamp(-0.25, 0.25);
        let eye_y = ((t * 0.86 + self.phase_b).cos() * 0.10).clamp(-0.15, 0.15);

        AutonomousActingSample {
            head_yaw_deg,
            head_pitch_deg,
            head_roll_deg,
            body_yaw_deg,
            body_roll_deg,
            brow_y,
            arm_l,
            arm_r,
            eye_x,
            eye_y,
        }
    }

    /// Advances the internal clock by `dt_secs` (clamped to `0.0..=0.25 s`) and returns the sample.
    pub fn step(&mut self, dt_secs: f32, breath: f32) -> AutonomousActingSample {
        if dt_secs.is_finite() && dt_secs > 0.0 {
            self.elapsed_secs += dt_secs.min(SECONDARY_PHYSICS_MAX_DT);
        }
        self.sample_at(self.elapsed_secs, breath)
    }
}

/// Listening reaction gesture applied periodically during non-speaking podcast loops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListeningMotion {
    /// No extra listening gesture (used for speaking turns).
    #[default]
    None,
    /// Attentive head-tilt (`IZUMI_LIVE2D` `tilt`, `1.6 s` pulse) while listening to another host.
    Tilt,
    /// Agreeing 2-beat head nod (`IZUMI_LIVE2D` `nod`, `1.35 s` pulse) with soft eye-narrowing.
    Nod,
}

/// Output sample produced by [`ListeningMotion::sample_at`] for a single frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ListeningMotionSample {
    pub head_yaw_deg: f32,
    pub head_pitch_deg: f32,
    pub head_roll_deg: f32,
    pub body_roll_deg: f32,
    pub brow_y: f32,
    pub eye_x: f32,
    pub arm_l: f32,
    pub arm_r: f32,
    /// Multiplier for eye openness in `[0.85, 1.0]` (`1.0` = neutral).
    pub eye_open_scale: f32,
}

impl Default for ListeningMotionSample {
    fn default() -> Self {
        Self {
            head_yaw_deg: 0.0,
            head_pitch_deg: 0.0,
            head_roll_deg: 0.0,
            body_roll_deg: 0.0,
            brow_y: 0.0,
            eye_x: 0.0,
            arm_l: 0.0,
            arm_r: 0.0,
            eye_open_scale: 1.0,
        }
    }
}

impl ListeningMotion {
    /// Parses a listening motion tag (`tilt`/`curious` -> `Tilt`, `nod`/`agree` -> `Nod`).
    #[must_use]
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) if s.eq_ignore_ascii_case("tilt") || s.eq_ignore_ascii_case("curious") => {
                Self::Tilt
            }
            Some(s) if s.eq_ignore_ascii_case("nod") || s.eq_ignore_ascii_case("agree") => {
                Self::Nod
            }
            _ => Self::None,
        }
    }

    /// Evaluates the periodic listening gesture at `time_secs`, deterministically phased by `seed`.
    #[must_use]
    pub fn sample_at(self, time_secs: f32, seed: u64) -> ListeningMotionSample {
        if !time_secs.is_finite() || matches!(self, Self::None) {
            return ListeningMotionSample::default();
        }
        let phase_u =
            ((splitmix64(seed ^ 0xa5a5_5a5a_f0f0_0f0f) >> 40) as f32) / ((1_u32 << 24) as f32);
        match self {
            Self::None => ListeningMotionSample::default(),
            Self::Tilt => {
                // 1.6 s tilt pulse repeating every 4.0 s (fits cleanly twice inside an 8 s loop).
                const CYCLE: f32 = 4.0;
                const DUR: f32 = 1.6;
                const DELAY: f32 = 0.4;
                let local = (time_secs + phase_u * 0.6).rem_euclid(CYCLE);
                if !(DELAY..=(DELAY + DUR)).contains(&local) {
                    return ListeningMotionSample::default();
                }
                let u = ((local - DELAY) / DUR).clamp(0.0, 1.0);
                let env = (u * std::f32::consts::PI).sin();
                let wave = (u * 1.5 * std::f32::consts::PI).sin();
                ListeningMotionSample {
                    head_yaw_deg: (3.04 * wave * env).clamp(-4.0, 4.0),
                    head_pitch_deg: 0.0,
                    head_roll_deg: (7.6 * wave * env).clamp(-8.8, 8.8),
                    body_roll_deg: (1.6 * wave * env).clamp(-2.4, 2.4),
                    brow_y: (0.20 * env).clamp(0.0, 0.25),
                    eye_x: (-0.16 * wave * env).clamp(-0.25, 0.25),
                    arm_l: (0.14 * wave * env).clamp(-0.25, 0.25),
                    arm_r: (-0.14 * wave * env).clamp(-0.25, 0.25),
                    eye_open_scale: 1.0,
                }
            }
            Self::Nod => {
                // 0.85 s single smooth agreeing nod (1 dip & return, never double-nodding).
                const CYCLE: f32 = 3.2;
                const DUR: f32 = 0.85;
                const DELAY: f32 = 0.25;
                let local = (time_secs + phase_u * 0.4).rem_euclid(CYCLE);
                if !(DELAY..=(DELAY + DUR)).contains(&local) {
                    return ListeningMotionSample::default();
                }
                let u = ((local - DELAY) / DUR).clamp(0.0, 1.0);
                let env = (u * std::f32::consts::PI).sin();
                ListeningMotionSample {
                    head_yaw_deg: 0.0,
                    head_pitch_deg: (-9.2 * env).clamp(-10.4, 4.0),
                    head_roll_deg: 0.0,
                    body_roll_deg: (0.72 * (u * 2.0 * std::f32::consts::PI).sin() * env)
                        .clamp(-1.6, 1.6),
                    brow_y: 0.0,
                    eye_x: 0.0,
                    arm_l: 0.0,
                    arm_r: 0.0,
                    eye_open_scale: (1.0 - 0.14 * env).clamp(0.85, 1.0),
                }
            }
        }
    }
}

/// Interval in seconds between scheduled random acting motions (`3.0 s`).
pub const MOTION_SCHEDULER_INTERVAL_SECS: f32 = 3.0;
/// Duration of a single-beat agreeing nod (`0.85 s`).
pub const MOTION_NOD_DURATION_SECS: f32 = 0.85;
/// Duration of a curious head tilt (`1.6 s`).
pub const MOTION_TILT_DURATION_SECS: f32 = 1.6;
/// Duration of a full-strength breeze gust (`2.2 s`).
pub const MOTION_BREEZE_DURATION_SECS: f32 = 2.2;
/// Duration of a rotational upper-body bounce (`1.2 s`, zero vertical Y shift).
pub const MOTION_BOUNCE_DURATION_SECS: f32 = 1.2;

/// Random motion kind triggered every `3.0 s` by [`MotionScheduler`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RandomMotionKind {
    #[default]
    None,
    /// Single smooth downward nod (~50% gate when rolled).
    Nod,
    /// Expressive head tilt (`IZUMI_LIVE2D` `tilt`).
    Tilt,
    /// Full-strength hair breeze (`±1.0` hair drive, `IZUMI_LIVE2D` `breeze` + max hair flow).
    Breeze,
    /// Upper-body rotational bounce (`IZUMI_LIVE2D` `bounce`, zero `bodyPosY`).
    Bounce,
}

/// Output sample produced by [`MotionScheduler`] for a single frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionSchedulerSample {
    pub active_kind: RandomMotionKind,
    pub head_yaw_deg: f32,
    pub head_pitch_deg: f32,
    pub head_roll_deg: f32,
    pub body_roll_deg: f32,
    pub brow_y: f32,
    pub eye_x: f32,
    pub arm_l: f32,
    pub arm_r: f32,
    /// Multiplier for eye openness in `[0.72, 1.0]` (`1.0` = neutral).
    pub eye_open_scale: f32,
    /// Direct normalized front-hair breeze drive in `[-1.0, 1.0]`.
    pub hair_front_wind: f32,
    /// Direct normalized back-hair breeze drive in `[-1.0, 1.0]`.
    pub hair_back_wind: f32,
    /// Direct normalized side-hair breeze drive in `[-1.0, 1.0]`.
    pub hair_side_wind: f32,
    /// Smooth `[0.0, 1.0]` breeze intensity envelope.
    pub breeze_envelope: f32,
}

impl Default for MotionSchedulerSample {
    fn default() -> Self {
        Self {
            active_kind: RandomMotionKind::None,
            head_yaw_deg: 0.0,
            head_pitch_deg: 0.0,
            head_roll_deg: 0.0,
            body_roll_deg: 0.0,
            brow_y: 0.0,
            eye_x: 0.0,
            arm_l: 0.0,
            arm_r: 0.0,
            eye_open_scale: 1.0,
            hair_front_wind: 0.0,
            hair_back_wind: 0.0,
            hair_side_wind: 0.0,
            breeze_envelope: 0.0,
        }
    }
}

/// Deterministic `3.0 s` random motion scheduler for continuous full-timeline podcast acting.
///
/// Every `3.0 s` (phase-staggered per `seed` so co-hosts never move in lockstep), randomly picks
/// one of `Nod` (single beat, 50% probability gate), `Tilt`, `Breeze` (maximum `±1.0` hair drive),
/// or `Bounce` (rotational/upper-body only, zero `bodyPosY`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionScheduler {
    seed: u64,
    phase_offset_secs: f32,
    elapsed_secs: f32,
}

impl MotionScheduler {
    /// Creates a deterministic `3.0 s` motion scheduler seeded per `(episode_id, character_id)`.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        let u = ((splitmix64(seed ^ 0x3c6e_f372_fe94_f82b) >> 40) as f32) / ((1_u32 << 24) as f32);
        Self {
            seed,
            phase_offset_secs: u * MOTION_SCHEDULER_INTERVAL_SECS,
            elapsed_secs: 0.0,
        }
    }

    /// Creates a scheduler seeded from `episode_id` and `character_id`.
    #[must_use]
    pub fn for_character(episode_id: &str, character_id: &str) -> Self {
        Self::new(wind_seed_from_ids(episode_id, character_id))
    }

    #[must_use]
    pub const fn seed(&self) -> u64 {
        self.seed
    }

    /// Returns which motion is assigned to `slot_idx` (`0, 1, 2, ...`).
    #[must_use]
    pub fn slot_kind(&self, slot_idx: u64) -> RandomMotionKind {
        let h = splitmix64(self.seed ^ slot_idx.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        match h & 3 {
            0 => {
                // 50% probability gate on Nod so characters never nod incessantly.
                if ((h >> 8) & 1) == 0 {
                    RandomMotionKind::Nod
                } else {
                    RandomMotionKind::None
                }
            }
            1 => RandomMotionKind::Tilt,
            2 => RandomMotionKind::Breeze,
            _ => RandomMotionKind::Bounce,
        }
    }

    /// Evaluates the scheduled random motion at `time_secs` without mutating internal state.
    #[must_use]
    pub fn sample_at(&self, time_secs: f32) -> MotionSchedulerSample {
        if !time_secs.is_finite() || time_secs < 0.0 {
            return MotionSchedulerSample::default();
        }
        let shifted = time_secs + self.phase_offset_secs;
        let slot_f = (shifted / MOTION_SCHEDULER_INTERVAL_SECS).floor();
        if !slot_f.is_finite() || slot_f < 0.0 {
            return MotionSchedulerSample::default();
        }
        let slot_idx = slot_f as u64;
        let local_t = shifted - slot_f * MOTION_SCHEDULER_INTERVAL_SECS;
        let kind = self.slot_kind(slot_idx);
        let h = splitmix64(self.seed ^ slot_idx.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let pi = std::f32::consts::PI;

        match kind {
            RandomMotionKind::None => MotionSchedulerSample::default(),
            RandomMotionKind::Nod => {
                if local_t > MOTION_NOD_DURATION_SECS {
                    return MotionSchedulerSample::default();
                }
                let u = (local_t / MOTION_NOD_DURATION_SECS).clamp(0.0, 1.0);
                let env = (u * pi).sin();
                MotionSchedulerSample {
                    active_kind: RandomMotionKind::Nod,
                    head_pitch_deg: (-9.2 * env).clamp(-10.4, 4.0),
                    body_roll_deg: (0.72 * (u * 2.0 * pi).sin() * env).clamp(-1.6, 1.6),
                    eye_open_scale: (1.0 - 0.14 * env).clamp(0.85, 1.0),
                    ..MotionSchedulerSample::default()
                }
            }
            RandomMotionKind::Tilt => {
                if local_t > MOTION_TILT_DURATION_SECS {
                    return MotionSchedulerSample::default();
                }
                let u = (local_t / MOTION_TILT_DURATION_SECS).clamp(0.0, 1.0);
                let env = (u * pi).sin();
                let wave = (u * 1.5 * pi).sin();
                MotionSchedulerSample {
                    active_kind: RandomMotionKind::Tilt,
                    head_yaw_deg: (3.04 * wave * env).clamp(-4.0, 4.0),
                    head_roll_deg: (7.6 * wave * env).clamp(-8.8, 8.8),
                    body_roll_deg: (1.6 * wave * env).clamp(-2.4, 2.4),
                    brow_y: (0.20 * env).clamp(0.0, 0.25),
                    eye_x: (-0.16 * wave * env).clamp(-0.25, 0.25),
                    arm_l: (0.14 * wave * env).clamp(-0.25, 0.25),
                    arm_r: (-0.14 * wave * env).clamp(-0.25, 0.25),
                    ..MotionSchedulerSample::default()
                }
            }
            RandomMotionKind::Breeze => {
                if local_t > MOTION_BREEZE_DURATION_SECS {
                    return MotionSchedulerSample::default();
                }
                let u = (local_t / MOTION_BREEZE_DURATION_SECS).clamp(0.0, 1.0);
                let env = (u * pi).sin().clamp(0.0, 1.0);
                // Broadened envelope holds hair at maximum wind sweep across the gust peak.
                let env_strong = env.powf(0.65);
                let dir = if ((h >> 16) & 1) == 0 {
                    1.0_f32
                } else {
                    -1.0_f32
                };
                let wave_f = 0.72 * dir + 0.45 * (u * 3.0 * pi).sin() + 0.20 * (u * 6.0 * pi).sin();
                let wave_b =
                    0.80 * dir + 0.42 * (u * 2.5 * pi - 0.5).sin() + 0.18 * (u * 5.0 * pi).sin();
                let wave_s = 0.78 * dir + 0.44 * (u * 2.8 * pi - 0.3).sin();
                MotionSchedulerSample {
                    active_kind: RandomMotionKind::Breeze,
                    head_yaw_deg: (4.8 * env * dir).clamp(-6.4, 6.4),
                    head_roll_deg: (-4.8 * (u * 2.0 * pi).sin() * env).clamp(-6.4, 6.4),
                    body_roll_deg: (-1.76 * (u * 2.0 * pi).sin() * env).clamp(-2.8, 2.8),
                    arm_l: (0.26 * env).clamp(-0.55, 0.75),
                    arm_r: (0.16 * env).clamp(-0.55, 0.75),
                    eye_open_scale: (1.0 - 0.24 * env).clamp(0.72, 1.0),
                    hair_front_wind: (wave_f * env_strong * 1.35).clamp(-1.0, 1.0),
                    hair_back_wind: (wave_b * env_strong * 1.45).clamp(-1.0, 1.0),
                    hair_side_wind: (wave_s * env_strong * 1.40).clamp(-1.0, 1.0),
                    breeze_envelope: env,
                    ..MotionSchedulerSample::default()
                }
            }
            RandomMotionKind::Bounce => {
                if local_t > MOTION_BOUNCE_DURATION_SECS {
                    return MotionSchedulerSample::default();
                }
                let u = (local_t / MOTION_BOUNCE_DURATION_SECS).clamp(0.0, 1.0);
                let env = (u * pi).sin();
                let hop = (u * 3.0 * pi).sin() * (1.0 - u);
                MotionSchedulerSample {
                    active_kind: RandomMotionKind::Bounce,
                    head_pitch_deg: (hop * 8.0).clamp(-9.6, 9.6),
                    head_roll_deg: ((u * 2.0 * pi).sin() * 6.4 * env).clamp(-8.0, 8.0),
                    body_roll_deg: ((u * 2.0 * pi).sin() * 2.24 * env).clamp(-3.2, 3.2),
                    brow_y: (0.40 * env).clamp(-0.3, 0.45),
                    arm_l: (0.48 * env + hop * 0.24).clamp(-0.55, 0.75),
                    arm_r: (0.48 * env + hop * 0.24).clamp(-0.55, 0.75),
                    ..MotionSchedulerSample::default()
                }
            }
        }
    }

    /// Advances the internal clock by `dt_secs` (clamped to `0.0..=0.25 s`) and returns the sample.
    pub fn step(&mut self, dt_secs: f32) -> MotionSchedulerSample {
        if dt_secs.is_finite() && dt_secs > 0.0 {
            self.elapsed_secs += dt_secs.min(SECONDARY_PHYSICS_MAX_DT);
        }
        self.sample_at(self.elapsed_secs)
    }
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn sanitize_clamp(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_clamp_bounds_and_presets_match_contract() {
        let low = SecondaryPhysicsParams::new(0.01, 1.0, 0.1);
        assert_eq!(low.inertia(), INERTIA_MIN);
        assert_eq!(low.strength(), STRENGTH_MIN);
        assert_eq!(low.damping(), DAMPING_MIN);
        assert_eq!(low.sim_fps(), 20.0);

        let high = SecondaryPhysicsParams::new(99.0, 999.0, 5.0);
        assert_eq!(high.inertia(), INERTIA_MAX);
        assert_eq!(high.strength(), STRENGTH_MAX);
        assert_eq!(high.damping(), DAMPING_MAX);
        assert_eq!(high.sim_fps(), 20.0);

        let bad = SecondaryPhysicsParams::new(f32::NAN, f32::INFINITY, f32::NEG_INFINITY);
        assert_eq!(bad.inertia(), INERTIA_MIN);
        assert_eq!(bad.strength(), STRENGTH_MIN);
        assert_eq!(bad.damping(), DAMPING_MIN);

        assert!((SecondaryPhysicsParams::HAIR_BANGS.inertia() - 0.68).abs() < 1e-6);
        assert!((SecondaryPhysicsParams::HAIR_BANGS.strength() - 47.1).abs() < 1e-6);
        assert!((SecondaryPhysicsParams::HAIR_BANGS.damping() - 0.85).abs() < 1e-6);

        assert!((SecondaryPhysicsParams::RIBBON_LONG.inertia() - 1.10).abs() < 1e-6);
        assert!((SecondaryPhysicsParams::RIBBON_LONG.strength() - 30.0).abs() < 1e-6);
        assert!((SecondaryPhysicsParams::RIBBON_LONG.damping() - 0.72).abs() < 1e-6);

        assert!((SecondaryPhysicsParams::COLLAR_SLEEVE.inertia() - 0.55).abs() < 1e-6);
        assert!((SecondaryPhysicsParams::COLLAR_SLEEVE.strength() - 58.0).abs() < 1e-6);
        assert!((SecondaryPhysicsParams::COLLAR_SLEEVE.damping() - 0.82).abs() < 1e-6);
    }

    #[test]
    fn all_presets_converge_to_target_without_exploding() {
        for preset in [
            SecondaryPhysicsParams::HAIR_BANGS,
            SecondaryPhysicsParams::RIBBON_LONG,
            SecondaryPhysicsParams::COLLAR_SLEEVE,
            SecondaryPhysicsParams::new(INERTIA_MIN, STRENGTH_MAX, DAMPING_MIN),
        ] {
            let mut chain = SecondaryPhysicsChain::new(preset, 0.0);
            let mut max_abs = 0.0_f32;
            for _ in 0..180 {
                let v = chain.step(1.0 / 30.0, 1.0);
                assert!(v.is_finite());
                max_abs = max_abs.max(v.abs());
            }
            assert!(
                max_abs < 1.5,
                "spring overshot excessively: {max_abs} for {preset:?}"
            );
            assert!(
                (chain.value() - 1.0).abs() < 1e-3,
                "chain did not converge: {} for {preset:?}",
                chain.value()
            );
        }
    }

    #[test]
    fn chain_is_bit_exact_deterministic_and_handles_bad_dt_and_nan() {
        let mut a = SecondaryPhysicsChain::new(SecondaryPhysicsParams::HAIR_BANGS, 0.0);
        let mut b = SecondaryPhysicsChain::new(SecondaryPhysicsParams::HAIR_BANGS, 0.0);
        let inputs = [
            (1.0 / 30.0, 1.0),
            (1.0 / 30.0, 0.8),
            (1.0 / 60.0, -0.5),
            (0.0, 10.0),
            (-0.1, 10.0),
            (f32::NAN, 10.0),
            (f32::INFINITY, 10.0),
            (5.0, 0.25), // clamped to 0.25 s
            (1.0 / 30.0, f32::NAN),
        ];
        for (dt, target) in inputs {
            let va = a.step(dt, target);
            let vb = b.step(dt, target);
            assert_eq!(va.to_bits(), vb.to_bits());
            assert!(va.is_finite());
        }
    }

    #[test]
    fn sub_20hz_interpolation_is_smooth_between_fixed_ticks() {
        let mut chain = SecondaryPhysicsChain::new(SecondaryPhysicsParams::RIBBON_LONG, 0.0);
        // Step at 60 Hz (0.01667 s < 0.05 s): after one 20 Hz tick occurs, intermediate samples interpolate.
        let mut vals = Vec::new();
        for _ in 0..12 {
            vals.push(chain.step(1.0 / 60.0, 1.0));
        }
        assert!(vals.iter().all(|v| v.is_finite()));
        assert!(vals[11] > vals[5] && vals[5] > 0.0);
    }

    #[test]
    fn breathing_excitation_6s_period_and_mirrored_shoulders() {
        let mut ex = BreathingExcitation::new(0.0);
        assert!((ex.period_secs() - 6.0).abs() < f32::EPSILON);

        let s0 = ex.sample_at(0.0);
        let s3 = ex.sample_at(3.0);
        let s6 = ex.sample_at(6.0);
        assert!(s0.breath < 1e-5);
        assert!((s3.breath - 1.0).abs() < 1e-5);
        assert!(s6.breath < 1e-5);

        // Head tilt stays within ±3.0 degrees across a full 12 s (two breath cycles).
        let mut min_tilt = f32::INFINITY;
        let mut max_tilt = f32::NEG_INFINITY;
        for _ in 0..360 {
            let s = ex.step(1.0 / 30.0);
            assert!((0.0..=1.0).contains(&s.breath));
            assert!((-3.0..=3.0).contains(&s.head_tilt_deg));
            assert!((s.shoulders.0 + s.shoulders.1).abs() < 1e-6);
            min_tilt = min_tilt.min(s.head_tilt_deg);
            max_tilt = max_tilt.max(s.head_tilt_deg);
        }
        assert!(max_tilt > 1.5 && min_tilt < -1.5);

        assert_eq!(BreathingExcitation::mirrored_shoulder(0.25), (-0.25, 0.25));
        assert_eq!(BreathingExcitation::mirrored_shoulder(-0.1), (0.1, -0.1));
        assert_eq!(BreathingExcitation::mirrored_shoulder(f32::NAN), (0.0, 0.0));
    }

    #[test]
    fn ambient_wind_is_deterministic_subtle_and_seed_distinct() {
        let seed_izumi = wind_seed_from_ids("pilot_01_cafe_short", "izumi");
        let seed_hana = wind_seed_from_ids("pilot_01_cafe_short", "hana");
        let seed_other_ep = wind_seed_from_ids("pilot_02_station", "izumi");
        assert_ne!(seed_izumi, seed_hana);
        assert_ne!(seed_izumi, seed_other_ep);
        assert_eq!(
            seed_izumi,
            wind_seed_from_ids(" pilot_01_cafe_short ", "IZUMI")
        );

        let mut a = AmbientWind::for_character("pilot_01_cafe_short", "izumi");
        let mut b = AmbientWind::for_character("pilot_01_cafe_short", "izumi");
        let mut quiet_seen = false;
        let mut breeze_seen = false;
        for _ in 0..900 {
            let sa = a.step(1.0 / 30.0);
            let sb = b.step(1.0 / 30.0);
            assert_eq!(sa.bangs_deg.to_bits(), sb.bangs_deg.to_bits());
            assert_eq!(sa.ribbon_deg.to_bits(), sb.ribbon_deg.to_bits());
            assert_eq!(sa.collar_deg.to_bits(), sb.collar_deg.to_bits());
            assert_eq!(sa.gust_envelope.to_bits(), sb.gust_envelope.to_bits());
            assert!((-0.8..=0.8).contains(&sa.bangs_deg));
            assert!((-1.0..=1.0).contains(&sa.ribbon_deg));
            assert!((-0.4..=0.4).contains(&sa.collar_deg));
            assert!((0.0..=1.0).contains(&sa.gust_envelope));
            if sa.gust_envelope < 0.1 {
                quiet_seen = true;
            }
            if sa.gust_envelope > 0.5 && sa.bangs_deg.abs() > 0.08 {
                breeze_seen = true;
            }
        }
        assert!(quiet_seen, "indoor cafe wind should settle to calm");
        assert!(breeze_seen, "indoor cafe wind should occasionally sway");

        // Scale clamps to [0.0, 0.25] and handles NaN/Inf/neg dt safely.
        let clamped_high = AmbientWind::with_scale(seed_izumi, 1.5);
        assert!((clamped_high.scale() - AMBIENT_WIND_MAX_SCALE).abs() < f32::EPSILON);
        let mut safe_wind = AmbientWind::with_scale(seed_izumi, f32::NAN);
        assert!((safe_wind.scale() - AMBIENT_WIND_DEFAULT_SCALE).abs() < f32::EPSILON);
        let s_bad = safe_wind.step(f32::NAN);
        assert!(s_bad.bangs_deg.is_finite() && s_bad.ribbon_deg.is_finite());
        let s_neg = safe_wind.step(-1.0);
        assert!(s_neg.bangs_deg.is_finite() && s_neg.collar_deg.is_finite());
    }

    #[test]
    fn autonomous_acting_is_deterministic_bounded_and_nan_safe() {
        let seed = wind_seed_from_ids("pilot_01_cafe_short", "nagi");
        let mut a = AutonomousActing::new(seed);
        let mut b = AutonomousActing::new(seed);
        let mut yaw_range = (f32::INFINITY, f32::NEG_INFINITY);
        let mut roll_range = (f32::INFINITY, f32::NEG_INFINITY);
        for i in 0..300 {
            let breath = (0.5 - 0.5 * ((i as f32) * 0.04).cos()).clamp(0.0, 1.0);
            let sa = a.step(1.0 / 30.0, breath);
            let sb = b.step(1.0 / 30.0, breath);
            assert_eq!(sa.head_yaw_deg.to_bits(), sb.head_yaw_deg.to_bits());
            assert_eq!(sa.head_pitch_deg.to_bits(), sb.head_pitch_deg.to_bits());
            assert_eq!(sa.head_roll_deg.to_bits(), sb.head_roll_deg.to_bits());
            assert!((-10.0..=10.0).contains(&sa.head_yaw_deg));
            assert!((-6.0..=6.0).contains(&sa.head_pitch_deg));
            assert!((-5.0..=5.0).contains(&sa.head_roll_deg));
            assert!((-4.0..=4.0).contains(&sa.body_yaw_deg));
            assert!((-3.0..=3.0).contains(&sa.body_roll_deg));
            assert!((-0.25..=0.25).contains(&sa.brow_y));
            assert!((-0.35..=0.35).contains(&sa.arm_l));
            assert!((-0.35..=0.35).contains(&sa.arm_r));
            yaw_range.0 = yaw_range.0.min(sa.head_yaw_deg);
            yaw_range.1 = yaw_range.1.max(sa.head_yaw_deg);
            roll_range.0 = roll_range.0.min(sa.head_roll_deg);
            roll_range.1 = roll_range.1.max(sa.head_roll_deg);
        }
        assert!(yaw_range.1 - yaw_range.0 > 6.4);
        assert!(roll_range.1 - roll_range.0 > 3.2);

        let safe = a.step(f32::NAN, f32::INFINITY);
        assert!(safe.head_yaw_deg.is_finite() && safe.arm_l.is_finite());
    }

    #[test]
    fn listening_motion_tilt_and_nod_match_live2d_shapes_and_bounds() {
        assert_eq!(ListeningMotion::parse(Some("tilt")), ListeningMotion::Tilt);
        assert_eq!(
            ListeningMotion::parse(Some("CURIOUS")),
            ListeningMotion::Tilt
        );
        assert_eq!(ListeningMotion::parse(Some("nod")), ListeningMotion::Nod);
        assert_eq!(ListeningMotion::parse(Some("agree")), ListeningMotion::Nod);
        assert_eq!(ListeningMotion::parse(None), ListeningMotion::None);

        let seed = wind_seed_from_ids("pilot_01_cafe_short", "hana");
        let mut max_tilt_roll = 0.0_f32;
        let mut max_tilt_brow = 0.0_f32;
        let mut min_nod_pitch = 0.0_f32;
        let mut min_nod_eye = 1.0_f32;
        for i in 0..240 {
            let t = (i as f32) / 30.0;
            let tilt = ListeningMotion::Tilt.sample_at(t, seed);
            assert!((-11.0..=11.0).contains(&tilt.head_roll_deg));
            assert!((0.0..=0.25).contains(&tilt.brow_y));
            max_tilt_roll = max_tilt_roll.max(tilt.head_roll_deg.abs());
            max_tilt_brow = max_tilt_brow.max(tilt.brow_y);

            let nod = ListeningMotion::Nod.sample_at(t, seed);
            assert!((-13.0..=5.0).contains(&nod.head_pitch_deg));
            assert!((0.85..=1.0).contains(&nod.eye_open_scale));
            min_nod_pitch = min_nod_pitch.min(nod.head_pitch_deg);
            min_nod_eye = min_nod_eye.min(nod.eye_open_scale);

            let none = ListeningMotion::None.sample_at(t, seed);
            assert_eq!(none, ListeningMotionSample::default());
        }
        assert!(max_tilt_roll > 5.0, "tilt should visibly roll head");
        assert!(max_tilt_brow > 0.15, "tilt should lift brows gently");
        assert!(min_nod_pitch < -6.0, "nod should pitch head downward");
        assert!(min_nod_eye < 0.95, "nod should soften eyes on downbeat");
        assert_eq!(
            ListeningMotion::Tilt.sample_at(f32::NAN, seed),
            ListeningMotionSample::default()
        );
    }

    #[test]
    fn motion_scheduler_3s_cadence_single_nod_50pct_max_breeze_and_bounce() {
        let seed_nagi = wind_seed_from_ids("pilot_01_cafe_short", "nagi");
        let seed_izumi = wind_seed_from_ids("pilot_01_cafe_short", "izumi");
        assert_ne!(seed_nagi, seed_izumi);

        let sched = MotionScheduler::new(seed_nagi);
        // Check statistical distribution across 400 slots: Nod should be ~12.5% (half of 25%),
        // None ~12.5%, Tilt ~25%, Breeze ~25%, Bounce ~25%.
        let mut counts = [0_usize; 5];
        for slot in 0..400_u64 {
            match sched.slot_kind(slot) {
                RandomMotionKind::None => counts[0] += 1,
                RandomMotionKind::Nod => counts[1] += 1,
                RandomMotionKind::Tilt => counts[2] += 1,
                RandomMotionKind::Breeze => counts[3] += 1,
                RandomMotionKind::Bounce => counts[4] += 1,
            }
        }
        assert!(
            counts[0] > 20 && counts[1] > 20,
            "nod should be ~50% gated: {counts:?}"
        );
        assert!(
            counts[2] > 60 && counts[3] > 60 && counts[4] > 60,
            "all 4 motions active: {counts:?}"
        );

        // Determinism + peak verification across 120 seconds (40 slots).
        let mut a = MotionScheduler::new(seed_nagi);
        let mut b = MotionScheduler::new(seed_nagi);
        let mut max_breeze_hair = 0.0_f32;
        let mut max_bounce_pitch = 0.0_f32;
        let mut max_tilt_roll = 0.0_f32;
        let mut min_nod_pitch = 0.0_f32;
        for _ in 0..3600 {
            let sa = a.step(1.0 / 30.0);
            let sb = b.step(1.0 / 30.0);
            assert_eq!(sa.head_pitch_deg.to_bits(), sb.head_pitch_deg.to_bits());
            assert_eq!(sa.hair_back_wind.to_bits(), sb.hair_back_wind.to_bits());
            assert!((-1.0..=1.0).contains(&sa.hair_front_wind));
            assert!((-1.0..=1.0).contains(&sa.hair_back_wind));
            assert!((-1.0..=1.0).contains(&sa.hair_side_wind));
            match sa.active_kind {
                RandomMotionKind::Breeze => {
                    max_breeze_hair = max_breeze_hair.max(sa.hair_back_wind.abs());
                }
                RandomMotionKind::Bounce => {
                    max_bounce_pitch = max_bounce_pitch.max(sa.head_pitch_deg.abs());
                }
                RandomMotionKind::Tilt => {
                    max_tilt_roll = max_tilt_roll.max(sa.head_roll_deg.abs());
                }
                RandomMotionKind::Nod => {
                    min_nod_pitch = min_nod_pitch.min(sa.head_pitch_deg);
                }
                RandomMotionKind::None => {}
            }
        }
        assert!(
            max_breeze_hair >= 0.99,
            "max breeze must reach full ±1.0 hair drive, got {max_breeze_hair}"
        );
        assert!(max_bounce_pitch > 3.2, "bounce must animate head pitch");
        assert!(max_tilt_roll > 4.0, "tilt must animate head roll");
        assert!(min_nod_pitch < -8.0, "nod must dip head downward");

        // Verify a single Nod slot has strictly 1 downward minimum (never double-nods).
        let nod_slot = (0..100_u64)
            .find(|&s| sched.slot_kind(s) == RandomMotionKind::Nod)
            .unwrap_or(0);
        assert_eq!(sched.slot_kind(nod_slot), RandomMotionKind::Nod);
        let slot_start =
            (nod_slot as f32) * MOTION_SCHEDULER_INTERVAL_SECS - sched.phase_offset_secs;
        let samples: Vec<f32> = (0..30)
            .map(|i| {
                sched
                    .sample_at((slot_start + (i as f32) / 30.0).max(0.0))
                    .head_pitch_deg
            })
            .collect();
        let valleys = samples
            .windows(3)
            .filter(|w| w[1] < w[0] && w[1] < w[2] && w[1] < -2.0)
            .count();
        assert_eq!(
            valleys, 1,
            "single nod must have exactly 1 dip, got {valleys}"
        );

        // NaN / negative time safety.
        assert_eq!(sched.sample_at(f32::NAN), MotionSchedulerSample::default());
        assert_eq!(sched.sample_at(-5.0), MotionSchedulerSample::default());
    }
}
