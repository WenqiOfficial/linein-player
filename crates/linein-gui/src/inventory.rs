use crate::config::{AppConfig, ConfigManager};
use eframe::egui;
use linein_core::device::{AudioDeviceInfo, DeviceManager};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};
use vst_host::{
    rack::RackPreset,
    scanner::{ScannedPlugin, VstScanner},
};

#[derive(Default)]
pub struct Catalog {
    pub inputs: Vec<AudioDeviceInfo>,
    pub outputs: Vec<AudioDeviceInfo>,
}
impl Catalog {
    fn read() -> Self {
        let outputs = DeviceManager::list_output_devices();
        let mut inputs = DeviceManager::list_input_devices();
        inputs.extend(DeviceManager::loopbacks(&outputs));
        Self { inputs, outputs }
    }
    pub fn devices(&self, input: bool) -> &[AudioDeviceInfo] {
        if input {
            &self.inputs
        } else {
            &self.outputs
        }
    }
}

pub enum Work {
    Refresh,
    Scan(Vec<PathBuf>),
    Save(Box<AppConfig>),
    Presets,
    SavePreset(String, RackPreset),
    LoadPreset(PathBuf),
    Stop,
}
pub enum Event {
    Devices(Catalog),
    Plugins(Vec<ScannedPlugin>, Vec<String>),
    Saved(Result<(), String>),
    Presets(Vec<(String, PathBuf)>),
    PresetSaved(Result<(), String>),
    PresetLoaded(Result<RackPreset, String>),
}
pub struct Background {
    tx: Sender<Work>,
    pub events: Receiver<Event>,
    join: Option<thread::JoinHandle<()>>,
}
impl Background {
    pub fn new(ctx: egui::Context) -> Self {
        Self::with_config_file(ctx, ConfigManager::config_file())
    }
    pub(super) fn with_config_file(ctx: egui::Context, config_file: PathBuf) -> Self {
        let (tx, commands) = mpsc::channel();
        let (send, events) = mpsc::channel();
        let join = thread::spawn(move || {
            let presets_dir = config_file.with_file_name("presets");
            let notifications = linein_core::notifications::EndpointNotifications::new();
            let publish = |event| {
                let _ = send.send(event);
                ctx.request_repaint();
            };
            publish(Event::Devices(Catalog::read()));
            loop {
                if notifications.take_changed() {
                    publish(Event::Devices(Catalog::read()));
                }
                match commands.recv_timeout(Duration::from_millis(350)) {
                    Ok(Work::Refresh) => publish(Event::Devices(Catalog::read())),
                    Ok(Work::Scan(paths)) => {
                        let (plugins, errors) = VstScanner::scan_with_errors(&paths);
                        publish(Event::Plugins(plugins, errors));
                    }
                    Ok(Work::Save(config)) => {
                        publish(Event::Saved(ConfigManager::save_at(&config_file, &config)))
                    }
                    Ok(Work::Presets) => {
                        publish(Event::Presets(ConfigManager::list_presets(&presets_dir)))
                    }
                    Ok(Work::SavePreset(name, preset)) => {
                        publish(Event::PresetSaved(
                            ConfigManager::save_preset(&presets_dir, &name, &preset).map(|_| ()),
                        ));
                        publish(Event::Presets(ConfigManager::list_presets(&presets_dir)));
                    }
                    Ok(Work::LoadPreset(path)) => {
                        publish(Event::PresetLoaded(ConfigManager::load_preset(&path)))
                    }
                    Ok(Work::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        });
        Self {
            tx,
            events,
            join: Some(join),
        }
    }
    pub fn send(&self, work: Work) {
        let _ = self.tx.send(work);
    }
    pub fn finish(&mut self) {
        self.send(Work::Stop);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}
impl Drop for Background {
    fn drop(&mut self) {
        self.finish();
    }
}
