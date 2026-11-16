use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use cpal::traits::{DeviceTrait, StreamTrait};
use parking_lot::{Mutex, RwLock};

use crate::device::{AudioDeviceInfo, DeviceManager, DeviceType};
use crate::meter::LevelMeter;
use crate::mixer::{Mixer, TrackSettings};
use crate::resampler::AudioResampler;
use crate::ring_buffer::{push_samples, AudioConsumer, AudioProducer, AudioRingBuffer};

pub type VstProcessCallback = Box<dyn FnMut(&mut [f32], usize) + Send + 'static>;

pub struct ActiveInputTrack {
    pub info: AudioDeviceInfo,
    pub settings: Arc<RwLock<TrackSettings>>,
    pub meter: Arc<LevelMeter>,
    consumer: Mutex<AudioConsumer>,
    resampler: Mutex<AudioResampler>,
}

pub struct ActiveOutputTrack {
    pub info: AudioDeviceInfo,
    pub settings: Arc<RwLock<TrackSettings>>,
    pub meter: Arc<LevelMeter>,
    pub current_sample_rate: u32,
    pub current_buffer_size: usize,
    producer: Mutex<AudioProducer>,
    resampler: Mutex<AudioResampler>,
}

pub struct AudioEngine {
    master_rate: u32,
    buffer_size: usize,
    input_tracks: Arc<RwLock<HashMap<String, ActiveInputTrack>>>,
    output_tracks: Arc<RwLock<HashMap<String, ActiveOutputTrack>>>,
    input_streams: HashMap<String, cpal::Stream>,
    output_streams: HashMap<String, cpal::Stream>,
    master_meter: Arc<LevelMeter>,
    master_settings: Arc<RwLock<TrackSettings>>,
    running: Arc<AtomicBool>,
    worker_handle: Option<JoinHandle<()>>,
    vst_callback: Arc<Mutex<Option<VstProcessCallback>>>,
}

impl AudioEngine {
    pub fn new(master_rate: u32, buffer_size: usize) -> Self {
        Self {
            master_rate,
            buffer_size,
            input_tracks: Arc::new(RwLock::new(HashMap::new())),
            output_tracks: Arc::new(RwLock::new(HashMap::new())),
            input_streams: HashMap::new(),
            output_streams: HashMap::new(),
            master_meter: LevelMeter::new(),
            master_settings: Arc::new(RwLock::new(TrackSettings::default())),
            running: Arc::new(AtomicBool::new(false)),
            worker_handle: None,
            vst_callback: Arc::new(Mutex::new(None)),
        }
    }

    pub fn master_meter(&self) -> Arc<LevelMeter> {
        self.master_meter.clone()
    }

    pub fn master_settings(&self) -> Arc<RwLock<TrackSettings>> {
        self.master_settings.clone()
    }

    pub fn set_vst_callback(&self, cb: Option<VstProcessCallback>) {
        *self.vst_callback.lock() = cb;
    }

    pub fn set_master_format(&mut self, master_rate: u32, buffer_size: usize) {
        self.master_rate = master_rate;
        self.buffer_size = buffer_size;
    }

    /// Add and start an input track (Microphone, Line-in, or Loopback)
    pub fn add_input(
        &mut self,
        info: AudioDeviceInfo,
    ) -> Result<(Arc<LevelMeter>, Arc<RwLock<TrackSettings>>), String> {
        if let Some(existing) = self.input_tracks.read().get(&info.id) {
            return Ok((existing.meter.clone(), existing.settings.clone()));
        }

        let device = DeviceManager::find_device(info.device_type.clone(), &info.name)
            .ok_or_else(|| format!("Could not find audio device: {}", info.name))?;

        let (mut prod, cons) = AudioRingBuffer::create(96000 * 2);
        let meter = LevelMeter::new();
        let meter_clone = meter.clone();

        let stream_config = match info.device_type {
            DeviceType::DefaultInput | DeviceType::Input => device
                .default_input_config()
                .map_err(|e| format!("Failed to get default input config: {}", e))?,
            DeviceType::DefaultOutput | DeviceType::Output | DeviceType::Loopback => device
                .default_output_config()
                .map_err(|e| format!("Failed to get default output config for loopback: {}", e))?,
        };

        let channels = stream_config.channels();
        let sample_rate = stream_config.sample_rate().0;
        let cpal_config: cpal::StreamConfig = stream_config.into();

        let err_fn = |err| log::error!("Input stream error: {:?}", err);
        let stream = device
            .build_input_stream(
                &cpal_config,
                move |data: &[f32], _: &_| {
                    if channels == 1 {
                        for &sample in data {
                            let _ = prod.push(sample);
                            let _ = prod.push(sample);
                        }
                        meter_clone.process_interleaved_stereo(data);
                    } else {
                        meter_clone.process_interleaved_stereo(data);
                        push_samples(&mut prod, data);
                    }
                },
                err_fn,
                None,
            )
            .map_err(|e| format!("Failed to build input stream: {}", e))?;

        stream.play().map_err(|e| format!("Failed to start input stream: {}", e))?;

        let resampler = AudioResampler::new(sample_rate, self.master_rate, 2, self.buffer_size);
        let settings = Arc::new(RwLock::new(TrackSettings::default()));
        let track = ActiveInputTrack {
            info: info.clone(),
            settings: settings.clone(),
            meter: meter.clone(),
            consumer: Mutex::new(cons),
            resampler: Mutex::new(resampler),
        };

        self.input_streams.insert(info.id.clone(), stream);
        self.input_tracks.write().insert(info.id.clone(), track);
        Ok((meter, settings))
    }

