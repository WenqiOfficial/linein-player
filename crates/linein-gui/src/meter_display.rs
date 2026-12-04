use linein_core::meter::LevelMeter;
use std::time::{Duration, Instant};

pub const INTERVAL: Duration = Duration::from_millis(30);
pub const FLOOR_DB: f32 = -48.0;
pub const SEGMENTS: usize = 32;
pub const STEP_DB: f32 = 1.5;
const RESUME_GAP: Duration = Duration::from_millis(240);
const PEAK_HOLD: Duration = Duration::from_millis(150);
const FULL_SCALE_HOLD: Duration = Duration::from_millis(350);
const FALL_DB_PER_SECOND: f32 = 70.0;
const FLOW_HOLD: Duration = Duration::from_secs(2);
const FLOW_START_DB: f32 = -48.0;
const FLOW_STOP_DB: f32 = -52.0;

pub type MeterView = [ChannelView; 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelView {
    pub filled: usize,
    pub peak: Option<usize>,
    pub clipping: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlowView {
    pub level: usize,
    pub moving: bool,
}

#[derive(Clone, Copy, Default)]
struct FlowDisplay {
    level: usize,
    above_threshold: bool,
    last_signal: Option<Instant>,
}

impl FlowDisplay {
    fn update(&mut self, rms: f32, observed_at: Option<Instant>) {
        let db = 20.0 * rms.log10();
        self.level = segment_count(db.clamp(FLOOR_DB, 0.0));
        let threshold = if self.above_threshold {
            FLOW_STOP_DB
        } else {
            FLOW_START_DB
        };
        self.above_threshold = db > threshold;
        if self.above_threshold {
            self.last_signal = observed_at.or(self.last_signal);
        }
    }

    fn view(self, now: Instant) -> FlowView {
        FlowView {
            level: self.level,
            moving: self.last_signal.is_some_and(|last| now - last < FLOW_HOLD),
        }
    }
}

#[derive(Clone, Copy)]
struct ChannelDisplay {
    rms_db: f32,
    held_db: f32,
    hold_until: Instant,
    full_scale_until: Instant,
}

impl ChannelDisplay {
    fn new(rms: f32, peak: f32, now: Instant) -> Self {
        let rms_db = level_db(rms);
        Self {
            rms_db,
            held_db: cell_db(segment_count(rms_db)),
            hold_until: now + PEAK_HOLD,
            full_scale_until: if peak >= 1.0 {
                now + FULL_SCALE_HOLD
            } else {
                now
            },
        }
    }

    fn update(&mut self, rms: f32, peak: f32, previous: Instant, now: Instant) {
        let elapsed = now.duration_since(previous).as_secs_f32();
        self.rms_db = (self.rms_db - elapsed * FALL_DB_PER_SECOND).max(level_db(rms));
        if peak >= 1.0 {
            self.full_scale_until = now + FULL_SCALE_HOLD;
        }

        let top_db = cell_db(segment_count(self.rms_db));
        if top_db >= self.held_db {
            self.held_db = top_db;
            self.hold_until = now + PEAK_HOLD;
        } else {
            let fall_time = now.saturating_duration_since(previous.max(self.hold_until));
            self.held_db =
                (self.held_db - fall_time.as_secs_f32() * FALL_DB_PER_SECOND).max(top_db);
        }
    }

    fn view(self, now: Instant) -> ChannelView {
        ChannelView {
            filled: segment_count(self.rms_db),
            peak: segment_count(self.held_db).checked_sub(1),
            clipping: now < self.full_scale_until,
        }
    }
}

#[derive(Clone, Copy)]
pub struct MeterDisplay {
    channels: [ChannelDisplay; 2],
    sampled_at: Instant,
    reset_count: u32,
    flow: FlowDisplay,
}

impl MeterDisplay {
    pub fn sample(previous: Option<Self>, source: &LevelMeter, now: Instant) -> Self {
        if let Some(display) = previous {
            if now.duration_since(display.sampled_at) < INTERVAL && !display.was_reset(source) {
                return display;
            }
        }
        let (levels, reset_count, observed_at) = source.take_display_sample(now);
        let mut flow = previous
            .filter(|display| display.reset_count == reset_count)
            .map(|display| display.flow)
            .unwrap_or_default();
        flow.update(levels.rms_l.max(levels.rms_r), observed_at);
        if let Some(mut display) = previous.filter(|display| {
            display.reset_count == reset_count
                && now.duration_since(display.sampled_at) <= RESUME_GAP
        }) {
            display.channels[0].update(levels.rms_l, levels.peak_l, display.sampled_at, now);
            display.channels[1].update(levels.rms_r, levels.peak_r, display.sampled_at, now);
            display.sampled_at = now;
            display.flow = flow;
            return display;
        }
        Self {
            channels: [
                ChannelDisplay::new(levels.rms_l, levels.peak_l, now),
                ChannelDisplay::new(levels.rms_r, levels.peak_r, now),
            ],
            sampled_at: now,
            reset_count,
            flow,
        }
    }

    pub fn view(self) -> MeterView {
        self.channels.map(|channel| channel.view(self.sampled_at))
    }

    pub fn was_reset(self, source: &LevelMeter) -> bool {
        source.reset_count() != self.reset_count
    }

    pub fn flow(self) -> FlowView {
        self.flow.view(self.sampled_at)
    }

    pub fn clear_flow(&mut self) {
        self.flow = FlowDisplay::default();
    }
}

pub fn db_position(db: f32) -> f32 {
    ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0)
}

fn segment_count(db: f32) -> usize {
    (((db - FLOOR_DB) / STEP_DB - 1e-5).ceil() as usize).min(SEGMENTS)
}

fn cell_db(cells: usize) -> f32 {
    FLOOR_DB + cells as f32 * STEP_DB
}

fn level_db(value: f32) -> f32 {
    (20.0 * value.log10()).clamp(FLOOR_DB, 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meters_limit_sampling_smooth_rms_and_hold_transients() {
        let source = LevelMeter::default();
        let start = Instant::now();
        let initial = MeterDisplay::sample(None, &source, start);
        source.process_interleaved_stereo(&[1.0, 0.0]);
        source.process_interleaved_stereo(&[0.5, 0.0]);
        let early = MeterDisplay::sample(Some(initial), &source, start + INTERVAL / 2);
        assert_eq!(early.channels[0].rms_db, FLOOR_DB);
        let now = start + INTERVAL;
        let attack = MeterDisplay::sample(Some(early), &source, now);
        assert!((attack.channels[0].rms_db - 10.0 * 0.625_f32.log10()).abs() < 0.001);
        let held = attack.channels[0].held_db;
        assert_eq!(
            attack.view()[0].peak,
            attack.view()[0].filled.checked_sub(1)
        );
        assert_eq!(attack.view()[1].peak, None);

        source.process_interleaved_stereo(&[0.0, 0.0]);
        let mut release = attack;
        for step in 1..=5 {
            release = MeterDisplay::sample(Some(release), &source, now + INTERVAL * step);
            assert_eq!(release.channels[0].held_db, held);
        }
        assert!(release.channels[0].rms_db < attack.channels[0].rms_db - 6.0);
        release = MeterDisplay::sample(Some(release), &source, now + INTERVAL * 6);
        assert!((release.channels[0].held_db - (held - 2.1)).abs() < 0.01);
        assert!(release.view()[0].clipping);
        release = MeterDisplay::sample(Some(release), &source, now + INTERVAL * 12);
        assert!(!release.view()[0].clipping);
    }

    #[test]
    fn peak_and_fill_share_the_same_cell_boundaries() {
        let now = Instant::now();
        for amplitude in [0.005, 0.1, 0.27, 0.9, 1.0, 1.3] {
            let view = ChannelDisplay::new(amplitude, amplitude, now).view(now);
            assert_eq!(view.peak, view.filled.checked_sub(1));
            assert_eq!(view.clipping, amplitude >= 1.0);
        }
        assert_eq!(ChannelDisplay::new(0.0, 0.0, now).view(now).peak, None);
        let transient = ChannelDisplay::new(0.2, 1.0, now).view(now);
        assert_eq!(transient.peak, transient.filled.checked_sub(1));
        assert_eq!(transient.filled, segment_count(level_db(0.2)));
        assert!(transient.clipping);
        for cell in 0..=SEGMENTS {
            let db = FLOOR_DB + cell as f32 * STEP_DB;
            assert_eq!(segment_count(level_db(10.0_f32.powf(db / 20.0))), cell);
        }
    }

    #[test]
    fn full_scale_sine_keeps_white_cell_at_the_displayed_top() {
        let source = LevelMeter::default();
        let wave: Vec<_> = (0..48)
            .flat_map(|frame| {
                let sample = (std::f32::consts::TAU * frame as f32 / 48.0).sin();
                [sample, sample * 0.5]
            })
            .collect();
        source.process_interleaved_stereo(&wave);
        let display = MeterDisplay::sample(None, &source, Instant::now());
        assert!((display.channels[0].rms_db + 3.0103).abs() < 0.0001);
        assert_eq!(display.view()[0].filled, 30);
        assert_eq!(display.view()[0].peak, Some(29));
        assert_eq!(
            display.view()[1].peak,
            display.view()[1].filled.checked_sub(1)
        );
        assert!(display.view()[0].clipping);
        assert!(!display.view()[1].clipping);
    }

    #[test]
    fn irregular_repaints_use_elapsed_time_and_discard_stale_history() {
        let source = LevelMeter::default();
        source.process_interleaved_stereo(&[1.0, 0.5]);
        let start = Instant::now();
        let initial = MeterDisplay::sample(None, &source, start);
        source.process_interleaved_stereo(&[0.0, 0.0]);
        let mut regular = initial;
        for step in 1..=5 {
            regular = MeterDisplay::sample(Some(regular), &source, start + INTERVAL * step);
        }
        let delayed = MeterDisplay::sample(Some(initial), &source, start + INTERVAL * 5);
        assert!((regular.channels[0].rms_db - delayed.channels[0].rms_db).abs() < 1e-5);
        source.process_interleaved_stereo(&[1.0, 0.5]);
        source.process_interleaved_stereo(&[0.0, 0.0]);
        let restored_at = start + INTERVAL * 6 + RESUME_GAP;
        let restored = MeterDisplay::sample(Some(delayed), &source, restored_at);
        assert_eq!(restored.channels[0].held_db, FLOOR_DB);
        source.reset();
        let stopped = MeterDisplay::sample(Some(initial), &source, start + INTERVAL / 2);
        assert_eq!(stopped.channels[0].held_db, FLOOR_DB);
        assert_eq!(stopped.flow(), FlowView::default());
    }

    #[test]
    fn flow_holds_from_last_signal_and_resumes_without_a_gap() {
        let start = Instant::now();
        let mut flow = FlowDisplay::default();
        flow.update(0.25, Some(start));
        let resume = start + Duration::from_millis(1400);
        flow.update(0.0, Some(start + INTERVAL));
        assert_eq!(
            flow.view(resume),
            FlowView {
                level: 0,
                moving: true
            }
        );
        flow.update(0.25, Some(resume));
        flow.update(0.0, Some(resume + INTERVAL));
        assert!(flow.view(resume + FLOW_HOLD - INTERVAL).moving);
        assert_eq!(flow.view(resume + FLOW_HOLD), FlowView::default());
    }

    #[test]
    fn cached_signal_does_not_extend_the_animation() {
        let start = Instant::now();
        let mut flow = FlowDisplay::default();
        flow.update(0.25, Some(start));
        flow.update(0.25, Some(start));
        flow.update(0.0, None);
        assert_eq!(flow.view(start + FLOW_HOLD), FlowView::default());
    }
}
