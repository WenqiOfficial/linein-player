use crate::{
    plugin::PluginInstance, vst2::Vst2Plugin, vst3::Vst3Plugin, window::NativeEditorWindow,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginPreset {
    pub path: PathBuf,
    pub name: String,
    pub bypassed: bool,
    pub wet_dry: f32,
    pub state_base64: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RackPreset {
    pub name: String,
    pub plugins: Vec<PluginPreset>,
}

pub type SharedPlugin = Arc<Mutex<Box<dyn PluginInstance>>>;

pub struct PluginSlot {
    pub preset: PluginPreset,
    pub error: Option<String>,
    pub has_editor: bool,
    pub plugin: Option<SharedPlugin>,
    pub editor: Option<NativeEditorWindow>,
    mix: Arc<AtomicU32>,
}

impl PluginSlot {
    pub fn processing_enabled(&self) -> bool {
        self.plugin.is_some() && !self.preset.bypassed && self.preset.wet_dry > 0.0
    }

    pub fn from_instance(preset: PluginPreset, plugin: Box<dyn PluginInstance>) -> Self {
        let mut preset = preset;
        preset.name = plugin.name();
        Self {
            has_editor: plugin.has_editor(),
            preset,
            plugin: Some(Arc::new(Mutex::new(plugin))),
            error: None,
            editor: None,
            mix: Arc::default(),
        }
    }
    pub fn update_mix(&self) {
        let target = if self.preset.bypassed {
            0.0
        } else {
            self.preset.wet_dry.clamp(0.0, 1.0)
        };
        self.mix.store(target.to_bits(), Ordering::Relaxed);
    }
    fn open(preset: PluginPreset, rate: f32, block: usize) -> Result<Self, String> {
        let path = &preset.path;
        let mut plugin: Box<dyn PluginInstance> = if path.is_dir()
            || path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("vst3"))
        {
            Box::new(Vst3Plugin::load(path, rate, block)?)
        } else {
            match Vst2Plugin::load(path, rate, block) {
                Ok(plugin) => Box::new(plugin),
                Err(first) => Box::new(
                    Vst3Plugin::load(path, rate, block)
                        .map_err(|second| format!("{first} / {second}"))?,
                ),
            }
        };
        if let Some(encoded) = &preset.state_base64 {
            let bytes = STANDARD.decode(encoded).map_err(|err| err.to_string())?;
            if !plugin.set_state(&bytes) {
                return Err("插件拒绝恢复已保存的状态".into());
            }
        }
        for (index, value) in preset
            .parameters
            .iter()
            .enumerate()
            .take(plugin.num_params())
        {
            plugin.set_param(index, *value);
        }
        Ok(Self::from_instance(preset, plugin))
    }
    fn snapshot(&self) -> PluginPreset {
        let mut preset = self.preset.clone();
        if let Some(instance) = &self.plugin {
            let plugin = instance.lock();
            if let Some(bytes) = plugin.get_state().filter(|bytes| !bytes.is_empty()) {
                preset.state_base64 = Some(STANDARD.encode(bytes));
                preset.parameters.clear();
            }
            if preset.state_base64.is_none() || plugin.save_controller_parameters() {
                preset.parameters = (0..plugin.num_params())
                    .map(|index| plugin.get_param(index))
                    .collect();
            }
        }
        preset
    }
}

pub struct PluginRack {
    pub slots: Vec<PluginSlot>,
    rate: f32,
    block: usize,
}

impl PluginRack {
    pub fn new(rate: f32, block: usize) -> Self {
        Self {
            slots: Vec::new(),
            rate,
            block,
        }
    }
    pub fn load_plugin(&mut self, path: &Path) -> Result<usize, String> {
        let preset = PluginPreset {
            name: String::new(),
            path: path.into(),
            bypassed: false,
            wet_dry: 1.0,
            state_base64: None,
            parameters: vec![],
        };
        self.slots
            .push(PluginSlot::open(preset, self.rate, self.block)?);
        Ok(self.slots.len() - 1)
    }
    pub fn open_editor(&mut self, index: usize) {
        if let Some(slot) = self.slots.get_mut(index) {
            if slot.has_editor && !slot.editor.as_ref().is_some_and(|window| window.is_open()) {
                if let Some(plugin) = &slot.plugin {
                    slot.editor = Some(NativeEditorWindow::open(plugin.clone()));
                }
            }
        }
    }
    pub fn retry(&mut self, index: usize) -> Result<(), String> {
        let slot = self.slots.get_mut(index).ok_or("效果器已移除")?;
        *slot = PluginSlot::open(slot.preset.clone(), self.rate, self.block)?;
        Ok(())
    }
    pub fn save_preset(&self, name: &str) -> RackPreset {
        RackPreset {
            name: name.into(),
            plugins: self.slots.iter().map(PluginSlot::snapshot).collect(),
        }
    }
    fn prepare(
        &self,
        preset: &RackPreset,
        rate: f32,
        block: usize,
        allow_missing: impl Fn(usize) -> bool,
    ) -> Result<Self, String> {
        let mut candidate = Self::new(rate, block);
        for (index, entry) in preset.plugins.iter().enumerate() {
            let slot = match PluginSlot::open(entry.clone(), rate, block) {
                Ok(slot) => slot,
                Err(error) if allow_missing(index) => PluginSlot {
                    preset: entry.clone(),
                    error: Some(error),
                    has_editor: false,
                    editor: None,
                    plugin: None,
                    mix: Arc::default(),
                },
                Err(error) => {
                    return Err(format!(
                        "第 {} 项 · {} · {error}",
                        index + 1,
                        entry.path.display()
                    ))
                }
            };
            candidate.slots.push(slot);
        }
        Ok(candidate)
    }
    pub fn load_preset(&mut self, preset: &RackPreset) -> Result<(), String> {
        *self = self.prepare(preset, self.rate, self.block, |_| false)?;
        Ok(())
    }
    pub fn restore_session(&mut self, preset: &RackPreset) {
        if let Ok(candidate) = self.prepare(preset, self.rate, self.block, |_| true) {
            *self = candidate;
        }
    }
    pub fn reconfigured(&self, rate: f32, block: usize) -> Result<Self, String> {
        self.prepare(&self.save_preset("current"), rate, block, |index| {
            self.slots[index].error.is_some()
        })
    }
    pub fn processor(&self) -> RackProcessor {
        RackProcessor {
            slots: self
                .slots
                .iter()
                .filter_map(|slot| {
                    let plugin = slot.plugin.as_ref()?;
                    slot.update_mix();
                    let wet = f32::from_bits(slot.mix.load(Ordering::Relaxed));
                    Some(ProcessingSlot {
                        audio: plugin.lock().realtime(),
                        plugin: plugin.clone(),
                        mix: slot.mix.clone(),
                        wet,
                        target: wet,
                        remaining: 0,
                    })
                })
                .collect(),
            ramp_frames: (self.rate as usize / 200).max(1),
            input: [vec![0.0; self.block], vec![0.0; self.block]],
            output: [vec![0.0; self.block], vec![0.0; self.block]],
        }
    }
}

struct ProcessingSlot {
    audio: Option<crate::plugin::SharedProcessor>,
    plugin: SharedPlugin,
    mix: Arc<AtomicU32>,
    wet: f32,
    target: f32,
    remaining: usize,
}
pub struct RackProcessor {
    slots: Vec<ProcessingSlot>,
    ramp_frames: usize,
    input: [Vec<f32>; 2],
    output: [Vec<f32>; 2],
}

impl RackProcessor {
    pub fn process(&mut self, buffer: &mut [f32], frames: usize) {
        if self.slots.is_empty() {
            return;
        }
        let block = self.input[0].len().max(1);
        let length = buffer.len().min(frames.saturating_mul(2)) / 2 * 2;
        for chunk in buffer[..length].chunks_mut(block * 2) {
            let count = chunk.len() / 2;
            for (index, frame) in chunk.as_chunks::<2>().0.iter().enumerate() {
                self.input[0][index] = frame[0];
                self.input[1][index] = frame[1];
            }
            for slot in &mut self.slots {
                let target = f32::from_bits(slot.mix.load(Ordering::Relaxed));
                if target != slot.target {
                    slot.target = target;
                    slot.remaining = self.ramp_frames;
                }
                if slot.wet == 0.0 && target == 0.0 {
                    continue;
                }
                let [left, right] = &mut self.output;
                left[..count].copy_from_slice(&self.input[0][..count]);
                right[..count].copy_from_slice(&self.input[1][..count]);
                let inputs: [&[f32]; 2] = [&self.input[0][..count], &self.input[1][..count]];
                let mut outputs: [&mut [f32]; 2] = [&mut left[..count], &mut right[..count]];
                if let Some(audio) = &slot.audio {
                    audio.lock().process(&inputs, &mut outputs, count);
                } else {
                    slot.plugin.lock().process(&inputs, &mut outputs, count);
                }
                for index in 0..count {
                    if slot.remaining > 0 {
                        slot.wet += (target - slot.wet) / slot.remaining as f32;
                        slot.remaining -= 1;
                    }
                    for (input, output) in self.input.iter_mut().zip(&self.output) {
                        input[index] += slot.wet * (output[index] - input[index]);
                    }
                }
            }
            for (index, frame) in chunk.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                *frame = [self.input[0][index], self.input[1][index]];
            }
        }
    }
}