    /// Remove an input track
    pub fn remove_input(&mut self, id: &str) {
        self.input_streams.remove(id);
        self.input_tracks.write().remove(id);
    }

    /// Add and start an output track with optional per-device sample rate and buffer size
    pub fn add_output(
        &mut self,
        info: AudioDeviceInfo,
    ) -> Result<(Arc<LevelMeter>, Arc<RwLock<TrackSettings>>), String> {
        self.add_output_with_config(info, None, None)
    }

    /// Add and start an output track with explicit per-device sample rate and buffer size
    pub fn add_output_with_config(
        &mut self,
        info: AudioDeviceInfo,
        custom_sample_rate: Option<u32>,
        custom_buffer_size: Option<usize>,
    ) -> Result<(Arc<LevelMeter>, Arc<RwLock<TrackSettings>>), String> {
        if let Some(existing) = self.output_tracks.read().get(&info.id) {
            return Ok((existing.meter.clone(), existing.settings.clone()));
        }

        let device = DeviceManager::find_device(info.device_type.clone(), &info.name)
            .ok_or_else(|| format!("Could not find audio device: {}", info.name))?;

        let (prod, mut cons) = AudioRingBuffer::create(96000 * 2);
        let meter = LevelMeter::new();
        let meter_clone = meter.clone();

        let default_config = device
            .default_output_config()
            .map_err(|e| format!("Failed to get default output config: {}", e))?;

        let channels = default_config.channels();
        let mut sample_rate = custom_sample_rate.unwrap_or_else(|| default_config.sample_rate().0);
        let buffer_size = custom_buffer_size.unwrap_or(self.buffer_size);

        let mut cpal_config = cpal::StreamConfig {
            channels,
            sample_rate: cpal::SampleRate(sample_rate),
            buffer_size: cpal::BufferSize::Default,
        };

        let err_fn = |err| log::error!("Output stream error: {:?}", err);

        // Try building with specified sample rate, fallback to default if device rejects custom
        let stream = match device.build_output_stream(
            &cpal_config,
            move |data: &mut [f32], _: &_| {
                if channels == 1 {
                    for sample in data.iter_mut() {
                        let l = cons.pop().unwrap_or(0.0);
                        let _r = cons.pop().unwrap_or(0.0);
                        *sample = l;
                    }
                    meter_clone.process_interleaved_stereo(data);
                } else if channels == 2 {
                    for sample in data.iter_mut() {
                        *sample = cons.pop().unwrap_or(0.0);
                    }
                    meter_clone.process_interleaved_stereo(data);
                } else {
                    for frame in data.chunks_exact_mut(channels as usize) {
                        let l = cons.pop().unwrap_or(0.0);
                        let r = cons.pop().unwrap_or(0.0);
                        frame[0] = l;
                        frame[1] = r;
                        for s in &mut frame[2..] {
                            *s = 0.0;
                        }
                    }
                    meter_clone.process_interleaved_stereo(data);
                }
            },
            err_fn,
            None,
        ) {
            Ok(s) => s,
            Err(_) => {
                // Fallback to native default config
                sample_rate = default_config.sample_rate().0;
                cpal_config = default_config.into();
                device
                    .build_output_stream(
                        &cpal_config,
                        move |data: &mut [f32], _: &_| {
                            for sample in data.iter_mut() {
                                *sample = 0.0;
                            }
                        },
                        err_fn,
                        None,
                    )
                    .map_err(|e| format!("Device failed to open stream: {}", e))?
            }
        };

        stream.play().map_err(|e| format!("Failed to start output stream: {}", e))?;

        let resampler = AudioResampler::new(self.master_rate, sample_rate, 2, buffer_size);
        let settings = Arc::new(RwLock::new(TrackSettings::default()));
        let track = ActiveOutputTrack {
            info: info.clone(),
            settings: settings.clone(),
            meter: meter.clone(),
            current_sample_rate: sample_rate,
            current_buffer_size: buffer_size,
            producer: Mutex::new(prod),
            resampler: Mutex::new(resampler),
        };

        self.output_streams.insert(info.id.clone(), stream);
        self.output_tracks.write().insert(info.id.clone(), track);
        Ok((meter, settings))
    }

