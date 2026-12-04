use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use linein_core::{
    device::{AudioDeviceInfo, DeviceManager, DeviceType},
    engine::{AudioEngine, Connection, EngineState, RouteTrack},
};
use std::{
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};

fn route(info: &AudioDeviceInfo, input: bool) -> RouteTrack {
    RouteTrack::new(
        format!("{}-{}", input, info.id),
        info.clone(),
        input,
        Default::default(),
        Default::default(),
    )
}
fn wait(engine: &AudioEngine, routes: &[&RouteTrack]) {
    let start = Instant::now();
    while engine.state() != EngineState::Listening
        || routes.iter().any(|track| !track.has_callback())
    {
        assert!(
            start.elapsed() < Duration::from_secs(12),
            "opening failed: {:?}",
            routes
                .iter()
                .map(|track| track.connection.read().clone())
                .collect::<Vec<_>>()
        );
        thread::sleep(Duration::from_millis(20));
    }
    println!("open: {} ms", start.elapsed().as_millis());
}
fn report(track: &RouteTrack) {
    let Connection::Open(format) = track.connection.read().clone() else {
        panic!("stream went offline");
    };
    let stats = format.stats;
    println!("{}: {} Hz / {} ch / {:?}, callbacks {}, last {} frames, queued {}, priming {}, underflow {}, overflow {}, late {}",
        track.info.name,format.rate,format.channels,format.sample,stats.callbacks.load(Ordering::Relaxed),stats.callback_frames.load(Ordering::Relaxed),
        stats.queued.load(Ordering::Relaxed),stats.priming_frames.load(Ordering::Relaxed),stats.underflow.load(Ordering::Relaxed),stats.overflow.load(Ordering::Relaxed),stats.late_callbacks.load(Ordering::Relaxed));
}

