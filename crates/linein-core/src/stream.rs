use crate::device::DeviceManager;
use crate::engine::{RouteTrack, StreamFormat, StreamStats};
use crate::meter::{LevelMeter, MeterWriter};
use crate::ring_buffer::{AudioConsumer, AudioProducer, AudioRingBuffer};
use crate::routing::{InputPipe, OutputPipe, Pipe, Pipeline};
use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{BufferSize, FromSample, Sample, SampleFormat, SizedSample};
use std::sync::{atomic::Ordering, Arc};
use std::thread::Thread;
use std::time::Instant;

fn capture<T: Sample>(
    data: &[T],
    channels: usize,
    pair: usize,
    writer: &mut AudioProducer,
    (meter, meter_writer): (&LevelMeter, &mut MeterWriter),
    stats: &StreamStats,
) where
    f32: FromSample<T>,
{
    let start = pair * 2;
    let mut dropped = 0;
    meter_writer.process_frames(
        meter,
        data.chunks_exact(channels).map(|frame| {
            let left = frame[start].to_sample();
            let right = frame
                .get(start + 1)
                .map_or(left, |sample| sample.to_sample());
            let stereo = [left, right];
            if writer.push(stereo).is_err() {
                dropped += 1;
            }
            stereo
        }),
    );
    stats.overflow.fetch_add(dropped, Ordering::Relaxed);
}

fn render<T: Sample + FromSample<f32>>(
    data: &mut [T],
    channels: usize,
    pair: usize,
    reader: &mut AudioConsumer,
    (meter, meter_writer): (&LevelMeter, &mut MeterWriter),
    stats: &StreamStats,
) where
    f32: FromSample<T>,
{
    let start = pair * 2;
    let mut missing = 0;
    meter_writer.process_frames(
        meter,
        data.chunks_exact_mut(channels).map(|frame| {
            let [left, right] = reader.pop().unwrap_or_else(|_| {
                missing += 1;
                [0.0; 2]
            });
            frame.fill(T::EQUILIBRIUM);
            if start + 1 == channels {
                let mono = ((left + right) * 0.5).clamp(-1.0, 1.0);
                frame[start] = T::from_sample(mono);
                [mono; 2]
            } else {
                let stereo = [left.clamp(-1.0, 1.0), right.clamp(-1.0, 1.0)];
                frame[start] = T::from_sample(stereo[0]);
                frame[start + 1] = T::from_sample(stereo[1]);
                stereo
            }
        }),
    );
    stats.underflow.fetch_add(missing, Ordering::Relaxed);
}

