use parking_lot::Mutex;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const DISPLAY_HISTORY: Duration = Duration::from_millis(180);
const SIGNAL_TIMEOUT: Duration = Duration::from_millis(250);

#[derive(Debug, Default)]
pub struct LevelMeter {
    readings: Mutex<Readings>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MeterLevels {
    pub peak_l: f32,
    pub peak_r: f32,
    pub rms_l: f32,
    pub rms_r: f32,
}

#[derive(Debug, Default, Clone, Copy)]
struct Block {
    peak: [f32; 2],
    power: [f64; 2],
    frames: u64,
}

impl Block {
    fn push(&mut self, frame: [f32; 2]) {
        for (channel, sample) in frame.into_iter().enumerate() {
            if sample.is_finite() {
                self.peak[channel] = self.peak[channel].max(sample.abs());
                let sample = f64::from(sample);
                self.power[channel] += sample * sample;
            }
        }
        self.frames += 1;
    }

    fn append(&mut self, block: Self) {
        for channel in 0..2 {
            self.peak[channel] = self.peak[channel].max(block.peak[channel]);
            self.power[channel] += block.power[channel];
        }
        self.frames += block.frames;
    }

    fn levels(self) -> MeterLevels {
        let frames = self.frames.max(1) as f64;
        MeterLevels {
            peak_l: self.peak[0],
            peak_r: self.peak[1],
            rms_l: (self.power[0] / frames).sqrt() as f32,
            rms_r: (self.power[1] / frames).sqrt() as f32,
        }
    }
}

#[derive(Debug, Default)]
struct Window {
    start: Option<Instant>,
    block: Block,
}

impl Window {
    fn add(&mut self, block: Block, now: Instant) {
        if self
            .start
            .is_none_or(|start| now.saturating_duration_since(start) >= DISPLAY_HISTORY)
        {
            self.start = Some(now);
            self.block = block;
        } else {
            self.block.append(block);
        }
    }
}

#[derive(Debug, Default)]
struct Readings {
    latest: Block,
    updated: Option<Instant>,
    pending: Window,
    generation: u32,
}

impl Readings {
    fn publish(&mut self, latest: Block, pending: Block, now: Instant) {
        self.latest = latest;
        self.updated = Some(now);
        self.pending.add(pending, now);
    }

    fn take(&mut self, now: Instant) -> MeterLevels {
        let pending = std::mem::take(&mut self.pending);
        if self
            .updated
            .is_none_or(|updated| now.saturating_duration_since(updated) >= SIGNAL_TIMEOUT)
        {
            MeterLevels::default()
        } else if pending
            .start
            .is_some_and(|start| now.saturating_duration_since(start) < DISPLAY_HISTORY)
        {
            pending.block.levels()
        } else {
            self.latest.levels()
        }
    }
}

#[derive(Default)]
pub(crate) struct MeterWriter {
    pending: Window,
}

impl MeterWriter {
    pub(crate) fn process_frames(
        &mut self,
        meter: &LevelMeter,
        frames: impl Iterator<Item = [f32; 2]>,
    ) {
        self.publish(meter, measure(frames));
    }

    pub(crate) fn process_silence(&mut self, meter: &LevelMeter, frames: usize) {
        self.publish(
            meter,
            Block {
                frames: frames as u64,
                ..Block::default()
            },
        );
    }

    fn publish(&mut self, meter: &LevelMeter, block: Block) {
        if block.frames == 0 {
            return;
        }
        let now = Instant::now();
        self.pending.add(block, now);
        if let Some(mut readings) = meter.readings.try_lock() {
            readings.publish(block, std::mem::take(&mut self.pending).block, now);
        }
    }
}

fn measure(frames: impl Iterator<Item = [f32; 2]>) -> Block {
    let mut block = Block::default();
    for frame in frames {
        block.push(frame);
    }
    block
}

impl LevelMeter {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn process_interleaved_stereo(&self, samples: &[f32]) {
        let block = measure(samples.as_chunks::<2>().0.iter().copied());
        if block.frames > 0 {
            let mut readings = self.readings.lock();
            readings.publish(block, block, Instant::now());
        }
    }

    pub fn get_levels(&self) -> MeterLevels {
        self.readings.lock().latest.levels()
    }

    pub fn take_display_levels(&self) -> MeterLevels {
        self.take_display_reading(Instant::now()).0
    }

    pub fn take_display_reading(&self, now: Instant) -> (MeterLevels, u32) {
        let (levels, generation, _) = self.take_display_sample(now);
        (levels, generation)
    }

    pub fn take_display_sample(&self, now: Instant) -> (MeterLevels, u32, Option<Instant>) {
        let mut readings = self.readings.lock();
        (readings.take(now), readings.generation, readings.updated)
    }

    pub fn reset_count(&self) -> u32 {
        self.readings.lock().generation
    }

    pub fn reset(&self) {
        let mut readings = self.readings.lock();
        *readings = Readings {
            generation: readings.generation.wrapping_add(1),
            ..Readings::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_window_weights_frames_and_retains_each_channel_transient() {
        let meter = LevelMeter::default();
        meter.process_interleaved_stereo(&[1.0, 0.25]);
        meter.process_interleaved_stereo(&[0.1, 0.5].repeat(100));
        let display = meter.take_display_levels();
        assert_eq!((display.peak_l, display.peak_r), (1.0, 0.5));
        assert!((display.rms_l - (2.0_f32 / 101.0).sqrt()).abs() < 1e-6);
        assert!((display.rms_r - (25.0625_f32 / 101.0).sqrt()).abs() < 1e-6);
        assert_eq!(meter.take_display_levels().peak_l, 0.1);
        meter.process_interleaved_stereo(&[1.0, 1.0]);
        meter.reset();
        assert_eq!(meter.reset_count(), 1);
        assert_eq!(meter.take_display_levels().peak_l, 0.0);
    }

    #[test]
    fn callback_carries_a_contended_block_into_the_next_publication() {
        let meter = LevelMeter::default();
        let mut writer = MeterWriter::default();
        let busy = meter.readings.lock();
        writer.process_frames(&meter, [[0.75, f32::NAN]].into_iter());
        drop(busy);
        writer.process_frames(&meter, [[0.25, -0.5]].into_iter());
        let levels = meter.take_display_levels();
        assert_eq!((levels.peak_l, levels.peak_r), (0.75, 0.5));
        assert!((levels.rms_l - 0.3125_f32.sqrt()).abs() < 1e-6);
        assert!((levels.rms_r - 0.125_f32.sqrt()).abs() < 1e-6);
    }

    #[test]
    fn suspended_reader_ignores_old_peaks_and_stalled_signal_expires() {
        let meter = LevelMeter::default();
        let start = Instant::now();
        let transient = measure([[1.0, 0.5]].into_iter());
        let steady = measure([[0.125, 0.25]].into_iter());
        meter.readings.lock().publish(transient, transient, start);
        let last = start + DISPLAY_HISTORY / 2;
        meter.readings.lock().publish(steady, steady, last);
        let (level, _) = meter.take_display_reading(start + DISPLAY_HISTORY);
        assert_eq!((level.peak_l, level.rms_r), (0.125, 0.25));
        assert_eq!(
            meter.take_display_reading(last + SIGNAL_TIMEOUT).0.peak_l,
            0.0
        );
    }
}
