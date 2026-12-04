use linein_core::device::{AudioDeviceInfo, DeviceOptions, DeviceType};
use linein_core::engine::RouteTrack;
use linein_core::mixer::TrackSettings;
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    path::{Path, PathBuf},
};
use vst_host::rack::RackPreset;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackConfig {
    #[serde(default)]
    pub track_id: String,
    pub id: String,
    pub name: String,
    pub device_type: String, // "Input", "Output", "Loopback", "DefaultInput", "DefaultOutput"
    pub gain: f32,
    pub pan: f32,
    pub mute: bool,
    #[serde(default)]
    pub solo: bool,
    #[serde(default)]
    pub custom_sample_rate: Option<u32>,
    #[serde(default)]
    pub custom_buffer_size: Option<usize>,
    #[serde(default)]
    pub channel_pair: usize,
}

impl TrackConfig {
    pub fn restore(&self, input: bool, catalog: &[AudioDeviceInfo]) -> RouteTrack {
        let device_type = match self.device_type.as_str() {
            "DefaultInput" => DeviceType::DefaultInput,
            "DefaultOutput" => DeviceType::DefaultOutput,
            "Loopback" => DeviceType::Loopback,
            _ if input => DeviceType::Input,
            _ => DeviceType::Output,
        };
        let saved = AudioDeviceInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            device_type,
            default_sample_rate: 0,
            channels: 0,
            is_default: false,
            supported_sample_rates: vec![],
        };
        let info = saved.match_saved(catalog).cloned().unwrap_or(saved);
        let key = if self.track_id.is_empty() {
            uuid::Uuid::new_v4().to_string()
        } else {
            self.track_id.clone()
        };
        RouteTrack::new(
            key,
            info,
            input,
            DeviceOptions {
                custom_sample_rate: self.custom_sample_rate,
                custom_buffer_size: self.custom_buffer_size,
                channel_pair: self.channel_pair,
            },
            TrackSettings {
                gain: self.gain,
                pan: self.pan,
                mute: self.mute,
                solo: input && self.solo,
            },
        )
    }
    pub fn snapshot(track: &RouteTrack) -> Self {
        let settings = track.settings.read();
        Self {
            track_id: track.key.clone(),
            id: track.info.id.clone(),
            name: track.info.name.clone(),
            device_type: format!("{:?}", track.info.device_type),
            gain: settings.gain,
            pan: settings.pan,
            mute: settings.mute,
            solo: settings.solo,
            custom_sample_rate: track.options.custom_sample_rate,
            custom_buffer_size: track.options.custom_buffer_size,
            channel_pair: track.options.channel_pair,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Animation {
    #[default]
    Reduced,
    Rich,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub version: u32,
    pub master_sample_rate: u32,
    pub buffer_size: usize,
    pub master_gain: f32,
    pub master_mute: bool,
    pub auto_start: bool,
    pub minimize_to_tray: bool,
    pub animation: Animation,
    #[serde(default = "default_enable_system_dirs")]
    pub enable_system_vst_dirs: bool,
    #[serde(default)]
    pub custom_vst_dirs: Vec<PathBuf>,
    pub inputs: Vec<TrackConfig>,
    pub outputs: Vec<TrackConfig>,
    pub vst_preset: Option<RackPreset>,
}

fn default_enable_system_dirs() -> bool {
    true
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: 2,
            master_sample_rate: 48000,
            buffer_size: 256,
            master_gain: 1.0,
            master_mute: false,
            auto_start: true,
            minimize_to_tray: true,
            animation: Animation::default(),
            enable_system_vst_dirs: true,
            custom_vst_dirs: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            vst_preset: None,
        }
    }
}

pub struct ConfigManager;

impl ConfigManager {
    pub fn config_dir() -> PathBuf {
        if let Some(app_data) = dirs::data_dir() {
            app_data.join("linein-player")
        } else {
            PathBuf::from("linein-player-data")
        }
    }

    pub fn config_file() -> PathBuf {
        Self::config_dir().join("config.json")
    }

    pub fn load_at(path: &Path) -> Result<AppConfig, String> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(AppConfig::default())
            }
            Err(error) => return Err(error.to_string()),
        };
        let config: AppConfig =
            serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        if config.version > 2
            || !(8000..=384000).contains(&config.master_sample_rate)
            || !(16..=8192).contains(&config.buffer_size)
        {
            return Err("配置版本或引擎格式不受支持".into());
        }
        Ok(config)
    }

    pub fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
        let dir = path.parent().ok_or("配置目录不存在")?;
        std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
        let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|error| error.to_string())?;
        serde_json::to_writer_pretty(&mut temp, value).map_err(|error| error.to_string())?;
        temp.flush()
            .and_then(|()| temp.as_file().sync_all())
            .map_err(|error| error.to_string())?;
        temp.persist(path).map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn save_at(path: &Path, config: &AppConfig) -> Result<(), String> {
        if path.exists() && Self::load_at(path).is_err() {
            let mut backup = tempfile::Builder::new()
                .prefix("config-recovery-")
                .suffix(".json")
                .tempfile_in(path.parent().ok_or("缺少配置目录")?)
                .map_err(|e| e.to_string())?;
            std::io::copy(
                &mut std::fs::File::open(path).map_err(|e| e.to_string())?,
                backup.as_file_mut(),
            )
            .map_err(|e| e.to_string())?;
            backup.as_file().sync_all().map_err(|e| e.to_string())?;
            backup.keep().map_err(|e| e.to_string())?;
        }
        Self::write_json(path, config)
    }

    pub fn save_preset(dir: &Path, name: &str, preset: &RackPreset) -> Result<PathBuf, String> {
        let filename = format!(
            "{}.json",
            name.replace(|c: char| !c.is_alphanumeric() && c != '_' && c != '-', "_")
        );
        let path = dir.join(filename);
        Self::write_json(&path, preset)?;
        Ok(path)
    }

    pub fn list_presets(dir: &Path) -> Vec<(String, PathBuf)> {
        let mut list = Vec::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().map(|e| e == "json").unwrap_or(false) {
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        list.push((stem.to_string(), path));
                    }
                }
            }
        }
        list.sort();
        list
    }

    pub fn load_preset(path: &Path) -> Result<RackPreset, String> {
        let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        serde_json::from_str(&content).map_err(|e| e.to_string())
    }
}
