use crate::engine::{RouteTrack, StreamStats};
use crate::meter::MeterWriter;
use crate::mixer::{GainRamp, Mixer};
use crate::resampler::AudioResampler;
use crate::ring_buffer::{pop_samples, push_samples, AudioConsumer, AudioProducer};
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;

#[cfg(test)]
#[path = "routing_tests.rs"]
pub(crate) mod tests;

pub(crate) enum Pipe {
    Input(InputPipe),
    Output(OutputPipe),
}

#[derive(Default)]
struct ClockCorrection {
    filtered: f64,
}

impl ClockCorrection {
    fn ppm(&mut self, fill: usize, target: usize) -> i32 {
        let error = (target as f64 - fill as f64) / target.max(1) as f64;
        self.filtered += 0.01 * (error - self.filtered);
        (self.filtered * 5000.0).round().clamp(-2000.0, 2000.0) as i32
    }
}

pub(crate) struct Pipeline {
    track: RouteTrack,
    stats: Arc<StreamStats>,
    converter: AudioResampler,
    ramp: GainRamp,
    clock: ClockCorrection,
    native_block: usize,
    ramp_frames: usize,
    mono: bool,
    scratch: Vec<f32>,
    converted: Vec<f32>,
}

impl Pipeline {
    pub fn new(
        track: &RouteTrack,
        stats: Arc<StreamStats>,
        rate: u32,
        native: u32,
        channels: u16,
        block: usize,
    ) -> Self {
        let native_block = (block as u64 * native as u64).div_ceil(rate as u64) as usize;
        let (source, dest) = if track.input {
            (native, rate)
        } else {
            (rate, native)
        };
        let capacity = (block.max(native_block) * 101).div_ceil(100) * 2 + 128;
        Self {
            track: track.clone(),
            stats,
            converter: AudioResampler::new(source, dest, 2, block),
            ramp: GainRamp::default(),
            clock: ClockCorrection::default(),
            native_block,
            ramp_frames: rate as usize / 200,
            mono: track.input && channels == 1,
            scratch: vec![0.0; capacity],
            converted: Vec::with_capacity(capacity),
        }
    }
    fn target(&self) -> usize {
        let periods = if self.track.input { 3 } else { 2 };
        (self.native_block * 3).max(self.stats.callback_frames.load(Ordering::Relaxed) * periods)
    }
}

pub(crate) struct InputPipe {
    path: Pipeline,
    reader: AudioConsumer,
    primed: bool,
    excluded: bool,
    last: [f32; 2],
    meter_writer: MeterWriter,
}

impl InputPipe {
    pub fn new(path: Pipeline, reader: AudioConsumer) -> Self {
        Self {
            path,
            reader,
            primed: false,
            excluded: false,
            last: [0.0; 2],
            meter_writer: MeterWriter::default(),
        }
    }
    fn mix(&mut self, bus: &mut [f32], solo: bool) {
        let path = &mut self.path;
        let settings = path.track.settings.read().clone();
        let excluded = (solo && !settings.solo) || settings.mute;
        let fill = self.reader.slots();
        path.stats.queued.store(fill, Ordering::Relaxed);
        if excluded || self.excluded {
            for _ in 0..fill {
                let _ = self.reader.pop();
            }
            if excluded != self.excluded {
                path.converter.reset();
                path.converted.clear();
                self.primed = false;
            }
            self.excluded = excluded;
            if excluded {
                path.scratch[..bus.len()]
                    .as_chunks_mut::<2>()
                    .0
                    .fill(self.last);
                path.ramp
                    .apply(&mut path.scratch[..bus.len()], [0.0; 2], path.ramp_frames);
                for (sample, tail) in bus.iter_mut().zip(&path.scratch) {
                    *sample += tail;
                }
            }
            self.meter_writer
                .process_silence(path.track.route_meter(), bus.len() / 2);
            return;
        }
        let target = path.target().min(self.reader.buffer().capacity() / 2);
        if !self.primed && fill < target {
            self.meter_writer
                .process_silence(path.track.route_meter(), bus.len() / 2);
            return;
        }
        self.primed = true;
        path.converter.set_correction(path.clock.ppm(fill, target));
        let needed = path
            .converter
            .input_frames_for((bus.len().saturating_sub(path.converted.len())) / 2);
        let read = pop_samples(&mut self.reader, &mut path.scratch[..needed * 2]);
        if read < needed * 2 {
            path.stats
                .underflow
                .fetch_add((needed - read / 2) as u64, Ordering::Relaxed);
            self.primed = false;
        }
        path.scratch[read..needed * 2].fill(0.0);
        path.converter
            .resample_interleaved(&path.scratch[..needed * 2], &mut path.converted);
        let count = bus.len();
        self.last.copy_from_slice(&path.converted[count - 2..count]);
        path.ramp.apply(
            &mut path.converted[..count],
            Mixer::gains(&settings, path.mono),
            path.ramp_frames,
        );
        self.meter_writer.process_frames(
            path.track.route_meter(),
            bus.as_chunks_mut::<2>()
                .0
                .iter_mut()
                .zip(path.converted[..count].as_chunks::<2>().0)
                .map(|(mix, input)| {
                    mix[0] += input[0];
                    mix[1] += input[1];
                    *input
                }),
        );
        path.converted.drain(..count);
    }
}

pub(crate) struct OutputPipe {
    path: Pipeline,
    writer: AudioProducer,
    capacity: usize,
    adaptive: bool,
}