#[test]
#[ignore = "requires a 48 kHz mono endpoint, 192 kHz USB output, and 44.1 kHz output"]
fn muted_hardware_route_restart_and_partial_recovery() {
    let inputs = DeviceManager::list_input_devices();
    let outputs = DeviceManager::list_output_devices();
    let input = route(
        inputs
            .iter()
            .find(|item| {
                item.device_type == DeviceType::Input
                    && item.channels == 1
                    && item.default_sample_rate == 48000
            })
            .expect("48 kHz mono input"),
        true,
    );
    let primary = route(
        outputs
            .iter()
            .find(|item| {
                item.device_type == DeviceType::Output && item.default_sample_rate == 192000
            })
            .expect("192 kHz output"),
        false,
    );
    let backup = route(
        outputs
            .iter()
            .find(|item| {
                item.device_type == DeviceType::Output && item.default_sample_rate == 44100
            })
            .expect("44.1 kHz output"),
        false,
    );
    let mut engine = AudioEngine::new(48000, 256);
    engine.master_settings().write().mute = true;
    for track in [&input, &primary, &backup] {
        engine.put(track.clone());
    }
    engine.start();
    wait(&engine, &[&input, &primary, &backup]);
    thread::sleep(Duration::from_secs(1));
    let counters = |track: &RouteTrack| {
        let Connection::Open(format) = track.connection.read().clone() else {
            panic!("expected online track")
        };
        (
            format.stats.underflow.load(Ordering::Relaxed),
            format.stats.overflow.load(Ordering::Relaxed),
            format.stats.late_callbacks.load(Ordering::Relaxed),
        )
    };
    let baseline = [&input, &primary, &backup].map(counters);
    thread::sleep(Duration::from_secs(30));
    for (track, start) in [&input, &primary, &backup].into_iter().zip(baseline) {
        let end = counters(track);
        println!(
            "30s steady {}: underflow {} overflow {} late {}",
            track.info.name,
            end.0 - start.0,
            end.1 - start.1,
            end.2 - start.2
        );
        assert_eq!(
            (end.0 - start.0, end.1 - start.1),
            (0, 0),
            "steady frame loss on {}",
            track.info.name
        );
    }
    for track in [&input, &primary, &backup] {
        report(track);
    }
    assert_eq!(primary.meter.get_levels().peak_l, 0.0);
    let Connection::Open(original) = primary.connection.read().clone() else {
        panic!()
    };
    let processed = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = processed.clone();
    engine
        .change_format(
            44100,
            128,
            Some(Box::new(move |_, frames| {
                assert_eq!(frames, 128);
                observed.fetch_add(1, Ordering::Relaxed);
            })),
        )
        .unwrap();
    thread::sleep(Duration::from_millis(250));
    assert!(processed.load(Ordering::Relaxed) > 0);
    let Connection::Open(after) = primary.connection.read().clone() else {
        panic!()
    };
    assert!(std::sync::Arc::ptr_eq(&original.stats, &after.stats));
    assert!(engine.change_format(0, 0, None).is_err());
    let (primary, backup) = if after.stats.clock_reference.load(Ordering::Acquire) {
        (primary, backup)
    } else {
        (backup, primary)
    };
    assert!(
        matches!(&*primary.connection.read(),Connection::Open(format) if format.stats.clock_reference.load(Ordering::Acquire))
    );
    println!("removing active clock endpoint {}", primary.info.name);
    let mut missing = primary.clone();
    missing.info.id = "WASAPI:absent-test-endpoint".into();
    engine.put(missing);
    let end = Instant::now() + Duration::from_secs(6);
    while !matches!(*primary.connection.read(), Connection::Offline(_)) {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(engine.state(), EngineState::Listening);
    let Connection::Open(live) = backup.connection.read().clone() else {
        panic!()
    };
    let before = live.stats.callbacks.load(Ordering::Acquire);
    let mixed_before = processed.load(Ordering::Acquire);
    thread::sleep(Duration::from_millis(150));
    assert!(
        live.stats.callbacks.load(Ordering::Acquire) > before
            && processed.load(Ordering::Acquire) > mixed_before
    );
    assert!(live.stats.clock_reference.load(Ordering::Acquire));
    engine.put(primary.clone());
    wait(&engine, &[&primary]);
    assert!(
        matches!(&*backup.connection.read(),Connection::Open(format) if std::sync::Arc::ptr_eq(&format.stats,&live.stats))
    );
    engine.stop();
    assert!(matches!(*input.connection.read(), Connection::Idle));
    engine.start();
    wait(&engine, &[&input, &primary, &backup]);
    engine.stop();
}

#[test]
#[ignore = "requires a six-channel Windows playback endpoint for silent loopback"]
fn six_channel_loopback_to_stereo() {
    let outputs = DeviceManager::list_output_devices();
    let playback = outputs
        .iter()
        .find(|item| item.device_type == DeviceType::Output && item.channels == 6)
        .expect("six-channel render endpoint");
    let device = cpal::default_host()
        .device_by_id(&playback.id.parse().unwrap())
        .unwrap();
    let config = device.default_output_config().unwrap();
    let source = device
        .build_output_stream(
            &config.config(),
            |buffer: &mut [f32], _| buffer.fill(0.0),
            |_| {},
            None,
        )
        .unwrap();
    source.play().unwrap();
    let mut input = route(
        &DeviceManager::loopbacks(std::slice::from_ref(playback))[0],
        true,
    );
    input.options.channel_pair = 2;
    let output = route(
        outputs
            .iter()
            .find(|item| {
                item.device_type == DeviceType::Output
                    && item.channels == 2
                    && item.default_sample_rate == 44100
            })
            .unwrap(),
        false,
    );
    let mut engine = AudioEngine::new(48000, 256);
    engine.master_settings().write().mute = true;
    engine.put(input.clone());
    engine.put(output.clone());
    engine.start();
    wait(&engine, &[&input, &output]);
    thread::sleep(Duration::from_secs(3));
    report(&input);
    report(&output);
    assert!(matches!(&*input.connection.read(),Connection::Open(format) if format.channels==6));
    engine.stop();
}
