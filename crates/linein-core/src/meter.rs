use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

/// Thread-safe level meter with atomic float storage
#[derive(Debug, Default)]
pub struct LevelMeter {
    peak_l: AtomicU32,
    peak_r: AtomicU32,
    rms_l: AtomicU32,
    rms_r: AtomicU32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MeterLevels {
    pub peak_l: f32,
    pub peak_r: f32,
    pub rms_l: f32,
    pub rms_r: f32,
}

impl LevelMeter {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Process a block of interleaved stereo f32 samples
    pub fn process_interleaved_stereo(&self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }

        let mut max_l = 0.0f32;
        let mut max_r = 0.0f32;
        let mut sum_sq_l = 0.0f32;
        let mut sum_sq_r = 0.0f32;
        let num_frames = samples.len() / 2;

        for chunk in samples.chunks_exact(2) {
            let l = chunk[0].abs();
            let r = chunk[1].abs();
            if l > max_l {
                max_l = l;
            }
            if r > max_r {
                max_r = r;
            }
            sum_sq_l += l * l;
            sum_sq_r += r * r;
        }

        let rms_l = if num_frames > 0 { (sum_sq_l / num_frames as f32).sqrt() } else { 0.0 };
        let rms_r = if num_frames > 0 { (sum_sq_r / num_frames as f32).sqrt() } else { 0.0 };

        // Decay old peak smoothly
        let prev_peak_l = f32::from_bits(self.peak_l.load(Ordering::Relaxed));
        let prev_peak_r = f32::from_bits(self.peak_r.load(Ordering::Relaxed));
        let decay = 0.88f32;

        let cur_peak_l = max_l.max(prev_peak_l * decay);
        let cur_peak_r = max_r.max(prev_peak_r * decay);

        self.peak_l.store(cur_peak_l.to_bits(), Ordering::Relaxed);
        self.peak_r.store(cur_peak_r.to_bits(), Ordering::Relaxed);
        self.rms_l.store(rms_l.to_bits(), Ordering::Relaxed);
        self.rms_r.store(rms_r.to_bits(), Ordering::Relaxed);
    }

    /// Get current meter levels
    pub fn get_levels(&self) -> MeterLevels {
        MeterLevels {
            peak_l: f32::from_bits(self.peak_l.load(Ordering::Relaxed)),
            peak_r: f32::from_bits(self.peak_r.load(Ordering::Relaxed)),
            rms_l: f32::from_bits(self.rms_l.load(Ordering::Relaxed)),
            rms_r: f32::from_bits(self.rms_r.load(Ordering::Relaxed)),
        }
    }

    /// Reset meters
    pub fn reset(&self) {
        let zero_bits = 0.0f32.to_bits();
        self.peak_l.store(zero_bits, Ordering::Relaxed);
        self.peak_r.store(zero_bits, Ordering::Relaxed);
        self.rms_l.store(zero_bits, Ordering::Relaxed);
        self.rms_r.store(zero_bits, Ordering::Relaxed);
    }
}
