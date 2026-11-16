use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::plugin::PluginInstance;
use crate::vst2::Vst2Plugin;
use crate::vst3::Vst3Plugin;
use crate::window::NativeEditorWindow;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginPreset {
    pub path: PathBuf,
    pub name: String,
    pub bypassed: bool,
    pub wet_dry: f32,
    pub state_base64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RackPreset {
    pub name: String,
    pub plugins: Vec<PluginPreset>,
}

pub struct PluginSlot {
    pub plugin: Arc<Mutex<Box<dyn PluginInstance>>>,
    pub editor_window: Option<NativeEditorWindow>,
    pub wet_dry: f32,
}

pub struct PluginRack {
    pub slots: Vec<PluginSlot>,
    sample_rate: f32,
    block_size: usize,
    // Scratch de-interleaved channel buffers for zero-allocation processing
    in_l: Vec<f32>,
    in_r: Vec<f32>,
    out_l: Vec<f32>,
    out_r: Vec<f32>,
    dry_l: Vec<f32>,
    dry_r: Vec<f32>,
}

impl PluginRack {
    pub fn new(sample_rate: f32, block_size: usize) -> Self {
        Self {
            slots: Vec::new(),
            sample_rate,
            block_size,
            in_l: vec![0.0; block_size],
            in_r: vec![0.0; block_size],
            out_l: vec![0.0; block_size],
            out_r: vec![0.0; block_size],
            dry_l: vec![0.0; block_size],
            dry_r: vec![0.0; block_size],
        }
    }

    /// Load a VST plugin (.dll for VST2 or .vst3 for VST3) and append to rack
    pub fn load_plugin(&mut self, path: &Path) -> Result<usize, String> {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();

        let plugin: Box<dyn PluginInstance> = if ext == "vst3" || path.is_dir() {
            match Vst3Plugin::load(path, self.sample_rate, self.block_size) {
                Ok(p) => Box::new(p),
                Err(e) => {
                    // Fallback to VST2 if it's a dll named .vst3
                    Vst2Plugin::load(path, self.sample_rate, self.block_size)
                        .map(|p| Box::new(p) as Box<dyn PluginInstance>)
                        .map_err(|e2| format!("Failed as VST3 ({}) and as VST2 ({})", e, e2))?
                }
            }
        } else {
            // Assume .dll / VST2
            match Vst2Plugin::load(path, self.sample_rate, self.block_size) {
                Ok(p) => Box::new(p),
                Err(e) => {
                    // Fallback to VST3
                    Vst3Plugin::load(path, self.sample_rate, self.block_size)
                        .map(|p| Box::new(p) as Box<dyn PluginInstance>)
                        .map_err(|e2| format!("Failed as VST2 ({}) and as VST3 ({})", e, e2))?
                }
            }
        };

        let slot = PluginSlot {
            plugin: Arc::new(Mutex::new(plugin)),
            editor_window: None,
            wet_dry: 1.0,
        };

        self.slots.push(slot);
        Ok(self.slots.len() - 1)
    }

    /// Remove a plugin slot
    pub fn remove_plugin(&mut self, index: usize) {
        if index < self.slots.len() {
            self.slots.remove(index);
        }
    }

    /// Move plugin slot up
    pub fn move_up(&mut self, index: usize) {
        if index > 0 && index < self.slots.len() {
            self.slots.swap(index, index - 1);
        }
    }

    /// Move plugin slot down
    pub fn move_down(&mut self, index: usize) {
        if index + 1 < self.slots.len() {
            self.slots.swap(index, index + 1);
        }
    }

    /// Open plugin native GUI editor
    pub fn open_editor(&mut self, index: usize) {
        if let Some(slot) = self.slots.get_mut(index) {
            let should_open = match &slot.editor_window {
                Some(w) => !w.is_open(),
                None => true,
            };

            if should_open {
                slot.editor_window = Some(NativeEditorWindow::open(slot.plugin.clone()));
            }
        }
    }

    /// Process interleaved stereo audio through all active plugins sequentially
    pub fn process_interleaved_stereo(&mut self, buffer: &mut [f32], frames: usize) {
        if self.slots.is_empty() || frames == 0 {
            return;
        }

        // Resize scratch buffers if necessary
        if self.in_l.len() < frames {
            self.in_l.resize(frames, 0.0);
            self.in_r.resize(frames, 0.0);
            self.out_l.resize(frames, 0.0);
            self.out_r.resize(frames, 0.0);
            self.dry_l.resize(frames, 0.0);
            self.dry_r.resize(frames, 0.0);
        }

        // De-interleave
        for i in 0..frames {
            self.in_l[i] = buffer[i * 2];
            self.in_r[i] = buffer[i * 2 + 1];
        }

        for slot in self.slots.iter_mut() {
            let mut plugin = slot.plugin.lock();
            if plugin.is_bypassed() {
                continue;
            }

            let wet_dry = slot.wet_dry.clamp(0.0, 1.0);
            if wet_dry < 1.0 {
                self.dry_l[..frames].copy_from_slice(&self.in_l[..frames]);
                self.dry_r[..frames].copy_from_slice(&self.in_r[..frames]);
            }

            {
                let inputs: [&[f32]; 2] = [&self.in_l[..frames], &self.in_r[..frames]];
                let mut outputs: [&mut [f32]; 2] = [
                    &mut self.out_l[..frames],
                    &mut self.out_r[..frames],
                ];

                plugin.process(&inputs, &mut outputs, frames);
            }

            if wet_dry < 1.0 {
                for i in 0..frames {
                    self.in_l[i] = self.dry_l[i] * (1.0 - wet_dry) + self.out_l[i] * wet_dry;
                    self.in_r[i] = self.dry_r[i] * (1.0 - wet_dry) + self.out_r[i] * wet_dry;
                }
            } else {
                self.in_l[..frames].copy_from_slice(&self.out_l[..frames]);
                self.in_r[..frames].copy_from_slice(&self.out_r[..frames]);
            }
        }

        // Interleave back into master buffer
        for i in 0..frames {
            buffer[i * 2] = self.in_l[i];
            buffer[i * 2 + 1] = self.in_r[i];
        }
    }

    /// Save rack configuration to preset
    pub fn save_preset(&self, name: &str) -> RackPreset {
        let mut plugins = Vec::new();
        for slot in &self.slots {
            let p = slot.plugin.lock();
            let state_base64 = p.get_state().map(|b| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &b));
            plugins.push(PluginPreset {
                path: p.path().to_path_buf(),
                name: p.name(),
                bypassed: p.is_bypassed(),
                wet_dry: slot.wet_dry,
                state_base64,
            });
        }

        RackPreset {
            name: name.to_string(),
            plugins,
        }
    }

    /// Load rack configuration from preset
    pub fn load_preset(&mut self, preset: &RackPreset) {
        self.slots.clear();
        for p in &preset.plugins {
            if let Ok(idx) = self.load_plugin(&p.path) {
                if let Some(slot) = self.slots.get_mut(idx) {
                    slot.wet_dry = p.wet_dry;
                    let mut plugin = slot.plugin.lock();
                    plugin.set_bypassed(p.bypassed);
                    if let Some(ref b64) = p.state_base64 {
                        if let Ok(bytes) = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64) {
                            plugin.set_state(&bytes);
                        }
                    }
                }
            }
        }
    }
}
