use std::path::PathBuf;
use serde::{Deserialize, Serialize};
use vst_host::rack::RackPreset;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackConfig {
    pub id: String,
    pub name: String,
    pub device_type: String, // "Input", "Output", "Loopback"
    pub gain: f32,
    pub pan: f32,
    pub mute: bool,
    #[serde(default)]
    pub solo: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub master_sample_rate: u32,
    pub buffer_size: usize,
    pub master_gain: f32,
    pub master_mute: bool,
    pub auto_start: bool,
    pub minimize_to_tray: bool,
    pub inputs: Vec<TrackConfig>,
    pub outputs: Vec<TrackConfig>,
    pub vst_preset: Option<RackPreset>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            master_sample_rate: 48000,
            buffer_size: 256,
            master_gain: 1.0,
            master_mute: false,
            auto_start: true,
            minimize_to_tray: true,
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

    pub fn presets_dir() -> PathBuf {
        Self::config_dir().join("presets")
    }

    pub fn load() -> AppConfig {
        let path = Self::config_file();
        if let Ok(content) = std::fs::read_to_string(&path) {
            if let Ok(config) = serde_json::from_str(&content) {
                return config;
            }
        }
        AppConfig::default()
    }

    pub fn save(config: &AppConfig) {
        let dir = Self::config_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = Self::config_file();
        if let Ok(json) = serde_json::to_string_pretty(config) {
            let _ = std::fs::write(path, json);
        }
    }

    pub fn save_preset(name: &str, preset: &RackPreset) -> Result<PathBuf, String> {
        let dir = Self::presets_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let filename = format!("{}.json", name.replace(|c: char| !c.is_alphanumeric() && c != '_' && c != '-', "_"));
        let path = dir.join(filename);
        let json = serde_json::to_string_pretty(preset).map_err(|e| e.to_string())?;
        std::fs::write(&path, json).map_err(|e| e.to_string())?;
        Ok(path)
    }

    pub fn list_presets() -> Vec<(String, PathBuf)> {
        let dir = Self::presets_dir();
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
        list
    }

    pub fn load_preset(path: &PathBuf) -> Result<RackPreset, String> {
        let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        serde_json::from_str(&content).map_err(|e| e.to_string())
    }
}
