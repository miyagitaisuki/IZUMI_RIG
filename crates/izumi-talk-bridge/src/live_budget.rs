use izumi_avatar_core::error::AvatarError;

/// Maximum `.p2lrt` models loaded concurrently in `IZUMI_TALK_RUST`.
pub const MAX_ACTIVE_MODELS: usize = 1;
/// Maximum live texture atlas dimension in pixels (`2048px`).
pub const MAX_LIVE_ATLAS_PX: u32 = 2048;
/// Maximum working-set growth from cycle 2 to cycle 10 in `RT-08` (`< 50 MB`).
pub const MAX_CYCLE_GROWTH_BYTES: u64 = 50 * 1024 * 1024;
/// Maximum total system RAM allowed during `RT-08` (`28.0 GB` = `28,672 MB` on a 32 GB RAM host).
pub const MAX_SYSTEM_RAM_MB: u64 = 28_672;

/// Enforces single-active-model unload-before-load and `<= 2048px` atlas (`RT-08`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LiveModelSlot {
    active_model_id: Option<String>,
    active_atlas_px: u32,
}

impl LiveModelSlot {
    pub fn active_model_id(&self) -> Option<&str> {
        self.active_model_id.as_deref()
    }

    pub fn unload(&mut self) {
        self.active_model_id = None;
        self.active_atlas_px = 0;
    }

    /// Loads a model only after any previous model is unloaded and atlas `<= 2048px`.
    pub fn load(&mut self, model_id: &str, atlas_px: u32) -> Result<(), AvatarError> {
        if model_id.is_empty() {
            return Err(AvatarError::Backend(
                "model_id must not be empty".to_owned(),
            ));
        }
        if atlas_px == 0 || atlas_px > MAX_LIVE_ATLAS_PX {
            return Err(AvatarError::Backend(format!(
                "live atlas {atlas_px}px exceeds {MAX_LIVE_ATLAS_PX}px limit"
            )));
        }
        if let Some(current) = &self.active_model_id {
            return Err(AvatarError::Backend(format!(
                "must unload `{current}` before loading `{model_id}` (max {MAX_ACTIVE_MODELS})"
            )));
        }
        self.active_model_id = Some(model_id.to_owned());
        self.active_atlas_px = atlas_px;
        Ok(())
    }

    /// Unloads current model first, then loads the next character.
    pub fn switch(&mut self, model_id: &str, atlas_px: u32) -> Result<(), AvatarError> {
        self.unload();
        self.load(model_id, atlas_px)
    }
}

/// WebView2 WebGL2 context recovery state machine (`EC-11`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum WebGlContextState {
    #[default]
    Active,
    LostPaused,
}

/// Tracks active model and pauses/reloads cleanly on `webglcontextlost`/`webglcontextrestored`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct WebGlContextGuard {
    state: WebGlContextState,
    slot: LiveModelSlot,
}

impl WebGlContextGuard {
    pub fn state(&self) -> WebGlContextState {
        self.state
    }

    pub fn is_render_paused(&self) -> bool {
        self.state == WebGlContextState::LostPaused
    }

    pub fn slot_mut(&mut self) -> &mut LiveModelSlot {
        &mut self.slot
    }

    pub fn on_context_lost(&mut self) {
        self.state = WebGlContextState::LostPaused;
    }

    /// Resumes rendering and returns the model ID that must be reloaded into WebGL2.
    pub fn on_context_restored(&mut self) -> Option<String> {
        self.state = WebGlContextState::Active;
        self.slot.active_model_id().map(str::to_owned)
    }
}

/// Validates `RT-08` 10-cycle RAM measurements (`growth < 50 MB`, `total <= 28.0 GB`).
pub fn verify_rt08_ram_budget(
    cycle_working_set_bytes: &[u64],
    total_system_ram_mb: u64,
) -> Result<(), AvatarError> {
    if cycle_working_set_bytes.len() < 10 {
        return Err(AvatarError::Backend(
            "RT-08 requires at least 10 character-switch cycles".to_owned(),
        ));
    }
    if total_system_ram_mb > MAX_SYSTEM_RAM_MB {
        return Err(AvatarError::Backend(format!(
            "system RAM {total_system_ram_mb} MB exceeds {MAX_SYSTEM_RAM_MB} MB budget"
        )));
    }
    let cycle2 = cycle_working_set_bytes[1];
    let peak_after_cycle2 = cycle_working_set_bytes[2..]
        .iter()
        .copied()
        .max()
        .unwrap_or(cycle2);
    let growth = peak_after_cycle2.saturating_sub(cycle2);
    if growth >= MAX_CYCLE_GROWTH_BYTES {
        return Err(AvatarError::Backend(format!(
            "working set grew {growth} bytes after cycle 2 (>= 50 MB)"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rt08_single_model_unload_before_load_and_ram_budget() {
        assert_eq!(MAX_ACTIVE_MODELS, 1);
        assert_eq!(MAX_CYCLE_GROWTH_BYTES, 50 * 1024 * 1024);

        let mut slot = LiveModelSlot::default();
        assert!(slot.load("izumi", 2049).is_err());
        assert!(slot.load("izumi", 4096).is_err());
        slot.load("izumi", 2048).expect("load izumi");
        assert!(slot.load("hana", 2048).is_err());
        slot.switch("hana", 2048).expect("unload+load hana");
        slot.switch("fumi", 1024).expect("unload+load fumi");
        assert_eq!(slot.active_model_id(), Some("fumi"));

        let cycles = [
            400_000_000,
            420_000_000,
            422_000_000,
            421_000_000,
            425_000_000,
            424_000_000,
            426_000_000,
            425_000_000,
            428_000_000,
            430_000_000,
        ];
        verify_rt08_ram_budget(&cycles, 28_672).expect("within RT-08 budget");
        assert!(verify_rt08_ram_budget(&cycles, 28_673).is_err());
        assert!(verify_rt08_ram_budget(&cycles[..9], 28_672).is_err());

        let mut mid_spike = cycles;
        mid_spike[5] = 420_000_000 + MAX_CYCLE_GROWTH_BYTES;
        assert!(verify_rt08_ram_budget(&mid_spike, 28_672).is_err());
    }

    #[test]
    fn ec11_webgl_context_lost_pauses_and_restores_active_model() {
        let mut guard = WebGlContextGuard::default();
        guard
            .slot_mut()
            .load("izumi", 2048)
            .expect("load active model");
        assert!(!guard.is_render_paused());

        guard.on_context_lost();
        assert!(guard.is_render_paused());

        let reload_id = guard.on_context_restored();
        assert!(!guard.is_render_paused());
        assert_eq!(reload_id.as_deref(), Some("izumi"));
    }
}
