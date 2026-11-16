use std::ffi::{c_char, c_void, CStr};
use std::path::{Path, PathBuf};

use libloading::{Library, Symbol};

use crate::plugin::{PluginInstance, PluginRect};

pub type TUID = [u8; 16];
pub type TResult = i32;
pub const K_RESULT_OK: i32 = 0;

// VST3 Interface IIDs
pub const I_COMPONENT_IID: TUID = [
    0x31, 0xFF, 0x31, 0xE8, 0xD5, 0xF2, 0x01, 0x43, 0x92, 0x8E, 0xBB, 0xEE, 0x25, 0x69, 0x78, 0x02,
];
pub const I_AUDIO_PROCESSOR_IID: TUID = [
    0x23, 0x36, 0x04, 0x42, 0x2A, 0x8C, 0xE6, 0x4E, 0xA6, 0x6E, 0x38, 0xCE, 0x4F, 0x4E, 0x08, 0x77,
];
pub const I_EDIT_CONTROLLER_IID: TUID = [
    0x20, 0x68, 0xD7, 0xDC, 0xFA, 0xB5, 0x62, 0x4C, 0xAC, 0x29, 0x87, 0x6D, 0x47, 0x62, 0x1A, 0x0C,
];
pub const I_PLUG_VIEW_IID: TUID = [
    0x07, 0x25, 0xC3, 0x5B, 0x60, 0xD0, 0xEA, 0x49, 0xA6, 0x1B, 0x69, 0xD1, 0x04, 0xB5, 0x00, 0xAC,
];

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct ViewRect {
    pub top: i32,
    pub left: i32,
    pub bottom: i32,
    pub right: i32,
}

#[repr(C)]
pub struct ProcessSetup {
    pub process_mode: i32,
    pub symbolic_sample_size: i32, // 0 = 32-bit float
    pub max_samples_per_block: i32,
    pub sample_rate: f64,
}

#[repr(C)]
pub struct AudioBusBuffers {
    pub num_channels: i32,
    pub silence_flags: u64,
    pub channel_buffers: *mut *mut f32,
}

#[repr(C)]
pub struct ProcessData {
    pub process_mode: i32,
    pub num_samples: i32,
    pub num_inputs: i32,
    pub num_outputs: i32,
    pub inputs: *mut AudioBusBuffers,
    pub outputs: *mut AudioBusBuffers,
    pub input_parameter_changes: *mut c_void,
    pub output_parameter_changes: *mut c_void,
    pub input_events: *mut c_void,
    pub output_events: *mut c_void,
    pub process_context: *mut c_void,
}

