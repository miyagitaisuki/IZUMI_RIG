use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

/// Default Barge-In audio fade-out duration (`4.0 ms`, within `3-5 ms`).
pub const DEFAULT_BARGE_IN_FADE_MS: f32 = 4.0;
/// Minimum supported Barge-In fade-out duration (`3.0 ms`).
pub const MIN_BARGE_IN_FADE_MS: f32 = 3.0;
/// Maximum supported Barge-In fade-out duration (`5.0 ms`).
pub const MAX_BARGE_IN_FADE_MS: f32 = 5.0;

/// Lock-free atomic RMS + underrun/drop counters shared between audio thread and 30 Hz task.
#[derive(Debug, Clone)]
pub struct LockFreeAudioTelemetry {
    rms_bits: Arc<AtomicU32>,
    barge_in_epoch: Arc<AtomicU64>,
    ipc_barge_in_pending: Arc<AtomicBool>,
    underrun_count: Arc<AtomicU64>,
    dropped_samples: Arc<AtomicU64>,
}

impl Default for LockFreeAudioTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

impl LockFreeAudioTelemetry {
    pub fn new() -> Self {
        Self {
            rms_bits: Arc::new(AtomicU32::new(0.0_f32.to_bits())),
            barge_in_epoch: Arc::new(AtomicU64::new(0)),
            ipc_barge_in_pending: Arc::new(AtomicBool::new(false)),
            underrun_count: Arc::new(AtomicU64::new(0)),
            dropped_samples: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn store_rms(&self, rms: f32) {
        let safe = if rms.is_finite() {
            rms.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.rms_bits.store(safe.to_bits(), Ordering::Release);
    }

    pub fn load_rms(&self) -> f32 {
        f32::from_bits(self.rms_bits.load(Ordering::Acquire))
    }

    /// Signals Barge-In to both the audio thread (monotonic epoch) and the 30 Hz IPC task.
    pub fn request_barge_in(&self) {
        self.rms_bits.store(0.0_f32.to_bits(), Ordering::Release);
        self.barge_in_epoch.fetch_add(1, Ordering::AcqRel);
        self.ipc_barge_in_pending.store(true, Ordering::Release);
    }

    /// Returns the monotonic Barge-In epoch observed by the audio thread.
    pub fn barge_in_epoch(&self) -> u64 {
        self.barge_in_epoch.load(Ordering::Acquire)
    }

    /// Consumes the pending IPC Barge-In flag without disturbing the audio-thread epoch.
    pub fn take_ipc_barge_in(&self) -> bool {
        self.ipc_barge_in_pending.swap(false, Ordering::AcqRel)
    }

    pub fn record_underrun(&self) {
        self.underrun_count.fetch_add(1, Ordering::Relaxed);
    }

    pub fn underrun_count(&self) -> u64 {
        self.underrun_count.load(Ordering::Acquire)
    }

    pub fn record_dropped_sample(&self) {
        self.dropped_samples.fetch_add(1, Ordering::Relaxed);
    }

    pub fn dropped_samples(&self) -> u64 {
        self.dropped_samples.load(Ordering::Acquire)
    }
}

/// Non-blocking audio-thread producer feeding `rtrb` and lock-free `AtomicU32` (`EC-10`).
pub struct AudioTapProducer {
    ring: Producer<f32>,
    telemetry: LockFreeAudioTelemetry,
    sample_rate: u32,
    rms_alpha: f32,
    rms_sq_ema: f32,
    seen_barge_in_epoch: u64,
    fade_samples_total: u32,
    fade_samples_remaining: u32,
    fade_active: bool,
    muted_until_reset: bool,
}

impl AudioTapProducer {
    /// Processes one sample from `rodio::Source::next()` without blocking or locking.
    pub fn process_sample(&mut self, sample: f32) -> f32 {
        let clean = if sample.is_finite() {
            sample.clamp(-1.0, 1.0)
        } else {
            0.0
        };

        let current_epoch = self.telemetry.barge_in_epoch();
        if current_epoch != self.seen_barge_in_epoch {
            self.seen_barge_in_epoch = current_epoch;
            self.start_fade_out(DEFAULT_BARGE_IN_FADE_MS);
        }

        let output = if self.fade_active {
            if self.fade_samples_remaining == 0 {
                self.fade_active = false;
                self.muted_until_reset = true;
                self.rms_sq_ema = 0.0;
                self.telemetry.store_rms(0.0);
                0.0
            } else {
                let gain =
                    (self.fade_samples_remaining as f32) / (self.fade_samples_total.max(1) as f32);
                self.fade_samples_remaining -= 1;
                if self.fade_samples_remaining == 0 {
                    self.fade_active = false;
                    self.muted_until_reset = true;
                }
                clean * gain
            }
        } else if self.muted_until_reset {
            0.0
        } else {
            clean
        };

        // Never block the rodio audio thread when rtrb is full (EC-10).
        if self.ring.push(output).is_err() {
            self.telemetry.record_dropped_sample();
        }
        if !self.fade_active && !self.muted_until_reset {
            self.rms_sq_ema =
                self.rms_sq_ema * (1.0 - self.rms_alpha) + (output * output) * self.rms_alpha;
            self.telemetry.store_rms(self.rms_sq_ema.sqrt());
        } else if self.muted_until_reset {
            self.rms_sq_ema = 0.0;
            self.telemetry.store_rms(0.0);
        }
        output
    }

    /// Starts a `3-5 ms` linear fade-out on the audio thread (idempotent once active/muted).
    pub fn start_fade_out(&mut self, fade_ms: f32) {
        if self.fade_active || self.muted_until_reset {
            return;
        }
        let clamped_ms = fade_ms.clamp(MIN_BARGE_IN_FADE_MS, MAX_BARGE_IN_FADE_MS);
        let samples = (((self.sample_rate.max(1) as f32) * clamped_ms) / 1000.0).round() as u32;
        self.fade_samples_total = samples.max(1);
        self.fade_samples_remaining = self.fade_samples_total;
        self.fade_active = true;
        self.rms_sq_ema = 0.0;
        self.telemetry.store_rms(0.0);
    }

    /// Resets fade/mute state for a new utterance and zeroes RMS on EOF.
    pub fn on_eof(&mut self) {
        self.fade_active = false;
        self.muted_until_reset = false;
        self.fade_samples_remaining = 0;
        self.rms_sq_ema = 0.0;
        self.seen_barge_in_epoch = self.telemetry.barge_in_epoch();
        self.telemetry.store_rms(0.0);
    }
}

/// Consumer side drained by the 30 Hz UI/IPC task.
pub struct AudioTapConsumer {
    ring: Consumer<f32>,
    telemetry: LockFreeAudioTelemetry,
    scratch: Vec<f32>,
}

impl AudioTapConsumer {
    /// Drains all queued samples non-blocking and keeps at most `max_window_samples` newest.
    pub fn drain_latest_window(&mut self, max_window_samples: usize) -> &[f32] {
        self.scratch.clear();
        let avail = self.ring.slots();
        if avail > 0 {
            if let Ok(chunk) = self.ring.read_chunk(avail) {
                let (first, second) = chunk.as_slices();
                self.scratch.extend_from_slice(first);
                self.scratch.extend_from_slice(second);
                chunk.commit_all();
            }
        }
        let cap = max_window_samples.max(1);
        if self.scratch.len() > cap {
            let excess = self.scratch.len() - cap;
            self.scratch.drain(0..excess);
        }
        &self.scratch
    }

    pub fn telemetry(&self) -> &LockFreeAudioTelemetry {
        &self.telemetry
    }
}

/// Creates a lock-free SPSC audio tap pair with bounded `rtrb` capacity (`EC-10`).
pub fn create_audio_tap_pair(
    sample_rate: u32,
    ring_capacity: usize,
) -> (AudioTapProducer, AudioTapConsumer, LockFreeAudioTelemetry) {
    let sr = sample_rate.max(1);
    let (tx, rx) = RingBuffer::<f32>::new(ring_capacity.max(1));
    let telemetry = LockFreeAudioTelemetry::new();
    // ~10 ms EMA window for lock-free RMS smoothing.
    let rms_alpha = (1.0 / ((sr as f32) * 0.01)).clamp(0.001, 1.0);
    let producer = AudioTapProducer {
        ring: tx,
        telemetry: telemetry.clone(),
        sample_rate: sr,
        rms_alpha,
        rms_sq_ema: 0.0,
        seen_barge_in_epoch: 0,
        fade_samples_total: 1,
        fade_samples_remaining: 0,
        fade_active: false,
        muted_until_reset: false,
    };
    let consumer = AudioTapConsumer {
        ring: rx,
        telemetry: telemetry.clone(),
        scratch: Vec::with_capacity(ring_capacity.max(1)),
    };
    (producer, consumer, telemetry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ec10_full_ringbuffer_never_blocks_and_tracks_drops() {
        let (mut tx, mut rx, tel) = create_audio_tap_pair(24_000, 4);
        for i in 0..10 {
            let _ = tx.process_sample(0.1 * ((i + 1) as f32));
        }
        assert_eq!(tel.dropped_samples(), 6);
        assert_eq!(tel.underrun_count(), 0);
        let latest = rx.drain_latest_window(4);
        assert_eq!(latest.len(), 4);
    }

    #[test]
    fn rt06_barge_in_fades_out_within_3_to_5ms_and_recovers_after_eof() {
        let sr = 24_000;
        let (mut tx, _rx, tel) = create_audio_tap_pair(sr, 512);
        let mut pre = 0.0_f32;
        for _ in 0..240 {
            pre = tx.process_sample(0.5);
        }
        assert!((pre - 0.5).abs() < 1e-6);
        assert!(tel.load_rms() > 0.25);

        tel.request_barge_in();
        assert!(tel.load_rms().abs() < f32::EPSILON);

        // 4 ms at 24 kHz = 96 samples; after 120 samples output must be exact 0.0.
        let mut last = 1.0_f32;
        for _ in 0..120 {
            last = tx.process_sample(0.5);
        }
        assert!(last.abs() < f32::EPSILON);
        assert!(tel.load_rms().abs() < f32::EPSILON);

        // Duplicate request_barge_in() while muted must not un-mute.
        tel.request_barge_in();
        assert!(tx.process_sample(0.5).abs() < f32::EPSILON);

        // New utterance after on_eof() must resume normally without staying muted.
        tx.on_eof();
        let resumed = tx.process_sample(0.5);
        assert!((resumed - 0.5).abs() < 1e-6);
    }
}