fn stream_for<T>(
    device: &cpal::Device,
    route: &RouteTrack,
    config: &cpal::StreamConfig,
    rate: u32,
    block: usize,
    clock: &Thread,
) -> Result<(cpal::Stream, Pipe, StreamFormat), String>
where
    T: SizedSample + FromSample<f32>,
    f32: FromSample<T>,
{
    let stats = Arc::new(StreamStats::default());
    let channels = config.channels as usize;
    let pair = route.options.channel_pair;
    if channels == 0 || pair >= channels.div_ceil(2) {
        return Err("所选声道超出设备范围".into());
    }
    let native = config.sample_rate;
    let capacity = (native as usize / 4)
        .max((block * native as usize).div_ceil(rate as usize) * 12)
        .max(4096);
    let (mut writer, mut reader) = AudioRingBuffer::with_capacity_frames(capacity);
    let meter = route.meter.clone();
    let mut meter_writer = MeterWriter::default();
    let path = Pipeline::new(route, stats.clone(), rate, native, config.channels, block);
    let errors = stats.clone();
    let on_error = move |error| {
        if matches!(error, cpal::StreamError::BufferUnderrun) {
            errors.late_callbacks.fetch_add(1, Ordering::Relaxed);
        } else {
            errors.failed.store(true, Ordering::Release);
        }
    };
    let callback = stats.clone();
    let mut previous = None;
    let mut tick = move |frames: usize| {
        let now = Instant::now();
        let old_frames = callback.callback_frames.swap(frames, Ordering::Relaxed);
        if let Some(last) = previous.replace(now) {
            if now.duration_since(last).as_secs_f64()
                > 2.0 * old_frames.max(frames) as f64 / native as f64 + 0.002
            {
                callback.late_callbacks.fetch_add(1, Ordering::Relaxed);
            }
        }
        callback.callbacks.fetch_add(1, Ordering::Release);
    };
    let signal = stats.clone();
    let (stream, pipe) = if route.input {
        (
            device.build_input_stream(
                config,
                move |data: &[T], _| {
                    capture(
                        data,
                        channels,
                        pair,
                        &mut writer,
                        (&meter, &mut meter_writer),
                        &signal,
                    );
                    tick(data.len() / channels);
                },
                on_error,
                None,
            ),
            Pipe::Input(InputPipe::new(path, reader)),
        )
    } else {
        let clock = clock.clone();
        let mut primed = false;
        (
            device.build_output_stream(
                config,
                move |data: &mut [T], _| {
                    let frames = data.len() / channels;
                    if signal.flush_output.load(Ordering::Acquire) {
                        let queued = reader.slots();
                        for _ in 0..queued {
                            let _ = reader.pop();
                        }
                        signal.flush_output.store(false, Ordering::Release);
                        primed = false;
                    }
                    primed |= reader.slots() >= (frames * 2).min(capacity / 2);
                    if primed {
                        render(
                            data,
                            channels,
                            pair,
                            &mut reader,
                            (&meter, &mut meter_writer),
                            &signal,
                        );
                    } else {
                        data.fill(T::EQUILIBRIUM);
                        signal
                            .priming_frames
                            .fetch_add(frames as u64, Ordering::Relaxed);
                    }
                    tick(frames);
                    clock.unpark();
                },
                on_error,
                None,
            ),
            Pipe::Output(OutputPipe::new(path, writer, capacity)),
        )
    };
    let stream = stream.map_err(|err| err.to_string())?;
    let endpoint = device.id().map_err(|err| err.to_string())?.to_string();
    stream.play().map_err(|err| err.to_string())?;
    let buffer_frames = match config.buffer_size {
        BufferSize::Fixed(frames) => Some(frames),
        BufferSize::Default => None,
    };
    Ok((
        stream,
        pipe,
        StreamFormat {
            endpoint,
            rate: native,
            channels: config.channels,
            sample: T::FORMAT,
            buffer_frames,
            stats,
            shared_format: (native, config.channels, T::FORMAT),
        },
    ))
}