#[repr(C)]
pub struct FUnknownVtbl {
    pub query_interface: unsafe extern "system" fn(*mut c_void, *const TUID, *mut *mut c_void) -> TResult,
    pub add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    pub release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
pub struct IPluginFactoryVtbl {
    pub unknown: FUnknownVtbl,
    pub get_factory_info: unsafe extern "system" fn(*mut c_void, *mut PFactoryInfo) -> TResult,
    pub count_classes: unsafe extern "system" fn(*mut c_void) -> i32,
    pub get_class_info: unsafe extern "system" fn(*mut c_void, i32, *mut c_void) -> TResult,
    pub create_instance: unsafe extern "system" fn(*mut c_void, *const TUID, *const TUID, *mut *mut c_void) -> TResult,
}

#[repr(C)]
pub struct PFactoryInfo {
    pub vendor: [u8; 64],
    pub url: [u8; 256],
    pub email: [u8; 128],
    pub flags: i32,
}

#[repr(C)]
pub struct IComponentVtbl {
    pub unknown: FUnknownVtbl,
    pub initialize: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    pub terminate: unsafe extern "system" fn(*mut c_void) -> TResult,
    pub get_controller_class_id: unsafe extern "system" fn(*mut c_void, *mut TUID) -> TResult,
    pub set_io_mode: unsafe extern "system" fn(*mut c_void, i32) -> TResult,
    pub get_bus_count: unsafe extern "system" fn(*mut c_void, i32, i32) -> i32,
    pub get_bus_info: unsafe extern "system" fn(*mut c_void, i32, i32, i32, *mut c_void) -> TResult,
    pub get_routing_info: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> TResult,
    pub activate_bus: unsafe extern "system" fn(*mut c_void, i32, i32, i32, u8) -> TResult,
    pub set_active: unsafe extern "system" fn(*mut c_void, u8) -> TResult,
    pub set_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    pub get_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
}

#[repr(C)]
pub struct IAudioProcessorVtbl {
    pub unknown: FUnknownVtbl,
    pub set_bus_arrangements: unsafe extern "system" fn(*mut c_void, *mut u64, i32, *mut u64, i32) -> TResult,
    pub get_bus_arrangement: unsafe extern "system" fn(*mut c_void, i32, i32, *mut u64) -> TResult,
    pub can_process_sample_size: unsafe extern "system" fn(*mut c_void, i32) -> TResult,
    pub get_latency_samples: unsafe extern "system" fn(*mut c_void) -> u32,
    pub setup_processing: unsafe extern "system" fn(*mut c_void, *mut ProcessSetup) -> TResult,
    pub set_processing: unsafe extern "system" fn(*mut c_void, u8) -> TResult,
    pub process: unsafe extern "system" fn(*mut c_void, *mut ProcessData) -> TResult,
    pub get_tail_samples: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
pub struct IEditControllerVtbl {
    pub unknown: FUnknownVtbl,
    pub initialize: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    pub terminate: unsafe extern "system" fn(*mut c_void) -> TResult,
    pub set_component_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    pub set_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    pub get_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    pub get_parameter_count: unsafe extern "system" fn(*mut c_void) -> i32,
    pub get_parameter_info: unsafe extern "system" fn(*mut c_void, i32, *mut c_void) -> TResult,
    pub get_param_string_by_value: unsafe extern "system" fn(*mut c_void, u32, f64, *mut u16) -> TResult,
    pub get_param_value_by_string: unsafe extern "system" fn(*mut c_void, u32, *const u16, *mut f64) -> TResult,
    pub normalized_param_to_plain: unsafe extern "system" fn(*mut c_void, u32, f64) -> f64,
    pub plain_param_to_normalized: unsafe extern "system" fn(*mut c_void, u32, f64) -> f64,
    pub get_param_normalized: unsafe extern "system" fn(*mut c_void, u32) -> f64,
    pub set_param_normalized: unsafe extern "system" fn(*mut c_void, u32, f64) -> TResult,
    pub set_component_handler: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    pub create_view: unsafe extern "system" fn(*mut c_void, *const c_char) -> *mut c_void,
}

#[repr(C)]
pub struct IPlugViewVtbl {
    pub unknown: FUnknownVtbl,
    pub is_platform_type_supported: unsafe extern "system" fn(*mut c_void, *const c_char) -> TResult,
    pub attached: unsafe extern "system" fn(*mut c_void, *mut c_void, *const c_char) -> TResult,
    pub removed: unsafe extern "system" fn(*mut c_void) -> TResult,
    pub on_wheel: unsafe extern "system" fn(*mut c_void, f32) -> TResult,
    pub on_key_down: unsafe extern "system" fn(*mut c_void, u16, i16, i16) -> TResult,
    pub on_key_up: unsafe extern "system" fn(*mut c_void, u16, i16, i16) -> TResult,
    pub get_size: unsafe extern "system" fn(*mut c_void, *mut ViewRect) -> TResult,
    pub on_size: unsafe extern "system" fn(*mut c_void, *mut ViewRect) -> TResult,
    pub on_focus: unsafe extern "system" fn(*mut c_void, u8) -> TResult,
    pub set_frame: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    pub can_resize: unsafe extern "system" fn(*mut c_void) -> TResult,
    pub check_size_constraint: unsafe extern "system" fn(*mut c_void, *mut ViewRect) -> TResult,
}

pub struct Vst3Plugin {
    path: PathBuf,
    _lib: Library,
    component: *mut c_void,
    processor: *mut c_void,
    controller: *mut c_void,
    view: *mut c_void,
    name: String,
    vendor: String,
    bypassed: bool,
    editor_open: bool,
}

// SAFETY: Vst3Plugin COM interface pointers are strictly guarded by parking_lot Mutex in PluginSlot.
// All process calls are serialized on the audio processing thread; GUI editor calls are serialized on the UI thread.
unsafe impl Send for Vst3Plugin {}

impl Vst3Plugin {
    pub fn load(path: &Path, sample_rate: f32, block_size: usize) -> Result<Self, String> {
        let dll_path = if path.is_dir() {
            let win64 = path.join("Contents").join("x86_64-win");
            if let Ok(entries) = std::fs::read_dir(&win64) {
                let mut found = None;
                for e in entries.flatten() {
                    let p = e.path();
                    if p.extension().map(|s| s == "vst3").unwrap_or(false) {
                        found = Some(p);
                        break;
                    }
                }
                found.unwrap_or_else(|| path.to_path_buf())
            } else {
                path.to_path_buf()
            }
        } else {
            path.to_path_buf()
        };

        let lib = unsafe {
            Library::new(&dll_path)
                .map_err(|e| format!("Failed to load VST3 binary {}: {}", dll_path.display(), e))?
        };

        unsafe {
            if let Ok(init_dll) = lib.get::<unsafe extern "system" fn() -> bool>(b"InitDll\0") {
                init_dll();
            }
        }

        type GetFactory = unsafe extern "system" fn() -> *mut c_void;
        let get_factory: Symbol<GetFactory> = unsafe {
            lib.get(b"GetPluginFactory\0")
                .map_err(|e| format!("Missing GetPluginFactory: {}", e))?
        };

        let factory = unsafe { get_factory() };
        if factory.is_null() {
            return Err("GetPluginFactory returned null".to_string());
        }

        let factory_vtbl = unsafe { &*(*(factory as *mut *mut IPluginFactoryVtbl)) };

        // Read factory vendor string
        let mut factory_info: PFactoryInfo = unsafe { std::mem::zeroed() };
        let vendor = unsafe {
            if (factory_vtbl.get_factory_info)(factory, &mut factory_info) == K_RESULT_OK {
                CStr::from_bytes_until_nul(&factory_info.vendor)
                    .ok()
                    .and_then(|c| c.to_str().ok())
                    .unwrap_or("VST3 Vendor")
                    .to_string()
            } else {
                "VST3 Vendor".to_string()
            }
        };

        let class_count = unsafe { (factory_vtbl.count_classes)(factory) };
        if class_count <= 0 {
            return Err("VST3 factory contains 0 classes".to_string());
        }

        #[repr(C)]
        struct PClassInfo {
            cid: TUID,
            cardinality: i32,
            category: [u8; 32],
            name: [u8; 64],
        }

        let mut target_cid: Option<TUID> = None;
        let mut plugin_name = String::new();

        for i in 0..class_count {
            let mut info: PClassInfo = unsafe { std::mem::zeroed() };
            let res = unsafe { (factory_vtbl.get_class_info)(factory, i, &mut info as *mut _ as *mut c_void) };
            if res == K_RESULT_OK {
                let cat = CStr::from_bytes_until_nul(&info.category).ok().and_then(|c| c.to_str().ok()).unwrap_or("");
                if cat == "Audio Module Class" || target_cid.is_none() {
                    target_cid = Some(info.cid);
                    if let Some(name_str) = CStr::from_bytes_until_nul(&info.name).ok().and_then(|c| c.to_str().ok()) {
                        plugin_name = name_str.to_string();
                    }
                    if cat == "Audio Module Class" {
                        break;
                    }
                }
            }
        }

        let cid = target_cid.ok_or_else(|| "No compatible audio class found in VST3".to_string())?;

        // Create Component Instance
        let mut component: *mut c_void = std::ptr::null_mut();
        let res = unsafe {
            (factory_vtbl.create_instance)(
                factory,
                &cid,
                &I_COMPONENT_IID,
                &mut component,
            )
        };

        if res != K_RESULT_OK || component.is_null() {
            return Err(format!("Failed to create VST3 component instance: code {}", res));
        }

        let comp_vtbl = unsafe { &*(*(component as *mut *mut IComponentVtbl)) };
        unsafe {
            (comp_vtbl.initialize)(component, std::ptr::null_mut());
        }

        // Query IAudioProcessor
        let mut processor: *mut c_void = std::ptr::null_mut();
        unsafe {
            ((comp_vtbl.unknown).query_interface)(component, &I_AUDIO_PROCESSOR_IID, &mut processor);
        }

        if processor.is_null() {
            return Err("VST3 Component does not implement IAudioProcessor".to_string());
        }

        let proc_vtbl = unsafe { &*(*(processor as *mut *mut IAudioProcessorVtbl)) };

        let mut setup = ProcessSetup {
            process_mode: 0,
            symbolic_sample_size: 0,
            max_samples_per_block: block_size as i32,
            sample_rate: sample_rate as f64,
        };

        unsafe {
            (proc_vtbl.setup_processing)(processor, &mut setup);
            (comp_vtbl.set_active)(component, 1);
            (proc_vtbl.set_processing)(processor, 1);
        }

        // Query IEditController
        let mut controller: *mut c_void = std::ptr::null_mut();
        unsafe {
            ((comp_vtbl.unknown).query_interface)(component, &I_EDIT_CONTROLLER_IID, &mut controller);
            if controller.is_null() {
                let mut ctrl_cid: TUID = [0; 16];
                if (comp_vtbl.get_controller_class_id)(component, &mut ctrl_cid) == K_RESULT_OK {
                    (factory_vtbl.create_instance)(factory, &ctrl_cid, &I_EDIT_CONTROLLER_IID, &mut controller);
                    if !controller.is_null() {
                        let ctrl_vtbl = &*(*(controller as *mut *mut IEditControllerVtbl));
                        (ctrl_vtbl.initialize)(controller, std::ptr::null_mut());
                    }
                }
            }
        }

        let mut view: *mut c_void = std::ptr::null_mut();
        if !controller.is_null() {
            let ctrl_vtbl = unsafe { &*(*(controller as *mut *mut IEditControllerVtbl)) };
            let editor_name = b"editor\0";
            view = unsafe { (ctrl_vtbl.create_view)(controller, editor_name.as_ptr() as *const c_char) };
        }

        if plugin_name.is_empty() {
            plugin_name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("VST3 Plugin")
                .to_string();
        }

        Ok(Self {
            path: path.to_path_buf(),
            _lib: lib,
            component,
            processor,
            controller,
            view,
            name: plugin_name,
            vendor,
            bypassed: false,
            editor_open: false,
        })
    }
}

impl Drop for Vst3Plugin {
    fn drop(&mut self) {
        if self.editor_open {
            self.close_editor();
        }

        unsafe {
            if !self.processor.is_null() {
                let proc_vtbl = &*(*(self.processor as *mut *mut IAudioProcessorVtbl));
                (proc_vtbl.set_processing)(self.processor, 0);
                ((proc_vtbl.unknown).release)(self.processor);
                self.processor = std::ptr::null_mut();
            }
            if !self.view.is_null() {
                let view_vtbl = &*(*(self.view as *mut *mut IPlugViewVtbl));
                ((view_vtbl.unknown).release)(self.view);
                self.view = std::ptr::null_mut();
            }
            if !self.controller.is_null() {
                let ctrl_vtbl = &*(*(self.controller as *mut *mut IEditControllerVtbl));
                (ctrl_vtbl.terminate)(self.controller);
                ((ctrl_vtbl.unknown).release)(self.controller);
                self.controller = std::ptr::null_mut();
            }
            if !self.component.is_null() {
                let comp_vtbl = &*(*(self.component as *mut *mut IComponentVtbl));
                (comp_vtbl.set_active)(self.component, 0);
                (comp_vtbl.terminate)(self.component);
                ((comp_vtbl.unknown).release)(self.component);
                self.component = std::ptr::null_mut();
            }

            if let Ok(exit_dll) = self._lib.get::<unsafe extern "system" fn() -> bool>(b"ExitDll\0") {
                exit_dll();
            }
        }
    }
}

impl PluginInstance for Vst3Plugin {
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
        2
    }

