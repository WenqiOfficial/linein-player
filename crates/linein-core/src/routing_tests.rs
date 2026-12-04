use super::*;
use crate::{
    device::{AudioDeviceInfo, DeviceType},
    ring_buffer::AudioRingBuffer,
};

pub(crate) fn track(key: &str, input: bool) -> RouteTrack {
    let info = AudioDeviceInfo {
        id: key.into(),
        name: key.into(),
        device_type: if input {
            DeviceType::Input
        } else {
            DeviceType::Output
        },
        default_sample_rate: 48000,
        channels: 2,
        is_default: false,
        supported_sample_rates: vec![48000],
    };
    RouteTrack::new(
        key.into(),
        info,
        input,
        Default::default(),
        Default::default(),
    )
}

#[test]
fn excluded_input_discards_markers_and_filter_history() {
    let route = track("solo test", true);
    let path = Pipeline::new(&route, Arc::default(), 48000, 48000, 2, 64);
    let (mut writer, reader) = AudioRingBuffer::create(8192);
    let mut pipe = InputPipe::new(path, reader);
    let mut bus = [0.0; 128];
    for _ in 0..256 {
        writer.push([0.0; 2]).unwrap();
    }
    pipe.mix(&mut bus, false);
    for _ in 0..7 {
        for _ in 0..64 {
            writer.push([0.4; 2]).unwrap();
        }
        pipe.mix(&mut bus, true);
    }
    for _ in 0..32 {
        writer.push([0.4; 2]).unwrap();
    }
    pipe.mix(&mut bus, false);
    for _ in 0..12 {
        for _ in 0..64 {
            writer.push([0.0; 2]).unwrap();
        }
        pipe.mix(&mut bus, false);
    }
    assert_eq!(bus, [0.0; 128]);
}

#[test]
fn output_fader_steps_and_mute_are_continuous() {
    let route = track("balance", false);
    let path = Pipeline::new(&route, Arc::default(), 48000, 48000, 2, 256);
    let (writer, mut reader) = AudioRingBuffer::create(8192);
    let mut pipe = OutputPipe::new(path, writer, 4096);
    let mut render = || {
        pipe.write(&[0.5; 512], true);
        let mut block = [0.0; 512];
        pop_samples(&mut reader, &mut block);
        block
    };
    let before = render()[510];
    route.settings.write().gain = 10_f32.powf(-0.1 / 20.0);
    let after = render()[510];
    let change = 20.0 * (after / before).log10();
    println!("fader: {change:.5} dB");
    assert!((change + 0.1).abs() < 0.02);
    route.settings.write().mute = true;
    let muted = render();
    assert!(muted[0] > 0.0 && muted[0] < after);
    assert_eq!(muted[510], 0.0);
    assert_eq!(render(), [0.0; 512]);
}

#[test]
fn independent_clocks_stay_in_range_for_thirty_minutes() {
    for drift in [-100_i32, 100] {
        let (block, rate, target) = (256_i64, 48000_i64, 1024_i64);
        let mut control = ClockCorrection::default();
        let (mut remainder, mut device_remainder) = (0_i64, 0_i64);
        let mut queued = target;
        let (mut min, mut max) = (i64::MAX, 0);
        let (mut underflow, mut overflow) = (0, 0);
        for step in 0..(rate * 1800 / block) {
            let correction = control.ppm(queued as usize, target as usize);
            remainder += block * (1_000_000 + correction as i64);
            queued += remainder / 1_000_000;
            remainder %= 1_000_000;
            device_remainder += block * (1_000_000 + drift as i64);
            let consumed = device_remainder / 1_000_000;
            device_remainder %= 1_000_000;
            if queued < consumed {
                underflow += consumed - queued;
            }
            if queued > 4096 {
                overflow += queued - 4096;
            }
            queued -= consumed;
            if step > rate * 5 / block {
                min = min.min(queued);
                max = max.max(queued);
            }
        }
        println!("clock {drift:+} ppm 1800s: {min}..{max} frames, underflow {underflow}, overflow {overflow}");
        assert_eq!((underflow, overflow), (0, 0));
        assert!(min >= target - 64 && max <= target + 64);
    }
}

#[test]
#[ignore = "renders two half-hour simulations through the streaming converters; run in release"]
fn thirty_minutes_through_capture_and_playback_rings() {
    let (rate, block, capacity) = (48000_u32, 256, 4096);
    for drift in [-100_i32, 100] {
        let input_stats = Arc::new(StreamStats::default());
        let output_stats = Arc::new(StreamStats::default());
        for stats in [&input_stats, &output_stats] {
            stats.callback_frames.store(block, Ordering::Relaxed);
        }
        let capture = Pipeline::new(
            &track("capture", true),
            input_stats.clone(),
            rate,
            rate,
            2,
            block,
        );
        let playback = Pipeline::new(
            &track("playback", false),
            output_stats.clone(),
            rate,
            rate,
            2,
            block,
        );
        let (mut source, input_reader) = AudioRingBuffer::create(capacity * 2);
        let (mut output_writer, mut destination) = AudioRingBuffer::create(capacity * 2);
        for _ in 0..capture.target() - block + 1 {
            source.push([0.25, -0.125]).unwrap();
        }
        for _ in 0..playback.target() {
            output_writer.push([0.0, 0.0]).unwrap();
        }
        let mut input = InputPipe::new(capture, input_reader);
        let mut output = OutputPipe::new(playback, output_writer, capacity);
        let mut carry = 0;
        let mut low = [usize::MAX; 2];
        let mut high = [0; 2];
        let mut bus = [0.0; 512];
        let mut rendered = [0.0; 514];
        for step in 0..rate as usize * 1800 / block {
            carry += block * (1_000_000 + drift) as usize;
            let frames = carry / 1_000_000;
            carry %= 1_000_000;
            for _ in 0..frames {
                source.push([0.25, -0.125]).unwrap();
            }
            bus.fill(0.0);
            input.mix(&mut bus, false);
            output.write(&bus, false);
            assert_eq!(
                pop_samples(&mut destination, &mut rendered[..frames * 2]),
                frames * 2
            );
            if step > rate as usize * 5 / block {
                for (index, stats) in [&input_stats, &output_stats].into_iter().enumerate() {
                    let fill = stats.queued.load(Ordering::Relaxed);
                    low[index] = low[index].min(fill);
                    high[index] = high[index].max(fill);
                }
                assert!((rendered[0] - 0.25).abs() < 1e-5 && (rendered[1] + 0.125).abs() < 1e-5);
            }
        }
        for stats in [&input_stats, &output_stats] {
            assert_eq!(
                (
                    stats.underflow.load(Ordering::Relaxed),
                    stats.overflow.load(Ordering::Relaxed)
                ),
                (0, 0)
            );
        }
        println!(
            "1800s DSP {drift:+} ppm, capture {}..{}, playback {}..{} frames",
            low[0], high[0], low[1], high[1]
        );
        assert!(low.iter().all(|&fill| fill >= 704) && high.iter().all(|&fill| fill <= 832));
    }
}