pub(crate) fn open_stream(
    route: &RouteTrack,
    clock: &Thread,
    rate: u32,
    block: usize,
) -> Result<(cpal::Stream, Pipe, StreamFormat), String> {
    let device = DeviceManager::resolve(&route.info).ok_or("设备离线")?;
    let input = route.info.device_type.capture();
    let default = if input {
        device.default_input_config()
    } else {
        device.default_output_config()
    }
    .map_err(|e| e.to_string())?;
    let mut formats = Vec::new();
    let ranges = DeviceManager::ranges(&device, input);
    if let Some(requested) = route.options.custom_sample_rate {
        formats.extend(
            ranges
                .iter()
                .filter_map(|range| range.try_with_sample_rate(requested)),
        );
        formats.sort_by_key(|format| {
            (
                format.channels() != default.channels(),
                format.sample_format() != default.sample_format(),
            )
        });
    }
    formats.push(default.clone());
    for range in ranges {
        formats.push(
            range
                .try_with_sample_rate(default.sample_rate())
                .unwrap_or_else(|| range.with_max_sample_rate()),
        );
    }
    let mut attempted = Vec::new();
    let mut last_error = String::from("没有可用的 PCM 设备格式");
    for supported in formats {
        let fixed = route
            .options
            .custom_buffer_size
            .and_then(|size| u32::try_from(size).ok())
            .filter(|size| *size > 0);
        for buffer in fixed
            .map(BufferSize::Fixed)
            .into_iter()
            .chain([BufferSize::Default])
        {
            let mut config = supported.config();
            config.buffer_size = buffer;
            let combination = (
                config.channels,
                config.sample_rate,
                supported.sample_format(),
                buffer,
            );
            if attempted.contains(&combination) {
                continue;
            }
            attempted.push(combination);
            macro_rules! attempt {
                ($sample:ty) => {
                    stream_for::<$sample>(&device, route, &config, rate, block, clock)
                };
            }
            let result = match supported.sample_format() {
                SampleFormat::F32 => attempt!(f32),
                SampleFormat::F64 => attempt!(f64),
                SampleFormat::I16 => attempt!(i16),
                SampleFormat::I32 => attempt!(i32),
                SampleFormat::I24 => attempt!(cpal::I24),
                SampleFormat::I8 => attempt!(i8),
                SampleFormat::I64 => attempt!(i64),
                SampleFormat::U8 => attempt!(u8),
                SampleFormat::U16 => attempt!(u16),
                SampleFormat::U24 => attempt!(cpal::U24),
                SampleFormat::U32 => attempt!(u32),
                SampleFormat::U64 => attempt!(u64),
                _ => continue,
            };
            match result {
                Ok((stream, pipe, mut actual)) => {
                    actual.shared_format = (
                        default.sample_rate(),
                        default.channels(),
                        default.sample_format(),
                    );
                    return Ok((stream, pipe, actual));
                }
                Err(error) => last_error = error,
            }
        }
    }
    Err(last_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_pairs_mono_fold_and_integer_meters() {
        let meter = LevelMeter::new();
        let mut meter_writer = MeterWriter::default();
        let stats = StreamStats::default();
        let (mut writer, mut reader) = AudioRingBuffer::create(32);
        capture(
            &[1_i32 << 30],
            1,
            0,
            &mut writer,
            (&meter, &mut meter_writer),
            &stats,
        );
        assert_eq!(reader.pop().unwrap(), [0.5, 0.5]);
        assert_eq!(meter.get_levels().peak_r, 0.5);
        capture(
            &[0.125_f32, -0.25],
            2,
            0,
            &mut writer,
            (&meter, &mut meter_writer),
            &stats,
        );
        let mut stereo = [0.0_f32; 2];
        render(
            &mut stereo,
            2,
            0,
            &mut reader,
            (&meter, &mut meter_writer),
            &stats,
        );
        assert_eq!(stereo, [0.125, -0.25]);
        for pair in 0..3 {
            let markers = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6];
            capture(
                &markers,
                6,
                pair,
                &mut writer,
                (&meter, &mut meter_writer),
                &stats,
            );
            let mut out = [9.0_f32; 6];
            render(
                &mut out,
                6,
                pair,
                &mut reader,
                (&meter, &mut meter_writer),
                &stats,
            );
            for (channel, &value) in out.iter().enumerate() {
                assert_eq!(
                    value,
                    if channel / 2 == pair {
                        markers[channel]
                    } else {
                        0.0
                    }
                );
            }
        }
        writer.push([0.0, 0.5]).unwrap();
        let mut mono = [0_i16];
        meter.reset();
        render(
            &mut mono,
            1,
            0,
            &mut reader,
            (&meter, &mut meter_writer),
            &stats,
        );
        assert_eq!(mono[0], 8192);
        assert_eq!(meter.get_levels().peak_l, meter.get_levels().peak_r);
        writer.push([1.2, -1.2]).unwrap();
        let mut full_scale = [0_i16; 2];
        render(
            &mut full_scale,
            2,
            0,
            &mut reader,
            (&meter, &mut meter_writer),
            &stats,
        );
        assert_eq!(full_scale, [i16::MAX, i16::MIN]);
        let levels = meter.get_levels();
        assert_eq!((levels.peak_l, levels.peak_r), (1.0, 1.0));
    }
}
