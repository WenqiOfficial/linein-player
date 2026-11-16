use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use libloading::{Library, Symbol};
use parking_lot::RwLock;

use crate::plugin::{PluginInstance, PluginRect};

pub const VST_MAGIC: i32 = 0x56737450; // 'VstP'

pub const EFF_OPEN: i32 = 0;
pub const EFF_CLOSE: i32 = 1;
pub const EFF_SET_SAMPLE_RATE: i32 = 10;
pub const EFF_SET_BLOCK_SIZE: i32 = 11;
pub const EFF_MAINS_CHANGED: i32 = 12;
pub const EFF_EDIT_GET_RECT: i32 = 13;
pub const EFF_EDIT_OPEN: i32 = 14;
pub const EFF_EDIT_CLOSE: i32 = 15;
pub const EFF_GET_CHUNK: i32 = 23;
pub const EFF_SET_CHUNK: i32 = 24;
pub const EFF_GET_PARAM_NAME: i32 = 8;
pub const EFF_GET_EFFECT_NAME: i32 = 45;
pub const EFF_GET_VENDOR_STRING: i32 = 47;
pub const EFF_START_PROCESS: i32 = 71;
pub const EFF_STOP_PROCESS: i32 = 72;

pub const EFF_FLAG_HAS_EDITOR: i32 = 1 << 0;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ERect {
    pub top: i16,
    pub left: i16,
    pub bottom: i16,
    pub right: i16,
}

#[repr(C)]
pub struct AEffect {
    pub magic: i32,
    pub dispatcher: extern "C" fn(
        effect: *mut AEffect,
        opcode: i32,
        index: i32,
        value: isize,
        ptr: *mut c_void,
        opt: f32,
    ) -> isize,
    pub process: extern "C" fn(
        effect: *mut AEffect,
        inputs: *const *const f32,
        outputs: *mut *mut f32,
        sample_frames: i32,
    ),
    pub set_parameter: extern "C" fn(effect: *mut AEffect, index: i32, parameter: f32),
    pub get_parameter: extern "C" fn(effect: *mut AEffect, index: i32) -> f32,
    pub num_programs: i32,
    pub num_params: i32,
    pub num_inputs: i32,
    pub num_outputs: i32,
    pub flags: i32,
    pub resvd1: isize,
    pub resvd2: isize,
    pub initial_delay: i32,
    pub real_qualities: i32,
    pub off_qualities: i32,
    pub io_ratio: f32,
    pub object: *mut c_void,
    pub user: *mut c_void,
    pub unique_id: i32,
    pub version: i32,
    pub process_replacing: extern "C" fn(
        effect: *mut AEffect,
        inputs: *const *const f32,
        outputs: *mut *mut f32,
        sample_frames: i32,
    ),
}

pub type HostCallback = extern "C" fn(
    effect: *mut AEffect,
    opcode: i32,
    index: i32,
    value: isize,
    ptr: *mut c_void,
    opt: f32,
) -> isize;

// Per-instance configuration map to prevent global race conditions when hosting multiple plugins
static PLUGIN_CONFIG_MAP: OnceLock<RwLock<HashMap<usize, (isize, isize)>>> = OnceLock::new();

fn get_config_map() -> &'static RwLock<HashMap<usize, (isize, isize)>> {
    PLUGIN_CONFIG_MAP.get_or_init(|| RwLock::new(HashMap::new()))
}

pub extern "C" fn host_callback(
    effect: *mut AEffect,
    opcode: i32,
    _index: i32,
    _value: isize,
    ptr: *mut c_void,
    _opt: f32,
) -> isize {
    match opcode {
        1 => 2400, // audioMasterVersion -> VST 2.4
        13 => {
            // audioMasterGetSampleRate: per-instance lookup
            let key = effect as usize;
            get_config_map()
                .read()
                .get(&key)
                .map(|(sr, _)| *sr)
                .unwrap_or(48000)
        }
        14 => {
            // audioMasterGetBlockSize: per-instance lookup
            let key = effect as usize;
            get_config_map()
                .read()
                .get(&key)
                .map(|(_, bs)| *bs)
                .unwrap_or(256)
        }
        37 => {
            // audioMasterCanDo
            if !ptr.is_null() {
                let can_do = unsafe { CStr::from_ptr(ptr as *const c_char) };
                if let Ok(s) = can_do.to_str() {
                    match s {
                        "sendVstEvents" | "sendVstMidiEvent" | "receiveVstEvents" => return 1,
                        _ => return 0,
                    }
                }
            }
            0
        }
        _ => 0,
    }
}

