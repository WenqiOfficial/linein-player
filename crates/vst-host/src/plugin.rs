use std::path::Path;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct PluginRect {
    pub top: i16,
    pub left: i16,
    pub bottom: i16,
    pub right: i16,
}

impl PluginRect {
    pub fn width(&self) -> i32 {
        (self.right - self.left) as i32
    }

    pub fn height(&self) -> i32 {
        (self.bottom - self.top) as i32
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

    /// Check if the plugin has a custom GUI editor
    fn has_editor(&self) -> bool;

    /// Query the editor window dimensions
    fn get_editor_rect(&self) -> Option<PluginRect>;

    /// Open the GUI editor attached to the parent HWND
    fn open_editor(&mut self, parent_hwnd: isize) -> bool;

    /// Close the GUI editor
    fn close_editor(&mut self);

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
