use cpal::traits::{DeviceTrait, HostTrait};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum DeviceType {
    DefaultInput,
    DefaultOutput,
    Input,
    Output,
    Loopback,
}

impl DeviceType {
    pub fn capture(self) -> bool {
        matches!(self, Self::Input | Self::DefaultInput)
    }
    pub fn follows_default(self) -> bool {
        matches!(self, Self::DefaultInput | Self::DefaultOutput)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DeviceCategory {
    DefaultDevice,
    Physical,
    Virtual,
    Loopback,
}

impl DeviceCategory {
    pub fn display_label(self) -> &'static str {
        match self {
            Self::DefaultDevice => "跟随系统",
            Self::Physical => "固定设备",
            Self::Loopback => "桌面回环",
            Self::Virtual => "虚拟设备",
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
        if self.device_type.follows_default() {
            return DeviceCategory::DefaultDevice;
        }
        if self.device_type == DeviceType::Loopback {
            return DeviceCategory::Loopback;
        }
        let name = self.name.to_lowercase();
        if ["virtual", "cable", "voicemeeter", "vb-audio", "虚拟"]
            .iter()
            .any(|part| name.contains(part))
        {
            DeviceCategory::Virtual
        } else {
            DeviceCategory::Physical
        }
    }

    pub fn match_saved<'a>(&self, catalog: &'a [Self]) -> Option<&'a Self> {
        let matches_type = |candidate: &&Self| candidate.device_type == self.device_type;
        if let Some(found) = catalog
            .iter()
            .filter(matches_type)
            .find(|item| item.id == self.id)
        {
            return Some(found);
        }
        if self.id.parse::<cpal::DeviceId>().is_ok() {
            return None;
        }
        let mut names = catalog.iter().filter(matches_type).filter(|candidate| {
            self.device_type.follows_default()
                || candidate.name == self.name.trim_end_matches(" [Loopback 回环]")
        });
        let found = names.next()?;
        names.next().is_none().then_some(found)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceOptions {
    pub custom_sample_rate: Option<u32>,
    pub custom_buffer_size: Option<usize>,
    #[serde(default)]
    pub channel_pair: usize,
}

pub struct DeviceManager;

impl DeviceManager {
    pub fn list_input_devices() -> Vec<AudioDeviceInfo> {
        Self::list(true)
    }
    pub fn list_output_devices() -> Vec<AudioDeviceInfo> {
        Self::list(false)
    }

    pub fn loopbacks(outputs: &[AudioDeviceInfo]) -> Vec<AudioDeviceInfo> {
        outputs
            .iter()
            .filter(|item| item.device_type == DeviceType::Output)
            .cloned()
            .map(|mut info| {
                info.device_type = DeviceType::Loopback;
                info
            })
            .collect()
    }

    fn list(input: bool) -> Vec<AudioDeviceInfo> {
        let host = cpal::default_host();
        let default = if input {
            host.default_input_device()
        } else {
            host.default_output_device()
        }
        .and_then(|device| device.id().ok());
        let devices = if input {
            host.input_devices()
        } else {
            host.output_devices()
        };
        let mut result = Vec::new();
        for device in devices.into_iter().flatten() {
            let (Ok(id), Ok(description)) = (device.id(), device.description()) else {
                continue;
            };
            let config = if input {
                device.default_input_config()
            } else {
                device.default_output_config()
            };
            let Ok(config) = config else { continue };
            let mut rates = vec![config.sample_rate()];
            for range in Self::ranges(&device, input) {
                rates.extend(
                    [44100, 48000, 88200, 96000, 176400, 192000]
                        .into_iter()
                        .filter(|rate| {
                            (range.min_sample_rate()..=range.max_sample_rate()).contains(rate)
                        }),
                );
            }
            rates.sort_unstable();
            rates.dedup();
            let name = description
                .extended()
                .first()
                .cloned()
                .unwrap_or_else(|| description.name().into());
            let info = AudioDeviceInfo {
                id: id.to_string(),
                name,
                device_type: if input {
                    DeviceType::Input
                } else {
                    DeviceType::Output
                },
                default_sample_rate: config.sample_rate(),
                channels: config.channels(),
                is_default: Some(id) == default,
                supported_sample_rates: rates,
            };
            if info.is_default {
                let mut followed = info.clone();
                followed.id = if input {
                    "default:input"
                } else {
                    "default:output"
                }
                .into();
                followed.device_type = if input {
                    DeviceType::DefaultInput
                } else {
                    DeviceType::DefaultOutput
                };
                result.push(followed);
            }
            result.push(info);
        }
        result.sort_by_key(|item| (item.category(), item.name.to_lowercase()));
        result
    }

    pub(crate) fn ranges(
        device: &cpal::Device,
        input: bool,
    ) -> Vec<cpal::SupportedStreamConfigRange> {
        if input {
            device
                .supported_input_configs()
                .into_iter()
                .flatten()
                .collect()
        } else {
            device
                .supported_output_configs()
                .into_iter()
                .flatten()
                .collect()
        }
    }

    pub(crate) fn resolve(info: &AudioDeviceInfo) -> Option<cpal::Device> {
        let host = cpal::default_host();
        match info.device_type {
            DeviceType::DefaultInput => host.default_input_device(),
            DeviceType::DefaultOutput => host.default_output_device(),
            _ => host.device_by_id(&info.id.parse().ok()?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_names_only_migrate_if_unique() {
        let device = AudioDeviceInfo {
            id: "Input:0:USB".into(),
            name: "USB".into(),
            device_type: DeviceType::Input,
            default_sample_rate: 48000,
            channels: 2,
            is_default: false,
            supported_sample_rates: vec![],
        };
        let mut first = device.clone();
        first.id = "WASAPI:first".into();
        let mut second = first.clone();
        second.id = "WASAPI:second".into();
        assert!(device
            .match_saved(&[first.clone(), second.clone()])
            .is_none());
        assert_eq!(device.match_saved(&[first.clone()]).unwrap().id, first.id);
        assert!(first.match_saved(&[second]).is_none());
    }
}