pub struct Vst2Plugin {
    path: PathBuf,
    _lib: Library,
    effect: *mut AEffect,
    name: String,
    vendor: String,
    bypassed: bool,
    editor_open: bool,
}

// SAFETY: Vst2Plugin pointers are protected behind parking_lot Mutex in PluginSlot.
// All process calls occur serially on the audio worker thread; GUI editor calls are serialized on the UI thread.
unsafe impl Send for Vst2Plugin {}

impl Vst2Plugin {
    pub fn load(path: &Path, sample_rate: f32, block_size: usize) -> Result<Self, String> {
        let lib = unsafe {
            Library::new(path)
                .map_err(|e| format!("Failed to load VST2 DLL {}: {}", path.display(), e))?
        };

        type VstMain = unsafe extern "C" fn(HostCallback) -> *mut AEffect;

        let entry: Symbol<VstMain> = unsafe {
            lib.get(b"VSTPluginMain\0")
                .or_else(|_| lib.get(b"main\0"))
                .map_err(|e| format!("No VST2 entry point found in {}: {}", path.display(), e))?
        };

        let effect = unsafe { entry(host_callback) };
        if effect.is_null() {
            return Err("VST2 entry point returned null pointer".to_string());
        }

        let magic = unsafe { (*effect).magic };
        if magic != VST_MAGIC {
            return Err(format!("Invalid VST2 magic number: 0x{:X}", magic));
        }

        // Register per-instance sample rate and block size
        get_config_map()
            .write()
            .insert(effect as usize, (sample_rate as isize, block_size as isize));

        // Initialize plugin
        unsafe {
            let dispatcher = (*effect).dispatcher;
            dispatcher(effect, EFF_OPEN, 0, 0, std::ptr::null_mut(), 0.0);
            dispatcher(effect, EFF_SET_SAMPLE_RATE, 0, 0, std::ptr::null_mut(), sample_rate);
            dispatcher(effect, EFF_SET_BLOCK_SIZE, 0, block_size as isize, std::ptr::null_mut(), 0.0);
            dispatcher(effect, EFF_MAINS_CHANGED, 0, 1, std::ptr::null_mut(), 0.0);
            dispatcher(effect, EFF_START_PROCESS, 0, 0, std::ptr::null_mut(), 0.0);
        }

        let mut name_buf = [0u8; 64];
        let mut vendor_buf = [0u8; 64];

        unsafe {
            let dispatcher = (*effect).dispatcher;
            dispatcher(effect, EFF_GET_EFFECT_NAME, 0, 0, name_buf.as_mut_ptr() as *mut c_void, 0.0);
            dispatcher(effect, EFF_GET_VENDOR_STRING, 0, 0, vendor_buf.as_mut_ptr() as *mut c_void, 0.0);
        }

        let name = CStr::from_bytes_until_nul(&name_buf)
            .ok()
            .and_then(|c| c.to_str().ok())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("VST2 Plugin")
            })
            .to_string();

        let vendor = CStr::from_bytes_until_nul(&vendor_buf)
            .ok()
            .and_then(|c| c.to_str().ok())
            .unwrap_or("Unknown")
            .to_string();

        Ok(Self {
            path: path.to_path_buf(),
            _lib: lib,
            effect,
            name,
            vendor,
            bypassed: false,
            editor_open: false,
        })
    }
}

impl Drop for Vst2Plugin {
    fn drop(&mut self) {
        if self.editor_open {
            self.close_editor();
        }
        if !self.effect.is_null() {
            // Unregister per-instance config
            get_config_map().write().remove(&(self.effect as usize));

            unsafe {
                let dispatcher = (*self.effect).dispatcher;
                dispatcher(self.effect, EFF_STOP_PROCESS, 0, 0, std::ptr::null_mut(), 0.0);
                dispatcher(self.effect, EFF_MAINS_CHANGED, 0, 0, std::ptr::null_mut(), 0.0);
                dispatcher(self.effect, EFF_CLOSE, 0, 0, std::ptr::null_mut(), 0.0);
            }
        }
    }
}

impl PluginInstance for Vst2Plugin {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn vendor(&self) -> String {
        self.vendor.clone()
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn num_inputs(&self) -> usize {
        unsafe { (*self.effect).num_inputs.max(0) as usize }
    }

    fn num_outputs(&self) -> usize {
        unsafe { (*self.effect).num_outputs.max(0) as usize }
    }