    /// Reconfigure an active output track's sample rate and buffer size on the fly
    pub fn update_output_format(&mut self, id: &str, sample_rate: u32, buffer_size: usize) -> Result<(), String> {
        let info = {
            let tracks = self.output_tracks.read();
            let track = tracks.get(id).ok_or("Track not found")?;
            track.info.clone()
        };

        let settings_state = {
            let tracks = self.output_tracks.read();
            tracks.get(id).map(|t| t.settings.read().clone()).unwrap_or_default()
        };

        // Remove old stream
        self.remove_output(id);

        // Add with new format
        let (_, settings_arc) = self.add_output_with_config(info, Some(sample_rate), Some(buffer_size))?;
        *settings_arc.write() = settings_state;
        Ok(())
    }

    /// Remove an output track
    pub fn remove_output(&mut self, id: &str) {
        self.output_streams.remove(id);
        self.output_tracks.write().remove(id);
    }

    /// Start the master processing loop
    pub fn start(&mut self) {
        if self.running.load(Ordering::SeqCst) {
            return;
        }

        self.running.store(true, Ordering::SeqCst);
        let running = self.running.clone();
        let inputs_arc = self.input_tracks.clone();
        let outputs_arc = self.output_tracks.clone();
        let master_meter = self.master_meter.clone();
        let master_settings = self.master_settings.clone();
        let vst_cb_arc = self.vst_callback.clone();
        let buffer_size = self.buffer_size;
        let master_rate = self.master_rate;

        let block_duration_us = (buffer_size as u64 * 1_000_000) / (master_rate as u64);
        let sleep_duration = Duration::from_micros(block_duration_us.max(2000) * 8 / 10);

        self.worker_handle = Some(thread::spawn(move || {
            let mut master_buffer = vec![0.0f32; buffer_size * 2];
            let mut temp_input_raw = vec![0.0f32; buffer_size * 2];
            let mut temp_resampled = Vec::with_capacity(buffer_size * 4);
            let mut temp_out_resampled = Vec::with_capacity(buffer_size * 4);

            while running.load(Ordering::Relaxed) {
                Mixer::clear(&mut master_buffer);

                // Check solo
                let any_input_solo = {
                    let inputs = inputs_arc.read();
                    inputs.values().any(|t| t.settings.read().solo)
                };

                // 1. Pull & Mix from all active inputs
                {
                    let inputs = inputs_arc.read();
                    for (_id, track) in inputs.iter() {
                        let settings = track.settings.read().clone();
                        if any_input_solo && !settings.solo {
                            continue;
                        }

                        let mut read_count = 0;
                        {
                            let mut consumer = track.consumer.lock();
                            for s in temp_input_raw.iter_mut() {
                                if let Ok(sample) = consumer.pop() {
                                    *s = sample;
                                    read_count += 1;
                                } else {
                                    break;
                                }
                            }
                        }

                        if read_count > 0 {
                            temp_resampled.clear();
                            {
                                let mut resampler = track.resampler.lock();
                                resampler.resample_interleaved(
                                    &temp_input_raw[..read_count],
                                    &mut temp_resampled,
                                );
                            }

                            Mixer::mix_track(
                                &mut master_buffer,
                                &temp_resampled,
                                &settings,
                            );
                        }
                    }
                }

                // 2. Apply VST Effect Rack Hook
                {
                    let mut vst_guard = vst_cb_arc.lock();
                    if let Some(cb) = vst_guard.as_mut() {
                        cb(&mut master_buffer, buffer_size);
                    }
                }

                // 3. Apply Master Settings & Limiter
                {
                    let master_set = master_settings.read().clone();
                    if master_set.mute {
                        Mixer::clear(&mut master_buffer);
                    } else if (master_set.gain - 1.0).abs() > 0.001 {
                        for s in master_buffer.iter_mut() {
                            *s *= master_set.gain;
                        }
                    }
                    Mixer::soft_limit(&mut master_buffer);
                    master_meter.process_interleaved_stereo(&master_buffer);
                }

                // 4. Distribute to all active outputs
                {
                    let outputs = outputs_arc.read();
                    for (_id, track) in outputs.iter() {
                        let settings = track.settings.read().clone();
                        if settings.mute || settings.gain <= 0.0 {
                            continue;
                        }

                        let gain = settings.gain;
                        temp_out_resampled.clear();
                        {
                            let mut resampler = track.resampler.lock();
                            resampler.resample_interleaved(
                                &master_buffer,
                                &mut temp_out_resampled,
                            );
                        }

                        if (gain - 1.0).abs() > 0.001 {
                            for s in temp_out_resampled.iter_mut() {
                                *s *= gain;
                            }
                        }

                        let mut producer = track.producer.lock();
                        push_samples(&mut producer, &temp_out_resampled);
                    }
                }

                thread::sleep(sleep_duration);
            }
        }));
    }

    /// Stop the engine
    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(handle) = self.worker_handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.stop();
    }
}
