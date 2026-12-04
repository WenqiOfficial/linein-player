use crate::device::{AudioDeviceInfo, DeviceManager, DeviceOptions};
use crate::meter::LevelMeter;
use crate::mixer::{GainRamp, Mixer, TrackSettings};
use crate::routing::{Graph, Pipe, Pipeline};
use crate::stream::open_stream;
use cpal::traits::DeviceTrait;
use parking_lot::{Mutex, RwLock};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub type VstProcessCallback = Box<dyn FnMut(&mut [f32], usize) + Send + 'static>;

#[derive(Default, Debug)]
pub struct StreamStats {
    pub callbacks: AtomicU64,
    pub callback_frames: AtomicUsize,
    pub queued: AtomicUsize,
    pub underflow: AtomicU64,
    pub priming_frames: AtomicU64,
    pub overflow: AtomicU64,
    pub late_callbacks: AtomicU64,
    pub failed: AtomicBool,
    pub clock_reference: AtomicBool,
    pub(crate) flush_output: AtomicBool,
}

#[derive(Clone, Debug)]
pub struct StreamFormat {
    pub endpoint: String,
    pub rate: u32,
    pub channels: u16,
    pub sample: cpal::SampleFormat,
    pub buffer_frames: Option<u32>,
    pub stats: Arc<StreamStats>,
    pub(crate) shared_format: (u32, u16, cpal::SampleFormat),
}

#[derive(Clone, Debug)]
pub enum Connection {
    Idle,
    Opening,
    Open(StreamFormat),
    Offline(String),
}

#[derive(Clone)]
pub struct RouteTrack {
    pub key: String,
    pub info: AudioDeviceInfo,
    pub options: DeviceOptions,
    pub settings: Arc<RwLock<TrackSettings>>,
    pub meter: Arc<LevelMeter>,
    pub(crate) mixed_input_meter: Option<Arc<LevelMeter>>,
    pub connection: Arc<RwLock<Connection>>,
    pub input: bool,
}

impl RouteTrack {
    pub fn new(
        key: String,
        info: AudioDeviceInfo,
        input: bool,
        options: DeviceOptions,
        settings: TrackSettings,
    ) -> Self {
        Self {
            key,
            info,
            options,
            input,
            settings: Arc::new(RwLock::new(settings)),
            meter: LevelMeter::new(),
            mixed_input_meter: input.then(LevelMeter::new),
            connection: Arc::new(RwLock::new(Connection::Idle)),
        }
    }
    pub fn has_callback(&self) -> bool {
        matches!(&*self.connection.read(), Connection::Open(format) if !format.stats.failed.load(Ordering::Acquire) && format.stats.callbacks.load(Ordering::Acquire) > 0)
    }