impl OutputPipe {
    pub fn new(path: Pipeline, writer: AudioProducer, capacity: usize) -> Self {
        Self {
            path,
            writer,
            capacity,
            adaptive: false,
        }
    }
    fn write(&mut self, bus: &[f32], primary: bool) {
        let path = &mut self.path;
        let fill = self.capacity - self.writer.slots();
        path.stats.queued.store(fill, Ordering::Relaxed);
        if !primary {
            self.adaptive = true;
            path.converter
                .set_correction(path.clock.ppm(fill, path.target()));
        } else if self.adaptive {
            path.converter.set_correction(0);
        }
        path.scratch[..bus.len()].copy_from_slice(bus);
        path.ramp.apply(
            &mut path.scratch[..bus.len()],
            Mixer::gains(&path.track.settings.read(), false),
            path.ramp_frames,
        );
        path.converted.clear();
        path.converter
            .resample_interleaved(&path.scratch[..bus.len()], &mut path.converted);
        let sent = push_samples(&mut self.writer, &path.converted);
        path.stats.overflow.fetch_add(
            ((path.converted.len() - sent) / 2) as u64,
            Ordering::Relaxed,
        );
    }
}

#[derive(Default)]
pub(crate) struct Graph {
    pub inputs: BTreeMap<String, InputPipe>,
    pub outputs: BTreeMap<String, OutputPipe>,
    primary: Option<String>,
    pub rate: u32,
    pub new_bus: Option<Vec<f32>>,
}

impl Graph {
    pub fn new(rate: u32) -> Self {
        Self {
            rate,
            ..Self::default()
        }
    }
    pub fn reconfigure(
        &mut self,
        pipelines: Vec<(String, Pipeline)>,
        rate: u32,
        bus: Vec<f32>,
    ) -> Result<(), String> {
        for (key, path) in &pipelines {
            let capacity = self
                .outputs
                .get(key)
                .map(|output| output.capacity)
                .or_else(|| {
                    self.inputs
                        .get(key)
                        .map(|input| input.reader.buffer().capacity())
                });
            if capacity.is_some_and(|capacity| path.native_block + 2 >= capacity / 2) {
                return Err(format!(
                    "{} 的设备队列无法容纳目标处理块",
                    path.track.info.name
                ));
            }
        }
        for (key, path) in pipelines {
            if let Some(input) = self.inputs.get_mut(&key) {
                let queued = input.reader.slots();
                for _ in 0..queued {
                    let _ = input.reader.pop();
                }
                input.path = path;
                input.primed = false;
                input.excluded = false;
                input.last = [0.0; 2];
                input.path.track.route_meter().reset();
                input.meter_writer = MeterWriter::default();
            } else if let Some(output) = self.outputs.get_mut(&key) {
                path.stats.flush_output.store(true, Ordering::Release);
                output.path = path;
                output.adaptive = false;
            }
        }
        self.new_bus = Some(bus);
        self.rate = rate;
        Ok(())
    }
    pub fn remove(&mut self, key: &str) {
        self.inputs.remove(key);
        if let Some(output) = self.outputs.remove(key) {
            output
                .path
                .stats
                .clock_reference
                .store(false, Ordering::Release);
            if self.primary.as_deref() == Some(key) {
                self.primary = None;
            }
        }
    }
    pub fn needs_block(&mut self) -> bool {
        let alive = |output: &OutputPipe| {
            !output.path.stats.failed.load(Ordering::Acquire)
                && output.path.stats.callbacks.load(Ordering::Acquire) > 0
        };
        if !self
            .primary
            .as_ref()
            .and_then(|key| self.outputs.get(key))
            .is_some_and(alive)
        {
            if let Some(old) = self.primary.as_ref().and_then(|key| self.outputs.get(key)) {
                old.path
                    .stats
                    .clock_reference
                    .store(false, Ordering::Release);
            }
            self.primary =
                self.outputs
                    .iter()
                    .find(|(_, output)| alive(output))
                    .map(|(key, output)| {
                        output
                            .path
                            .stats
                            .clock_reference
                            .store(true, Ordering::Release);
                        key.clone()
                    });
        }
        if self.primary.is_none() {
            for input in self.inputs.values_mut() {
                let fill = input.reader.slots();
                for _ in 0..fill {
                    let _ = input.reader.pop();
                }
                input.primed = false;
                input.excluded = true;
            }
            return false;
        }
        self.primary
            .as_ref()
            .and_then(|key| self.outputs.get(key))
            .is_some_and(|output| {
                !output.path.stats.flush_output.load(Ordering::Acquire)
                    && output.capacity - output.writer.slots()
                        < output.path.target().min(output.capacity / 2)
            })
    }
    pub fn has_reference_output(&self) -> bool {
        self.primary.is_some()
    }
    pub fn mix_inputs(&mut self, bus: &mut [f32]) {
        let solo = self
            .inputs
            .values()
            .any(|input| input.path.track.settings.read().solo);
        for input in self.inputs.values_mut() {
            input.mix(bus, solo);
        }
    }
    pub fn send_outputs(&mut self, bus: &[f32]) {
        for (key, output) in &mut self.outputs {
            if !output.path.stats.failed.load(Ordering::Relaxed)
                && !output.path.stats.flush_output.load(Ordering::Acquire)
            {
                output.write(bus, self.primary.as_ref() == Some(key));
            }
        }
    }
}
