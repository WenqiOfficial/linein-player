use crate::meter_display::{FlowView, MeterDisplay, MeterView, INTERVAL};
use eframe::egui;
use linein_core::meter::LevelMeter;
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::Arc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

struct WatchedMeter {
    source: Arc<LevelMeter>,
    display: MeterDisplay,
    seen: u64,
    interest: Interest,
    next_interest: Interest,
}

#[derive(Clone, Copy, Default)]
struct Interest {
    meter: bool,
    flow: bool,
}

#[derive(Default)]
struct Sampler {
    meters: HashMap<usize, WatchedMeter>,
    frame: u64,
    sampling: bool,
    animation: Option<Duration>,
    rich: bool,
    last_animation: Option<Instant>,
    stopped: bool,
}

impl Sampler {
    fn active(&self) -> bool {
        self.sampling || self.animation.is_some()
    }

    fn tick(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for meter in self.meters.values_mut() {
            let before = meter.display;
            meter.display = MeterDisplay::sample(Some(meter.display), &meter.source, now);
            if meter.interest.meter {
                changed |= before.view() != meter.display.view();
            }
            if meter.interest.flow {
                let (before, after) = (before.flow(), meter.display.flow());
                changed |=
                    before.level != after.level || (self.rich && before.moving != after.moving);
            } else {
                meter.display.clear_flow();
            }
        }
        changed
    }

    fn animate(&mut self, now: Instant) -> bool {
        let Some(interval) = self.animation else {
            self.last_animation = None;
            return false;
        };
        if self
            .last_animation
            .is_some_and(|last| now - last < interval)
        {
            return false;
        }
        self.last_animation = Some(now);
        true
    }
}

#[derive(Default)]
pub struct MeterRefresh {
    sampler: Arc<Mutex<Sampler>>,
    worker: Option<JoinHandle<()>>,
}

impl MeterRefresh {
    pub fn start(&mut self, ctx: egui::Context) {
        let sampler = self.sampler.clone();
        self.worker = Some(thread::spawn(move || loop {
            let (active, changed) = {
                let mut sampler = sampler.lock();
                if sampler.stopped {
                    break;
                }
                let now = Instant::now();
                let changed = (sampler.sampling && sampler.tick(now)) | sampler.animate(now);
                (sampler.active(), changed)
            };
            if changed {
                ctx.request_repaint_after_for(Duration::from_millis(1), egui::ViewportId::ROOT);
            }
            if active {
                thread::park_timeout(INTERVAL);
            } else {
                thread::park();
            }
        }));
    }

    pub fn begin_frame(&self) {
        let mut sampler = self.sampler.lock();
        sampler.frame = sampler.frame.wrapping_add(1);
    }

    pub fn view(&self, source: &Arc<LevelMeter>) -> MeterView {
        self.watch(source, true).view()
    }

    pub fn flow(&self, source: &Arc<LevelMeter>, enabled: bool) -> FlowView {
        if enabled {
            self.watch(source, false).flow()
        } else {
            FlowView::default()
        }
    }

    fn watch(&self, source: &Arc<LevelMeter>, show_meter: bool) -> MeterDisplay {
        let mut sampler = self.sampler.lock();
        let frame = sampler.frame;
        let key = Arc::as_ptr(source) as usize;
        let now = Instant::now();
        let meter = sampler.meters.entry(key).or_insert_with(|| WatchedMeter {
            source: source.clone(),
            display: MeterDisplay::sample(None, source, now),
            seen: frame,
            interest: Interest::default(),
            next_interest: Interest::default(),
        });
        if meter.seen != frame {
            meter.seen = frame;
            meter.next_interest = Interest::default();
        }
        meter.next_interest.meter |= show_meter;
        meter.next_interest.flow |= !show_meter;
        if self.worker.is_none() || meter.display.was_reset(source) {
            meter.display = MeterDisplay::sample(Some(meter.display), source, now);
        }
        meter.display
    }

    pub fn end_frame(&self, requested: bool, rich: bool, animation: Option<Duration>) {
        let mut sampler = self.sampler.lock();
        let frame = sampler.frame;
        sampler.meters.retain(|_, meter| meter.seen == frame);
        for meter in sampler.meters.values_mut() {
            meter.interest = meter.next_interest;
            if !meter.interest.flow {
                meter.display.clear_flow();
            }
        }
        let was_active = sampler.active();
        sampler.sampling = requested && !sampler.meters.is_empty();
        sampler.rich = rich;
        sampler.animation = animation;
        if !was_active && sampler.active() {
            if let Some(worker) = &self.worker {
                worker.thread().unpark();
            }
        }
    }

    pub fn suspend(&self) {
        let mut sampler = self.sampler.lock();
        sampler.sampling = false;
        sampler.animation = None;
        sampler.last_animation = None;
        sampler.meters.clear();
    }
}

impl Drop for MeterRefresh {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.sampler.lock().stopped = true;
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampling_only_reports_visible_changes_and_forgets_hidden_meters() {
        let refresh = MeterRefresh::default();
        let source = LevelMeter::new();
        let other = LevelMeter::new();
        refresh.begin_frame();
        let before = refresh.view(&source);
        refresh.view(&other);
        refresh.end_frame(true, false, None);
        let now = Instant::now();
        assert!(!refresh.sampler.lock().tick(now + INTERVAL));
        source.process_interleaved_stereo(&[0.6, 0.3]);
        assert!(refresh.sampler.lock().tick(now + INTERVAL * 2));
        assert_ne!(refresh.view(&source), before);

        refresh.begin_frame();
        refresh.view(&other);
        refresh.end_frame(true, false, None);
        source.reset();
        assert!(!refresh.sampler.lock().tick(now + INTERVAL * 3));
        refresh.suspend();
        assert!(refresh.sampler.lock().meters.is_empty());
        assert!(!refresh.sampler.lock().active());
    }

    #[test]
    fn animation_shares_meter_ticks_and_stops_when_suspended() {
        let refresh = MeterRefresh::default();
        let now = Instant::now();
        refresh.end_frame(true, true, Some(INTERVAL * 2));
        {
            let mut sampler = refresh.sampler.lock();
            assert!(sampler.animate(now));
            assert!(!sampler.animate(now + INTERVAL));
            assert!(sampler.animate(now + INTERVAL * 2));
        }
        refresh.end_frame(true, true, Some(INTERVAL));
        assert!(refresh.sampler.lock().animate(now + INTERVAL * 3));
        refresh.suspend();
        let mut sampler = refresh.sampler.lock();
        assert!(!sampler.active());
        assert!(!sampler.animate(now + INTERVAL * 4));
    }

    #[test]
    fn fading_can_repaint_after_listening_has_stopped() {
        let refresh = MeterRefresh::default();
        refresh.begin_frame();
        refresh.view(&LevelMeter::new());
        refresh.end_frame(false, true, Some(INTERVAL));
        let now = Instant::now();
        {
            let mut sampler = refresh.sampler.lock();
            assert!(sampler.active());
            assert!(!sampler.sampling);
            assert!(sampler.animate(now));
        }
        refresh.end_frame(false, true, None);
        let mut sampler = refresh.sampler.lock();
        assert!(!sampler.active());
        assert!(!sampler.animate(now + INTERVAL));
    }
}