    pub fn route_meter(&self) -> &Arc<LevelMeter> {
        self.mixed_input_meter.as_ref().unwrap_or(&self.meter)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineState {
    NeedsInput,
    NeedsOutput,
    Ready,
    Starting,
    Listening,
    Offline,
}

enum Command {
    Put(RouteTrack),
    Remove(String),
    Refresh,
    Format(
        u32,
        usize,
        Option<VstProcessCallback>,
        mpsc::Sender<Result<(), String>>,
    ),
    Stop,
}

struct Session {
    commands: mpsc::Sender<Command>,
    control: JoinHandle<()>,
}

pub struct AudioEngine {
    rate: u32,
    block: usize,
    routes: BTreeMap<String, RouteTrack>,
    session: Option<Session>,
    master_meter: Arc<LevelMeter>,
    effect_meters: [Arc<LevelMeter>; 2],
    master_settings: Arc<RwLock<TrackSettings>>,
    effect: Arc<Mutex<Option<VstProcessCallback>>>,
}

impl AudioEngine {
    pub fn new(rate: u32, block: usize) -> Self {
        Self {
            rate: rate.clamp(8000, 384000),
            block: block.clamp(16, 8192),
            routes: BTreeMap::new(),
            session: None,
            master_meter: LevelMeter::new(),
            effect_meters: std::array::from_fn(|_| LevelMeter::new()),
            master_settings: Arc::new(RwLock::new(TrackSettings::default())),
            effect: Arc::new(Mutex::new(None)),
        }
    }
    pub fn master_meter(&self) -> Arc<LevelMeter> {
        self.master_meter.clone()
    }
    pub fn effect_meters(&self) -> &[Arc<LevelMeter>; 2] {
        &self.effect_meters
    }
    pub fn master_settings(&self) -> Arc<RwLock<TrackSettings>> {
        self.master_settings.clone()
    }
    pub fn set_vst_callback(&self, callback: Option<VstProcessCallback>) {
        let previous = std::mem::replace(&mut *self.effect.lock(), callback);
        drop(previous);
    }
    pub fn requested(&self) -> bool {
        self.session.is_some()
    }
    pub fn state(&self) -> EngineState {
        let has = |input| self.routes.values().any(|track| track.input == input);
        if !has(true) {
            return EngineState::NeedsInput;
        }
        if !has(false) {
            return EngineState::NeedsOutput;
        }
        let offline = [true, false].into_iter().any(|input| {
            self.routes
                .values()
                .filter(|track| track.input == input)
                .all(|track| matches!(*track.connection.read(), Connection::Offline(_)))
        });
        if !self.requested() {
            return if offline {
                EngineState::Offline
            } else {
                EngineState::Ready
            };
        }
        let working = |input| {
            self.routes
                .values()
                .any(|track| track.input == input && track.has_callback())
        };
        if working(true) && working(false) {
            return EngineState::Listening;
        }
        if offline {
            EngineState::Offline
        } else {
            EngineState::Starting
        }
    }
    pub fn put(&mut self, track: RouteTrack) {
        if let Some(session) = &self.session {
            let _ = session.commands.send(Command::Put(track.clone()));
        } else {
            *track.connection.write() = Connection::Idle;
        }
        self.routes.insert(track.key.clone(), track);
    }
    pub fn remove(&mut self, key: &str) {
        self.routes.remove(key);
        if matches!(
            self.state(),
            EngineState::NeedsInput | EngineState::NeedsOutput
        ) {
            self.stop();
        } else if let Some(session) = &self.session {
            let _ = session.commands.send(Command::Remove(key.into()));
        }
    }
    pub fn retry(&self) {
        if let Some(session) = &self.session {
            let _ = session.commands.send(Command::Refresh);
        }
    }
    pub fn change_format(
        &mut self,
        rate: u32,
        block: usize,
        effect: Option<VstProcessCallback>,
    ) -> Result<(), String> {
        if !(8000..=384000).contains(&rate) || !(16..=8192).contains(&block) {
            return Err("引擎格式超出支持范围".into());
        }
        if let Some(session) = &self.session {
            let (reply, result) = mpsc::channel();
            session
                .commands
                .send(Command::Format(rate, block, effect, reply))
                .map_err(|_| "音频控制线程已停止")?;
            result.recv().map_err(|_| "未收到格式变更结果")??;
        } else if effect.is_some() {
            self.set_vst_callback(effect);
        }
        self.rate = rate;
        self.block = block;
        Ok(())
    }
    pub fn start(&mut self) {
        self.start_with(open_stream);
    }
    fn start_with<S: 'static>(
        &mut self,
        open: impl Fn(&RouteTrack, &thread::Thread, u32, usize) -> Result<(S, Pipe, StreamFormat), String>
            + Send
            + 'static,
    ) {
        if self.requested() || !matches!(self.state(), EngineState::Ready | EngineState::Offline) {
            return;
        }
        let (commands, receive) = mpsc::channel();
        let graph = Arc::new(Mutex::new(Graph::new(self.rate)));
        let running = Arc::new(AtomicBool::new(true));
        let (rate, block) = (self.rate, self.block);
        let (meter, master, effect) = (
            self.master_meter(),
            self.master_settings(),
            self.effect.clone(),
        );
        let (mix_graph, mix_running) = (graph.clone(), running.clone());
        let active_effect = effect.clone();
        let [send_meter, return_meter] = self.effect_meters.clone();
        let mixer = thread::spawn(move || {
            let mut bus = vec![0.0; block * 2];
            let mut ramp = GainRamp::default();
            let mut meter_writer = crate::meter::MeterWriter::default();
            let mut send_writer = crate::meter::MeterWriter::default();
            let mut return_writer = crate::meter::MeterWriter::default();
            let mut bus_has_levels = false;
            while mix_running.load(Ordering::Acquire) {
                let mut graph = mix_graph.lock();
                if let Some(next) = graph.new_bus.take() {
                    bus = next;
                    ramp = GainRamp::default();
                    meter.reset();
                    send_meter.reset();
                    return_meter.reset();
                    meter_writer = Default::default();
                    send_writer = Default::default();
                    return_writer = Default::default();
                    bus_has_levels = false;
                }
                if !graph.needs_block() {
                    if bus_has_levels && !graph.has_reference_output() {
                        meter.reset();
                        send_meter.reset();
                        return_meter.reset();
                        meter_writer = Default::default();
                        send_writer = Default::default();
                        return_writer = Default::default();
                        bus_has_levels = false;
                    }
                    drop(graph);
                    thread::park_timeout(Duration::from_millis(100));
                    continue;
                }
                bus.fill(0.0);
                graph.mix_inputs(&mut bus);
                send_writer.process_frames(&send_meter, bus.as_chunks::<2>().0.iter().copied());
                let frames = bus.len() / 2;
                if let Some(callback) = effect.lock().as_mut() {
                    callback(&mut bus, frames);
                }
                return_writer.process_frames(&return_meter, bus.as_chunks::<2>().0.iter().copied());
                ramp.apply(
                    &mut bus,
                    Mixer::gains(&master.read(), false),
                    graph.rate as usize / 200,
                );
                Mixer::soft_limit(&mut bus);
                meter_writer.process_frames(&meter, bus.as_chunks::<2>().0.iter().copied());
                bus_has_levels = true;
                graph.send_outputs(&bus);
            }
        });
        let tracks = self.routes.clone();
        for track in tracks.values() {
            *track.connection.write() = Connection::Opening;
        }
        let control = thread::spawn(move || {
            let (mut rate, mut block) = (rate, block);
            let clock = mixer.thread().clone();
            let mut devices = BTreeMap::new();
            for (key, track) in tracks {
                devices.insert(key, DeviceSlot::new(track));
            }
            #[cfg(windows)]
            let notifications = crate::notifications::EndpointNotifications::new();
            let mut check = true;
            let mut last_check = Instant::now();
            loop {
                #[cfg(windows)]
                {
                    check |= notifications.take_changed();
                }
                if last_check.elapsed() > Duration::from_secs(5) {
                    check = true;
                }
                if check {
                    last_check = Instant::now();
                }
                for device in devices.values_mut() {
                    device.service(
                        &graph,
                        &clock,
                        (rate, block),
                        check,
                        &open,
                        endpoint_current,
                    );
                }
                check = false;
                match receive.recv_timeout(Duration::from_millis(150)) {
                    Ok(Command::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Ok(Command::Refresh) => {
                        check = true;
                        for slot in devices.values_mut() {
                            slot.next_try = Instant::now();
                        }
                    }
                    Ok(Command::Format(next_rate, next_block, next_effect, reply)) => {
                        let pipelines = devices
                            .values()
                            .filter_map(|slot| {
                                let Connection::Open(format) = slot.route.connection.read().clone()
                                else {
                                    return None;
                                };
                                Some((
                                    slot.route.key.clone(),
                                    Pipeline::new(
                                        &slot.route,
                                        format.stats,
                                        next_rate,
                                        format.rate,
                                        format.channels,
                                        next_block,
                                    ),
                                ))
                            })
                            .collect();
                        let bus = vec![0.0; next_block * 2];
                        let mut graph = graph.lock();
                        let result = graph.reconfigure(pipelines, next_rate, bus);
                        let mut previous = None;
                        if result.is_ok() {
                            if next_effect.is_some() {
                                previous =
                                    std::mem::replace(&mut *active_effect.lock(), next_effect);
                            }
                            (rate, block) = (next_rate, next_block);
                            clock.unpark();
                        }
                        drop(graph);
                        drop(previous);
                        let _ = reply.send(result);
                    }
                    Ok(Command::Put(track)) => {
                        if let Some(mut old) = devices.remove(&track.key) {
                            old.close(&graph);
                        }
                        *track.connection.write() = Connection::Opening;
                        devices.insert(track.key.clone(), DeviceSlot::new(track));
                    }
                    Ok(Command::Remove(key)) => {
                        if let Some(mut old) = devices.remove(&key) {
                            old.close(&graph);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
            running.store(false, Ordering::Release);
            clock.unpark();
            let _ = mixer.join();
            for slot in devices.values_mut() {
                slot.close(&graph);
            }
        });
        self.session = Some(Session { commands, control });
    }
    pub fn stop(&mut self) {
        if let Some(session) = self.session.take() {
            let _ = session.commands.send(Command::Stop);
            let _ = session.control.join();
        }
        for track in self.routes.values() {
            track.meter.reset();
            if let Some(meter) = &track.mixed_input_meter {
                meter.reset();
            }
        }
        self.master_meter.reset();
        for meter in &self.effect_meters {
            meter.reset();
        }
    }
}

struct DeviceSlot<S> {
    route: RouteTrack,
    stream: Option<S>,
    next_try: Instant,
    delay: Duration,
    last_callback: (u64, Instant),
}

impl<S> DeviceSlot<S> {
    fn new(route: RouteTrack) -> Self {
        Self {
            route,
            stream: None,
            next_try: Instant::now(),
            delay: Duration::from_millis(250),
            last_callback: (0, Instant::now()),
        }
    }
    fn close(&mut self, graph: &Mutex<Graph>) {
        graph.lock().remove(&self.route.key);
        self.stream.take();
        self.route.meter.reset();
        if let Some(meter) = &self.route.mixed_input_meter {
            meter.reset();
        }
        let mut connection = self.route.connection.write();
        if !matches!(*connection, Connection::Offline(_)) {
            *connection = Connection::Idle;
        }
    }
    fn service(
        &mut self,
        graph: &Mutex<Graph>,
        clock: &thread::Thread,
        (rate, block): (u32, usize),
        check: bool,
        open: &impl Fn(
            &RouteTrack,
            &thread::Thread,
            u32,
            usize,
        ) -> Result<(S, Pipe, StreamFormat), String>,
        current: impl Fn(&RouteTrack, &StreamFormat) -> bool,
    ) {
        let route = &self.route;
        if self.stream.is_some() {
            let stale = match &*route.connection.read() {
                Connection::Open(format) => {
                    let count = format.stats.callbacks.load(Ordering::Acquire);
                    if count != self.last_callback.0 {
                        self.last_callback = (count, Instant::now());
                    }
                    let stalled = route.info.device_type != crate::device::DeviceType::Loopback
                        && self.last_callback.1.elapsed() > Duration::from_secs(2);
                    format.stats.failed.load(Ordering::Acquire)
                        || stalled
                        || (check && !current(route, format))
                }
                _ => true,
            };
            if !stale {
                return;
            }
            self.close(graph);
            self.next_try = Instant::now();
        }
        if Instant::now() < self.next_try && !check {
            return;
        }
        match open(&self.route, clock, rate, block) {
            Ok((stream, pipe, format)) => {
                let mut graph = graph.lock();
                match pipe {
                    Pipe::Input(input) => {
                        graph.inputs.insert(self.route.key.clone(), input);
                    }
                    Pipe::Output(output) => {
                        graph.outputs.insert(self.route.key.clone(), output);
                    }
                }
                *self.route.connection.write() = Connection::Open(format);
                self.stream = Some(stream);
                self.last_callback = (0, Instant::now());
                self.delay = Duration::from_millis(250);
                clock.unpark();
            }
            Err(error) => {
                *self.route.connection.write() = Connection::Offline(error);
                self.next_try = Instant::now() + self.delay;
                self.delay = (self.delay * 2).min(Duration::from_secs(5));
            }
        }
    }
}

fn endpoint_current(route: &RouteTrack, format: &StreamFormat) -> bool {
    DeviceManager::resolve(&route.info).is_some_and(|device| {
        let default = if route.info.device_type.capture() {
            device.default_input_config()
        } else {
            device.default_output_config()
        };
        device
            .id()
            .is_ok_and(|id| id.to_string() == format.endpoint)
            && default.is_ok_and(|value| {
                (value.sample_rate(), value.channels(), value.sample_format())
                    == format.shared_format
            })
    })
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring_buffer::{AudioConsumer, AudioProducer, AudioRingBuffer};
    use crate::routing::{tests::track, InputPipe, OutputPipe, Pipeline};
    enum Port {
        In(AudioProducer),
        Out(AudioConsumer),
    }
    fn wait_until(mut test: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !test() {
            assert!(Instant::now() < deadline, "audio worker timed out");
            thread::sleep(Duration::from_millis(2));
        }
    }
    fn audio_ports(
        send: mpsc::Sender<(Port, Arc<StreamStats>, thread::Thread)>,
    ) -> impl Fn(&RouteTrack, &thread::Thread, u32, usize) -> Result<((), Pipe, StreamFormat), String>
           + Clone {
        move |route, clock, rate, block| {
            let stats = Arc::new(StreamStats::default());
            let format = StreamFormat {
                endpoint: route.key.clone(),
                rate,
                channels: 2,
                sample: cpal::SampleFormat::F32,
                buffer_frames: None,
                stats: stats.clone(),
                shared_format: (rate, 2, cpal::SampleFormat::F32),
            };
            let path = Pipeline::new(route, stats.clone(), rate, rate, 2, block);
            let (writer, reader) = AudioRingBuffer::create(8192);
            let (port, pipe) = if route.input {
                (Port::In(writer), Pipe::Input(InputPipe::new(path, reader)))
            } else {
                (
                    Port::Out(reader),
                    Pipe::Output(OutputPipe::new(path, writer, 4096)),
                )
            };
            send.send((port, stats, clock.clone())).unwrap();
            Ok(((), pipe, format))
        }
    }

    #[test]
    fn stop_releases_ports_and_restart_has_no_old_marker() {
        let mut engine = AudioEngine::new(48000, 64);
        engine.start();
        assert_eq!(engine.state(), EngineState::NeedsInput);
        assert!(!engine.requested());
        engine.put(track("in", true));
        engine.put(track("out", false));
        let (send, receive) = mpsc::channel();
        let factory = audio_ports(send);
        let mut previous = Vec::new();
        for pass in 0..2 {
            engine.start_with(factory.clone());
            let (Port::In(mut input), input_stats, _) =
                receive.recv_timeout(Duration::from_secs(3)).unwrap()
            else {
                panic!()
            };
            let (Port::Out(mut output), output_stats, clock) =
                receive.recv_timeout(Duration::from_secs(3)).unwrap()
            else {
                panic!()
            };
            assert_eq!(engine.state(), EngineState::Starting);
            let marker = if pass == 0 { 0.4 } else { 0.0 };
            input_stats.callbacks.store(1, Ordering::Release);
            output_stats.callbacks.store(1, Ordering::Release);
            let mut peak = 0.0_f32;
            for _ in 0..12 {
                for _ in 0..96 {
                    input.push([marker; 2]).unwrap();
                }
                clock.unpark();
                wait_until(|| output.slots() >= 64);
                for _ in 0..64 {
                    peak = peak.max(output.pop().unwrap()[0]);
                }
            }
            assert_eq!(engine.state(), EngineState::Listening);
            if pass == 0 {
                assert!(peak > 0.2);
                let meter = engine.master_meter();
                let before = meter.reset_count();
                let stages = engine
                    .effect_meters()
                    .each_ref()
                    .map(|probe| probe.reset_count());
                output_stats.failed.store(true, Ordering::Release);
                clock.unpark();
                wait_until(|| meter.reset_count() != before);
                wait_until(|| {
                    engine
                        .effect_meters()
                        .iter()
                        .zip(stages)
                        .all(|(probe, before)| probe.reset_count() != before)
                });
                assert_eq!(meter.take_display_levels().peak_l, 0.0);
                for probe in engine.effect_meters() {
                    assert_eq!(probe.take_display_levels().peak_l, 0.0);
                }
            } else {
                assert_eq!(peak, 0.0);
            }
            engine.stop();
            assert_eq!(engine.state(), EngineState::Ready);
            assert!(input.is_abandoned() && output.is_abandoned());
            assert_eq!(engine.master_meter().get_levels().peak_l, 0.0);
            for _ in 0..64 {
                let _ = input.push([0.4; 2]);
            }
            previous.push(input);
        }
    }

    #[test]
    fn route_probe_tracks_the_fader_and_effect_return_survives_silent_send() {
        let mut engine = AudioEngine::new(48000, 64);
        let route = track("in", true);
        route.settings.write().gain = 0.5;
        engine.put(route.clone());
        engine.put(track("out", false));
        engine.master_settings().write().mute = true;
        let tail_enabled = Arc::new(AtomicBool::new(true));
        let active_tail = tail_enabled.clone();
        engine.set_vst_callback(Some(Box::new(move |bus, _| {
            if active_tail.load(Ordering::Acquire) {
                for sample in bus {
                    *sample = *sample * 0.5 + 0.125;
                }
            }
        })));
        let (send, receive) = mpsc::channel();
        engine.start_with(audio_ports(send));
        let (Port::In(mut input), input_stats, _) =
            receive.recv_timeout(Duration::from_secs(3)).unwrap()
        else {
            panic!()
        };
        let (Port::Out(mut output), output_stats, clock) =
            receive.recv_timeout(Duration::from_secs(3)).unwrap()
        else {
            panic!()
        };
        input_stats.callbacks.store(1, Ordering::Release);
        output_stats.callbacks.store(1, Ordering::Release);
        let master_meter = engine.master_meter();
        let mut pump = |sample| {
            for _ in 0..24 {
                for _ in 0..64 {
                    input.push([sample; 2]).unwrap();
                }
                clock.unpark();
                wait_until(|| output.slots() >= 64);
                for _ in 0..64 {
                    output.pop().unwrap();
                }
            }
        };
        let [send, returned] = engine.effect_meters();
        pump(0.75);
        assert!((route.route_meter().get_levels().rms_l - 0.375).abs() < 0.001);
        assert!((send.get_levels().rms_l - 0.375).abs() < 0.001);
        assert!((returned.get_levels().rms_l - 0.3125).abs() < 0.001);
        assert_eq!(master_meter.get_levels().peak_l, 0.0);

        pump(0.0);
        assert!(send.get_levels().peak_l < 0.001);
        assert!((returned.get_levels().rms_l - 0.125).abs() < 0.001);
        tail_enabled.store(false, Ordering::Release);
        pump(0.0);
        assert!(returned.get_levels().peak_l < 0.001);
        engine.stop();
        assert_eq!(route.route_meter().get_levels().peak_l, 0.0);
    }

    #[test]
    fn default_change_disconnect_and_resume_preserve_fixed_route() {
        use std::cell::Cell;
        let endpoint = Cell::new("speaker-a");
        let fixed_online = Cell::new(true);
        let mut default_route = track("default", false);
        default_route.info.device_type = crate::device::DeviceType::DefaultOutput;
        let mut follow = DeviceSlot::new(default_route);
        let mut fixed = DeviceSlot::new(track("speaker-a", false));
        let resolve = |route: &RouteTrack| {
            if route.info.device_type.follows_default() {
                Some(endpoint.get())
            } else {
                fixed_online.get().then_some("speaker-a")
            }
        };
        let open = |route: &RouteTrack, _: &thread::Thread, rate, block| {
            let endpoint = resolve(route).ok_or("设备离线")?.to_owned();
            let stats = Arc::new(StreamStats::default());
            stats.callbacks.store(1, Ordering::Relaxed);
            let format = StreamFormat {
                endpoint,
                rate,
                channels: 2,
                sample: cpal::SampleFormat::F32,
                buffer_frames: None,
                stats: stats.clone(),
                shared_format: (rate, 2, cpal::SampleFormat::F32),
            };
            let path = Pipeline::new(route, stats, rate, rate, 2, block);
            let (writer, reader) = AudioRingBuffer::create(8192);
            Ok((
                reader,
                Pipe::Output(OutputPipe::new(path, writer, 4096)),
                format,
            ))
        };
        let graph = Mutex::new(Graph::new(48000));
        let service = |slot: &mut DeviceSlot<AudioConsumer>| {
            slot.service(
                &graph,
                &thread::current(),
                (48000, 256),
                true,
                &open,
                |route, format| resolve(route) == Some(format.endpoint.as_str()),
            )
        };
        let actual = |slot: &DeviceSlot<AudioConsumer>| match &*slot.route.connection.read() {
            Connection::Open(format) => format.clone(),
            _ => panic!("expected an open endpoint"),
        };
        service(&mut fixed);
        service(&mut follow);
        let original = actual(&fixed);
        endpoint.set("speaker-b");
        service(&mut fixed);
        service(&mut follow);
        let followed = actual(&follow);
        assert_eq!(followed.endpoint, "speaker-b");
        assert!(Arc::ptr_eq(&actual(&fixed).stats, &original.stats));
        fixed_online.set(false);
        service(&mut fixed);
        service(&mut follow);
        assert!(matches!(
            *fixed.route.connection.read(),
            Connection::Offline(_)
        ));
        assert!(Arc::ptr_eq(&actual(&follow).stats, &followed.stats));
        fixed_online.set(true);
        service(&mut fixed);
        assert_eq!(actual(&fixed).endpoint, "speaker-a");
        assert!(!Arc::ptr_eq(&actual(&fixed).stats, &original.stats));
        follow.last_callback = (1, Instant::now() - Duration::from_secs(4));
        service(&mut follow);
        assert!(!Arc::ptr_eq(&actual(&follow).stats, &followed.stats));
        assert_eq!(graph.lock().outputs.len(), 2);
    }
}
