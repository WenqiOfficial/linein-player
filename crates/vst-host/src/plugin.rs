use parking_lot::Mutex;
use std::path::Path;
use std::sync::Arc;

pub trait BlockProcessor: Send {
    fn process(&mut self, inputs: &[&[f32]], outputs: &mut [&mut [f32]], frames: usize);
}
pub type SharedProcessor = Arc<Mutex<dyn BlockProcessor>>;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct PluginRect {
    pub top: i32,
    pub left: i32,
    pub bottom: i32,
    pub right: i32,
}

impl PluginRect {
    pub fn width(&self) -> i32 {
        self.right.saturating_sub(self.left)
    }

    pub fn height(&self) -> i32 {
        self.bottom.saturating_sub(self.top)
    }
}

pub trait PluginInstance: Send + 'static {
    /// Get the plugin name
    fn name(&self) -> String;

    /// Get the plugin vendor
    fn vendor(&self) -> String;

    /// File path where the plugin was loaded from
    fn path(&self) -> &Path;

    /// Number of audio inputs
    fn num_inputs(&self) -> usize;

    /// Number of audio outputs
    fn num_outputs(&self) -> usize;

    /// Process an audio block: input and output are pointers/slices of channel buffers
    fn process(&mut self, inputs: &[&[f32]], outputs: &mut [&mut [f32]], frames: usize);
    fn realtime(&self) -> Option<SharedProcessor> {
        None
    }

    /// Check if the plugin has a custom GUI editor
    fn has_editor(&self) -> bool;

    /// Query the editor window dimensions
    fn get_editor_rect(&self) -> Option<PluginRect>;

    /// Open the GUI editor attached to the parent HWND
    fn open_editor(&mut self, parent_hwnd: isize) -> bool;

    /// Close the GUI editor
    fn close_editor(&mut self);
    fn editor_scale(&mut self, _scale: f32) {}
    fn editor_idle(&mut self) {}
    fn save_controller_parameters(&self) -> bool {
        false
    }

    /// Is the plugin currently bypassed?
    fn is_bypassed(&self) -> bool;

    /// Set bypass state
    fn set_bypassed(&mut self, bypassed: bool);

    /// Get binary state / chunk for presets
    fn get_state(&self) -> Option<Vec<u8>>;

    /// Restore binary state / chunk
    fn set_state(&mut self, state: &[u8]) -> bool;

    /// Get total parameter count
    fn num_params(&self) -> usize;

    /// Get parameter value (0.0 to 1.0)
    fn get_param(&self, index: usize) -> f32;

    /// Set parameter value (0.0 to 1.0)
    fn set_param(&mut self, index: usize, value: f32);

    /// Get parameter display name
    fn get_param_name(&self, index: usize) -> String;
}
