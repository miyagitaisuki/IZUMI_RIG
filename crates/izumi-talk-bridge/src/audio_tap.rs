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
    utterance_epoch: Arc<AtomicU64>,
    playing: Arc<AtomicBool>,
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
            utterance_epoch: Arc::new(AtomicU64::new(0)),
            playing: Arc::new(AtomicBool::new(false)),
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

    /// Announces a new utterance. Lifts the post-Barge-In mute on the audio thread without
    /// requiring the previous source to reach EOF, and supersedes any not-yet-applied Barge-In.
    pub fn begin_utterance(&self) {
        self.utterance_epoch.fetch_add(1, Ordering::AcqRel);
    }

    fn utterance_epoch(&self) -> u64 {
        self.utterance_epoch.load(Ordering::Acquire)
    }

    fn set_playing(&self, playing: bool) {
        self.playing.store(playing, Ordering::Release);
    }

    /// `true` while the audio thread is producing samples for an utterance (between the first
    /// sample and `on_eof`). Used to tell an underrun from ordinary silence.
    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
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
    seen_utterance_epoch: u64,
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

        self.telemetry.set_playing(true);

        let utterance = self.telemetry.utterance_epoch();
        if utterance != self.seen_utterance_epoch {
            self.seen_utterance_epoch = utterance;
            self.reset_for_new_utterance();
        }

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
        self.reset_for_new_utterance();
        self.telemetry.set_playing(false);
    }

    fn reset_for_new_utterance(&mut self) {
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
        if avail == 0 && self.telemetry.is_playing() {
            // The audio thread is mid-utterance but delivered nothing since the last tick.
            self.telemetry.record_underrun();
        }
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

    /// Drops everything queued (used on Barge-In). Never counts as an underrun.
    pub fn discard_pending(&mut self) {
        let avail = self.ring.slots();
        if avail > 0 {
            if let Ok(chunk) = self.ring.read_chunk(avail) {
                chunk.commit_all();
            }
        }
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
        seen_utterance_epoch: 0,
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

    #[test]
    fn begin_utterance_unmutes_after_barge_in_without_eof() {
        let (mut tx, _rx, tel) = create_audio_tap_pair(24_000, 512);
        for _ in 0..10 {
            tx.process_sample(0.5);
        }
        tel.request_barge_in();
        let mut last = 1.0_f32;
        for _ in 0..120 {
            last = tx.process_sample(0.5);
        }
        assert!(last.abs() < f32::EPSILON, "muted after barge-in");

        tel.begin_utterance();
        let resumed = tx.process_sample(0.5);
        assert!(
            (resumed - 0.5).abs() < 1e-6,
            "new utterance must be audible"
        );
        // A Barge-In requested *before* begin_utterance must not mute the new utterance.
        tel.request_barge_in();
        tel.begin_utterance();
        assert!((tx.process_sample(0.5) - 0.5).abs() < 1e-6);
        // A Barge-In after it still works.
        tel.request_barge_in();
        let mut end = 1.0_f32;
        for _ in 0..120 {
            end = tx.process_sample(0.5);
        }
        assert!(end.abs() < f32::EPSILON);
    }

    #[test]
    fn underrun_counts_only_when_playing_and_ring_is_empty() {
        let (mut tx, mut rx, tel) = create_audio_tap_pair(24_000, 64);
        // Idle: empty ring is silence, not an underrun.
        let _ = rx.drain_latest_window(8);
        assert_eq!(tel.underrun_count(), 0);

        tx.process_sample(0.1);
        assert_eq!(rx.drain_latest_window(8).len(), 1);
        assert_eq!(tel.underrun_count(), 0);
        // Mid-utterance, producer delivered nothing since last drain -> underrun.
        let _ = rx.drain_latest_window(8);
        assert_eq!(tel.underrun_count(), 1);

        tx.on_eof();
        let _ = rx.drain_latest_window(8);
        assert_eq!(tel.underrun_count(), 1);
    }
}