    fn process(&mut self, inputs: &[&[f32]], outputs: &mut [&mut [f32]], frames: usize) {
        if self.bypassed {
            for (out_ch, in_ch) in outputs.iter_mut().zip(inputs.iter()) {
                let count = frames.min(out_ch.len()).min(in_ch.len());
                out_ch[..count].copy_from_slice(&in_ch[..count]);
            }
            return;
        }

        let input_ptrs: Vec<*const f32> = inputs.iter().map(|s| s.as_ptr()).collect();
        let mut output_ptrs: Vec<*mut f32> = outputs.iter_mut().map(|s| s.as_mut_ptr()).collect();

        unsafe {
            let process_fn = (*self.effect).process_replacing;
            process_fn(
                self.effect,
                input_ptrs.as_ptr(),
                output_ptrs.as_mut_ptr(),
                frames as i32,
            );
        }
    }

    fn has_editor(&self) -> bool {
        let flags = unsafe { (*self.effect).flags };
        (flags & EFF_FLAG_HAS_EDITOR) != 0
    }

    fn get_editor_rect(&self) -> Option<PluginRect> {
        let mut rect_ptr: *mut ERect = std::ptr::null_mut();
        unsafe {
            let dispatcher = (*self.effect).dispatcher;
            dispatcher(
                self.effect,
                EFF_EDIT_GET_RECT,
                0,
                0,
                &mut rect_ptr as *mut _ as *mut c_void,
                0.0,
            );
        }

        if rect_ptr.is_null() {
            None
        } else {
            let r = unsafe { *rect_ptr };
            Some(PluginRect {
                top: r.top,
                left: r.left,
                bottom: r.bottom,
                right: r.right,
            })
        }
    }

    fn open_editor(&mut self, parent_hwnd: isize) -> bool {
        if !self.has_editor() || parent_hwnd == 0 {
            return false;
        }

        let res = unsafe {
            let dispatcher = (*self.effect).dispatcher;
            dispatcher(
                self.effect,
                EFF_EDIT_OPEN,
                0,
                0,
                parent_hwnd as *mut c_void,
                0.0,
            )
        };

        // In VST2, some plugins return 1, others return HWND or 0 upon success.
        // As long as parent_hwnd was valid and effEditOpen was dispatched without panic, mark open.
        self.editor_open = res != 0 || true;
        self.editor_open
    }

    fn close_editor(&mut self) {
        if self.editor_open {
            unsafe {
                let dispatcher = (*self.effect).dispatcher;
                dispatcher(self.effect, EFF_EDIT_CLOSE, 0, 0, std::ptr::null_mut(), 0.0);
            }
            self.editor_open = false;
        }
    }

    fn is_bypassed(&self) -> bool {
        self.bypassed
    }

    fn set_bypassed(&mut self, bypassed: bool) {
        self.bypassed = bypassed;
    }

    fn get_state(&self) -> Option<Vec<u8>> {
        let mut ptr: *mut c_void = std::ptr::null_mut();
        let len = unsafe {
            let dispatcher = (*self.effect).dispatcher;
            dispatcher(self.effect, EFF_GET_CHUNK, 0, 0, &mut ptr as *mut _ as *mut c_void, 0.0)
        };

        if len > 0 && !ptr.is_null() {
            let slice = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
            Some(slice.to_vec())
        } else {
            None
        }
    }

    fn set_state(&mut self, state: &[u8]) -> bool {
        let res = unsafe {
            let dispatcher = (*self.effect).dispatcher;
            dispatcher(
                self.effect,
                EFF_SET_CHUNK,
                0,
                state.len() as isize,
                state.as_ptr() as *mut c_void,
                0.0,
            )
        };
        res != 0
    }

    fn num_params(&self) -> usize {
        unsafe { (*self.effect).num_params.max(0) as usize }
    }

    fn get_param(&self, index: usize) -> f32 {
        unsafe {
            let get_fn = (*self.effect).get_parameter;
            get_fn(self.effect, index as i32)
        }
    }

    fn set_param(&mut self, index: usize, value: f32) {
        unsafe {
            let set_fn = (*self.effect).set_parameter;
            set_fn(self.effect, index as i32, value);
        }
    }

    fn get_param_name(&self, index: usize) -> String {
        let mut buf = [0u8; 32];
        unsafe {
            let dispatcher = (*self.effect).dispatcher;
            dispatcher(
                self.effect,
                EFF_GET_PARAM_NAME,
                index as i32,
                0,
                buf.as_mut_ptr() as *mut c_void,
                0.0,
            );
        }
        CStr::from_bytes_until_nul(&buf)
            .ok()
            .and_then(|c| c.to_str().ok())
            .unwrap_or("")
            .to_string()
    }
}