    fn num_outputs(&self) -> usize {
        2
    }

    fn process(&mut self, inputs: &[&[f32]], outputs: &mut [&mut [f32]], frames: usize) {
        // Robust pointer check to prevent use-after-free
        if self.bypassed || self.processor.is_null() {
            for (out_ch, in_ch) in outputs.iter_mut().zip(inputs.iter()) {
                let count = frames.min(out_ch.len()).min(in_ch.len());
                out_ch[..count].copy_from_slice(&in_ch[..count]);
            }
            return;
        }

        let in_ptrs: Vec<*mut f32> = inputs.iter().map(|s| s.as_ptr() as *mut f32).collect();
        let mut out_ptrs: Vec<*mut f32> = outputs.iter_mut().map(|s| s.as_mut_ptr()).collect();

        let mut in_bus = AudioBusBuffers {
            num_channels: inputs.len() as i32,
            silence_flags: 0,
            channel_buffers: in_ptrs.as_ptr() as *mut *mut f32,
        };

        let mut out_bus = AudioBusBuffers {
            num_channels: outputs.len() as i32,
            silence_flags: 0,
            channel_buffers: out_ptrs.as_mut_ptr(),
        };

        let mut data = ProcessData {
            process_mode: 0,
            num_samples: frames as i32,
            num_inputs: 1,
            num_outputs: 1,
            inputs: &mut in_bus,
            outputs: &mut out_bus,
            input_parameter_changes: std::ptr::null_mut(),
            output_parameter_changes: std::ptr::null_mut(),
            input_events: std::ptr::null_mut(),
            output_events: std::ptr::null_mut(),
            process_context: std::ptr::null_mut(),
        };

        unsafe {
            if !self.processor.is_null() {
                let proc_vtbl = &*(*(self.processor as *mut *mut IAudioProcessorVtbl));
                (proc_vtbl.process)(self.processor, &mut data);
            }
        }
    }

