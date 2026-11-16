use cpal::traits::{DeviceTrait, HostTrait};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum DeviceType {
    DefaultInput,
    DefaultOutput,
    Input,
    Output,
    Loopback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DeviceCategory {
    DefaultDevice,
    Physical,
    Loopback,
    Virtual,
}

impl DeviceCategory {
    pub fn display_label(&self) -> &'static str {
        match self {
            Self::DefaultDevice => "⭐ 系统默认设备",
            Self::Physical => "🎤 物理硬件设备",
            Self::Loopback => "🖥 桌面音频回环 (Loopback)",
            Self::Virtual => "🎙 虚拟音频设备 (Virtual Cable)",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub device_type: DeviceType,
    pub default_sample_rate: u32,
    pub channels: u16,
    pub is_default: bool,
    #[serde(default)]
    pub supported_sample_rates: Vec<u32>,
}

impl AudioDeviceInfo {
    pub fn category(&self) -> DeviceCategory {
        if matches!(self.device_type, DeviceType::DefaultInput | DeviceType::DefaultOutput) {
            return DeviceCategory::DefaultDevice;
        }

        if self.device_type == DeviceType::Loopback {
            return DeviceCategory::Loopback;
        }

        let n = self.name.to_lowercase();
        if n.contains("cable")
            || n.contains("virtual")
            || n.contains("voicemeeter")
            || n.contains("vb-audio")
            || n.contains("todesk")
            || n.contains("steam streaming")
            || n.contains("wo mic")
            || n.contains("iriun")
            || n.contains("虚拟")
        {
            DeviceCategory::Virtual
        } else {
            DeviceCategory::Physical
        }
    }
}

pub struct DeviceManager;

impl DeviceManager {
    /// Enumerate all audio input devices with default item and categorization
    pub fn list_input_devices() -> Vec<AudioDeviceInfo> {
        let host = cpal::default_host();
        let default_name = host.default_input_device().and_then(|d| d.name().ok());

        let mut list = Vec::new();

        // 1. Add "Default System Input" as top item
        if let Some(ref d_name) = default_name {
            list.push(AudioDeviceInfo {
                id: "default:input".to_string(),
                name: format!("⭐ 系统默认输入 [{}]", d_name),
                device_type: DeviceType::DefaultInput,
                default_sample_rate: 48000,
                channels: 2,
                is_default: true,
                supported_sample_rates: vec![44100, 48000, 96000, 192000],
            });
        }

        // 2. Physical / Virtual Inputs
        if let Ok(devices) = host.input_devices() {
            for (idx, device) in devices.into_iter().enumerate() {
                if let Ok(name) = device.name() {
                    let is_default = default_name.as_deref() == Some(&name);
                    let (sample_rate, channels) = device
                        .default_input_config()
                        .map(|c| (c.sample_rate().0, c.channels()))
                        .unwrap_or((48000, 2));

                    let supported_rates = Self::query_supported_rates(&device, true);

                    list.push(AudioDeviceInfo {
                        id: format!("Input:{}:{}", idx, name),
                        name,
                        device_type: DeviceType::Input,
                        default_sample_rate: sample_rate,
                        channels,
                        is_default,
                        supported_sample_rates: supported_rates,
                    });
                }
            }
        }

        list
    }

    /// Enumerate all audio output devices with default item and categorization
    pub fn list_output_devices() -> Vec<AudioDeviceInfo> {
        let host = cpal::default_host();
        let default_name = host.default_output_device().and_then(|d| d.name().ok());

        let mut list = Vec::new();

        // 1. Add "Default System Output" as top item
        if let Some(ref d_name) = default_name {
            list.push(AudioDeviceInfo {
                id: "default:output".to_string(),
                name: format!("⭐ 系统默认输出 [{}]", d_name),
                device_type: DeviceType::DefaultOutput,
                default_sample_rate: 48000,
                channels: 2,
                is_default: true,
                supported_sample_rates: vec![44100, 48000, 96000, 192000],
            });
        }

        // 2. Outputs
        if let Ok(devices) = host.output_devices() {
            for (idx, device) in devices.into_iter().enumerate() {
                if let Ok(name) = device.name() {
                    let is_default = default_name.as_deref() == Some(&name);
                    let (sample_rate, channels) = device
                        .default_output_config()
                        .map(|c| (c.sample_rate().0, c.channels()))
                        .unwrap_or((48000, 2));

                    let supported_rates = Self::query_supported_rates(&device, false);

                    list.push(AudioDeviceInfo {
                        id: format!("Output:{}:{}", idx, name),
                        name,
                        device_type: DeviceType::Output,
                        default_sample_rate: sample_rate,
                        channels,
                        is_default,
                        supported_sample_rates: supported_rates,
                    });
                }
            }
        }

        list
    }

    /// Enumerate output devices available as loopback sources
    pub fn list_loopback_devices() -> Vec<AudioDeviceInfo> {
        let host = cpal::default_host();
        let default_name = host.default_output_device().and_then(|d| d.name().ok());

        let mut list = Vec::new();

        if let Ok(devices) = host.output_devices() {
            for (idx, device) in devices.into_iter().enumerate() {
                if let Ok(name) = device.name() {
                    let is_default = default_name.as_deref() == Some(&name);
                    let (sample_rate, channels) = device
                        .default_output_config()
                        .map(|c| (c.sample_rate().0, c.channels()))
                        .unwrap_or((48000, 2));

                    list.push(AudioDeviceInfo {
                        id: format!("Loopback:{}:{}", idx, name),
                        name: format!("{} [Loopback 回环]", name),
                        device_type: DeviceType::Loopback,
                        default_sample_rate: sample_rate,
                        channels,
                        is_default,
                        supported_sample_rates: vec![sample_rate],
                    });
                }
            }
        }

        list
    }

    /// Query supported sample rates from device configs
    fn query_supported_rates(device: &cpal::Device, is_input: bool) -> Vec<u32> {
        let mut rates = Vec::new();
        let configs = if is_input {
            device.supported_input_configs().ok()
        } else {
            device.supported_output_configs().ok()
        };

        if let Some(cfgs) = configs {
            for cfg in cfgs {
                let min_r = cfg.min_sample_rate().0;
                let max_r = cfg.max_sample_rate().0;
                for &target in &[44100, 48000, 88200, 96000, 192000] {
                    if target >= min_r && target <= max_r && !rates.contains(&target) {
                        rates.push(target);
                    }
                }
            }
        }

        if rates.is_empty() {
            rates = vec![44100, 48000];
        }
        rates.sort();
        rates
    }

    /// Find a cpal Device by type and name
    pub fn find_device(device_type: DeviceType, name: &str) -> Option<cpal::Device> {
        let host = cpal::default_host();
        match device_type {
            DeviceType::DefaultInput => host.default_input_device(),
            DeviceType::DefaultOutput => host.default_output_device(),
            DeviceType::Input => {
                let devices = host.input_devices().ok()?;
                for d in devices {
                    if let Ok(n) = d.name() {
                        if n == name {
                            return Some(d);
                        }
                    }
                }
                None
            }
            DeviceType::Output | DeviceType::Loopback => {
                let clean_name = name.trim_end_matches(" [Loopback 回环]");
                let devices = host.output_devices().ok()?;
                for d in devices {
                    if let Ok(n) = d.name() {
                        if n == clean_name {
                            return Some(d);
                        }
                    }
                }
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_list_devices() {
        let inputs = DeviceManager::list_input_devices();
        assert!(!inputs.is_empty());
        let outputs = DeviceManager::list_output_devices();
        assert!(!outputs.is_empty());
        let loopbacks = DeviceManager::list_loopback_devices();
        assert!(!loopbacks.is_empty());
    }
}