    fn has_editor(&self) -> bool {
        !self.view.is_null()
    }

    fn get_editor_rect(&self) -> Option<PluginRect> {
        if self.view.is_null() {
            return None;
        }

        let mut vr = ViewRect::default();
        let res = unsafe {
            let view_vtbl = &*(*(self.view as *mut *mut IPlugViewVtbl));
            (view_vtbl.get_size)(self.view, &mut vr)
        };

        if res == K_RESULT_OK {
            Some(PluginRect {
                top: vr.top as i16,
                left: vr.left as i16,
                bottom: vr.bottom as i16,
                right: vr.right as i16,
            })
        } else {
            None
        }
    }

    fn open_editor(&mut self, parent_hwnd: isize) -> bool {
        if self.view.is_null() || parent_hwnd == 0 {
            return false;
        }

        let res = unsafe {
            let view_vtbl = &*(*(self.view as *mut *mut IPlugViewVtbl));
            let platform_hwnd = b"HWND\0";
            (view_vtbl.attached)(
                self.view,
                parent_hwnd as *mut c_void,
                platform_hwnd.as_ptr() as *const c_char,
            )
        };

        self.editor_open = res == K_RESULT_OK;
        self.editor_open
    }

    fn close_editor(&mut self) {
        if self.editor_open && !self.view.is_null() {
            unsafe {
                let view_vtbl = &*(*(self.view as *mut *mut IPlugViewVtbl));
                (view_vtbl.removed)(self.view);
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
        None
    }

    fn set_state(&mut self, _state: &[u8]) -> bool {
        false
    }

    fn num_params(&self) -> usize {
        if self.controller.is_null() {
            return 0;
        }
        unsafe {
            let ctrl_vtbl = &*(*(self.controller as *mut *mut IEditControllerVtbl));
            (ctrl_vtbl.get_parameter_count)(self.controller).max(0) as usize
        }
    }

    fn get_param(&self, index: usize) -> f32 {
        if self.controller.is_null() {
            return 0.0;
        }
        unsafe {
            let ctrl_vtbl = &*(*(self.controller as *mut *mut IEditControllerVtbl));
            (ctrl_vtbl.get_param_normalized)(self.controller, index as u32) as f32
        }
    }

    fn set_param(&mut self, index: usize, value: f32) {
        if !self.controller.is_null() {
            unsafe {
                let ctrl_vtbl = &*(*(self.controller as *mut *mut IEditControllerVtbl));
                (ctrl_vtbl.set_param_normalized)(self.controller, index as u32, value as f64);
            }
        }
    }

    fn get_param_name(&self, index: usize) -> String {
        format!("Param {}", index)
    }
}
