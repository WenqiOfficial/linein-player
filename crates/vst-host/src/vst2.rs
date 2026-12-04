use std::cell::{Cell, UnsafeCell};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, OnceLock,
};

use libloading::{Library, Symbol};
use parking_lot::{Mutex, RwLock};

use crate::plugin::{BlockProcessor, PluginInstance, PluginRect, SharedProcessor};

static VST2_LIB_CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<Library>>>> = OnceLock::new();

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
    pub process: Option<
        extern "C" fn(
            effect: *mut AEffect,
            inputs: *const *const f32,
            outputs: *mut *mut f32,
            sample_frames: i32,
        ),
    >,
    pub set_parameter: Option<extern "C" fn(effect: *mut AEffect, index: i32, parameter: f32)>,
    pub get_parameter: Option<extern "C" fn(effect: *mut AEffect, index: i32) -> f32>,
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
    pub process_replacing: Option<
        extern "C" fn(
            effect: *mut AEffect,
            inputs: *const *const f32,
            outputs: *mut *mut f32,
            sample_frames: i32,
        ),
    >,
}

pub type HostCallback = unsafe extern "C" fn(
    effect: *mut AEffect,
    opcode: i32,
    index: i32,
    value: isize,
    ptr: *mut c_void,
    opt: f32,
) -> isize;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VstTimeInfo {
    pub sample_pos: f64,
    pub sample_rate: f64,
    pub nano_seconds: f64,
    pub ppq_pos: f64,
    pub tempo: f64,
    pub bar_start_pos: f64,
    pub cycle_start_pos: f64,
    pub cycle_end_pos: f64,
    pub time_sig_numerator: i32,
    pub time_sig_denominator: i32,
    pub smpte_offset: i32,
    pub smpte_frame_rate: i32,
    pub samples_to_next_clock: i32,
    pub flags: i32,
}

static DEFAULT_TIME_INFO: VstTimeInfo = VstTimeInfo {
    sample_pos: 0.0,
    sample_rate: 48000.0,
    nano_seconds: 0.0,
    ppq_pos: 0.0,
    tempo: 120.0,
    bar_start_pos: 0.0,
    cycle_start_pos: 0.0,
    cycle_end_pos: 4.0,
    time_sig_numerator: 4,
    time_sig_denominator: 4,
    smpte_offset: 0,
    smpte_frame_rate: 1, // 24 fps
    samples_to_next_clock: 0,
    flags: (1 << 1) | (1 << 10) | (1 << 13),
};

// Per-instance configuration map to prevent global race conditions when hosting multiple plugins
type InstanceConfig = (isize, isize, Arc<AtomicU64>);
static PLUGIN_CONFIG_MAP: OnceLock<RwLock<HashMap<usize, InstanceConfig>>> = OnceLock::new();
thread_local! {
    static LOADING: Cell<(isize, isize)> = const { Cell::new((48000, 256)) };
    static PROCESSING: Cell<Option<(usize, isize, isize, u64)>> = const { Cell::new(None) };
    static TIME: UnsafeCell<VstTimeInfo> = const { UnsafeCell::new(DEFAULT_TIME_INFO) };
}

fn get_config_map() -> &'static RwLock<HashMap<usize, InstanceConfig>> {
    PLUGIN_CONFIG_MAP.get_or_init(|| RwLock::new(HashMap::new()))
}

fn host_format(effect: *mut AEffect) -> (isize, isize, u64) {
    if let Some((_, rate, block, position)) =
        PROCESSING.get().filter(|entry| entry.0 == effect as usize)
    {
        return (rate, block, position);
    }
    get_config_map()
        .read()
        .get(&(effect as usize))
        .map(|(rate, block, position)| (*rate, *block, position.load(Ordering::Relaxed)))
        .unwrap_or_else(|| {
            let (rate, block) = LOADING.get();
            (rate, block, 0)
        })
}

/// # Safety
/// Non-null effect and data pointers must be valid for the requested VST2 opcode.
pub unsafe extern "C" fn host_callback(
    effect: *mut AEffect,
    opcode: i32,
    _index: i32,
    _value: isize,
    ptr: *mut c_void,
    _opt: f32,
) -> isize {
    match opcode {
        1 => 2400, // audioMasterVersion -> VST 2.4
        2 => {
            // audioMasterCurrentId
            if !effect.is_null() {
                unsafe { (*effect).unique_id as isize }
            } else {
                0
            }
        }
        7 => TIME.with(|time| unsafe {
            let (rate, _, position) = host_format(effect);
            (*time.get()).sample_rate = rate as f64;
            (*time.get()).sample_pos = position as f64;
            time.get() as isize
        }),
        16 => host_format(effect).0,
        17 => host_format(effect).1,
        23 => {
            if PROCESSING.get().is_some() {
                2
            } else {
                1
            }
        }
        32 => {
            // audioMasterGetVendorString
            if !ptr.is_null() {
                let s = b"LineIn Player\0";
                unsafe {
                    std::ptr::copy_nonoverlapping(s.as_ptr(), ptr as *mut u8, s.len());
                }
                return 1;
            }
            0
        }
        33 => {
            // audioMasterGetProductString
            if !ptr.is_null() {
                let s = b"LineIn Player\0";
                unsafe {
                    std::ptr::copy_nonoverlapping(s.as_ptr(), ptr as *mut u8, s.len());
                }
                return 1;
            }
            0
        }
        34 => 1000, // audioMasterGetVendorVersion
        37 => {
            // audioMasterCanDo
            if !ptr.is_null() {
                let can_do = unsafe { CStr::from_ptr(ptr as *const c_char) };
                if let Ok(s) = can_do.to_str() {
                    match s {
                        "sendVstTimeInfo" => return 1,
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
    _lib: Arc<Library>,
    effect: *mut AEffect,
    name: String,
    vendor: String,
    bypassed: bool,
    editor_open: bool,
    audio: Arc<Mutex<Vst2Audio>>,
}

struct Vst2Audio {
    effect: *mut AEffect,
    rate: isize,
    block: usize,
    position: Arc<AtomicU64>,
    silent: Vec<f32>,
    spare: Vec<f32>,
    mono: Vec<f32>,
}

unsafe impl Send for Vst2Plugin {}
unsafe impl Send for Vst2Audio {}

impl Vst2Plugin {
    pub fn load(path: &Path, sample_rate: f32, block_size: usize) -> Result<Self, String> {
        if !(1..=8192).contains(&block_size) || !sample_rate.is_finite() || sample_rate <= 0.0 {
            return Err("无效的插件处理格式".into());
        }
        let mut modules = VST2_LIB_CACHE.get_or_init(Default::default).lock();
        let lib = if let Some(library) = modules.get(path) {
            library.clone()
        } else {
            Arc::new(unsafe {
                Library::new(path)
                    .map_err(|e| format!("Failed to load VST2 DLL {}: {}", path.display(), e))?
            })
        };

        type VstMain = unsafe extern "C" fn(HostCallback) -> *mut AEffect;

        let entry: Symbol<VstMain> = unsafe {
            lib.get(b"VSTPluginMain\0")
                .or_else(|_| lib.get(b"main\0"))
                .map_err(|e| format!("No VST2 entry point found in {}: {}", path.display(), e))?
        };

        let previous = LOADING.replace((sample_rate as isize, block_size as isize));
        let effect = unsafe { entry(host_callback) };
        LOADING.set(previous);
        if effect.is_null() {
            return Err("VST2 entry point returned null pointer".to_string());
        }

        let magic = unsafe { (*effect).magic };
        if magic != VST_MAGIC {
            return Err(format!("Invalid VST2 magic number: 0x{:X}", magic));
        }

        // Register per-instance sample rate and block size
        modules.insert(path.into(), lib.clone());
        drop(modules);
        let position = Arc::new(AtomicU64::new(0));
        get_config_map().write().insert(
            effect as usize,
            (sample_rate as isize, block_size as isize, position.clone()),
        );

        // Initialize plugin
        unsafe {
            let dispatcher = (*effect).dispatcher;
            dispatcher(effect, EFF_OPEN, 0, 0, std::ptr::null_mut(), 0.0);
            dispatcher(
                effect,
                EFF_SET_SAMPLE_RATE,
                0,
                0,
                std::ptr::null_mut(),
                sample_rate,
            );
            dispatcher(
                effect,
                EFF_SET_BLOCK_SIZE,
                0,
                block_size as isize,
                std::ptr::null_mut(),
                0.0,
            );
            dispatcher(effect, EFF_MAINS_CHANGED, 0, 1, std::ptr::null_mut(), 0.0);
            dispatcher(effect, EFF_START_PROCESS, 0, 0, std::ptr::null_mut(), 0.0);
        }

        let mut name_buf = [0u8; 64];
        let mut vendor_buf = [0u8; 64];

        unsafe {
            let dispatcher = (*effect).dispatcher;
            dispatcher(
                effect,
                EFF_GET_EFFECT_NAME,
                0,
                0,
                name_buf.as_mut_ptr() as *mut c_void,
                0.0,
            );
            dispatcher(
                effect,
                EFF_GET_VENDOR_STRING,
                0,
                0,
                vendor_buf.as_mut_ptr() as *mut c_void,
                0.0,
            );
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

        let outputs = unsafe { (*effect).num_outputs }.clamp(0, 64) as usize;
        let plugin = Self {
            path: path.to_path_buf(),
            _lib: lib,
            effect,
            name,
            vendor,
            bypassed: false,
            editor_open: false,
            audio: Arc::new(Mutex::new(Vst2Audio {
                effect,
                rate: sample_rate as isize,
                block: block_size,
                position,
                silent: vec![0.0; block_size],
                spare: vec![0.0; outputs.saturating_sub(2) * block_size],
                mono: vec![0.0; block_size],
            })),
        };
        if plugin.num_inputs() > 64 || plugin.num_outputs() > 64 {
            return Err("插件声道数超过 64".into());
        }
        Ok(plugin)
    }
}

impl Drop for Vst2Plugin {
    fn drop(&mut self) {
        if self.editor_open {
            self.close_editor();
        }
        if !self.effect.is_null() {
            self.audio.lock().effect = std::ptr::null_mut();
            unsafe {
                let dispatcher = (*self.effect).dispatcher;
                dispatcher(
                    self.effect,
                    EFF_STOP_PROCESS,
                    0,
                    0,
                    std::ptr::null_mut(),
                    0.0,
                );
                dispatcher(
                    self.effect,
                    EFF_MAINS_CHANGED,
                    0,
                    0,
                    std::ptr::null_mut(),
                    0.0,
                );
                dispatcher(self.effect, EFF_CLOSE, 0, 0, std::ptr::null_mut(), 0.0);
            }
            get_config_map().write().remove(&(self.effect as usize));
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
        if self.bypassed || self.effect.is_null() {
            for (out_ch, in_ch) in outputs.iter_mut().zip(inputs.iter()) {
                let count = frames.min(out_ch.len()).min(in_ch.len());
                out_ch[..count].copy_from_slice(&in_ch[..count]);
            }
            return;
        }

        self.audio.lock().process(inputs, outputs, frames);
    }
    fn realtime(&self) -> Option<SharedProcessor> {
        Some(self.audio.clone())
    }
    fn editor_idle(&mut self) {
        if self.editor_open {
            unsafe {
                ((*self.effect).dispatcher)(self.effect, 19, 0, 0, std::ptr::null_mut(), 0.0);
            }
        }
    }

    fn has_editor(&self) -> bool {
        let flags = unsafe { (*self.effect).flags };
        (flags & EFF_FLAG_HAS_EDITOR) != 0
    }
    fn get_editor_rect(&self) -> Option<PluginRect> {
        let mut rect_ptr: *mut ERect = std::ptr::null_mut();
        unsafe {
            ((*self.effect).dispatcher)(
                self.effect,
                EFF_EDIT_GET_RECT,
                0,
                0,
                (&mut rect_ptr as *mut *mut ERect).cast(),
                0.0,
            );
            rect_ptr.as_ref().map(|rect| PluginRect {
                top: rect.top.into(),
                left: rect.left.into(),
                bottom: rect.bottom.into(),
                right: rect.right.into(),
            })
        }
    }

    fn open_editor(&mut self, parent_hwnd: isize) -> bool {
        if !self.has_editor() || parent_hwnd == 0 {
            return false;
        }

        unsafe {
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
        self.editor_open = true;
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
            dispatcher(
                self.effect,
                EFF_GET_CHUNK,
                0,
                0,
                &mut ptr as *mut _ as *mut c_void,
                0.0,
            )
        };

        if len > 0 && len <= 64 * 1024 * 1024 && !ptr.is_null() {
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
        res >= 0
    }

    fn num_params(&self) -> usize {
        unsafe { (*self.effect).num_params.max(0) as usize }
    }

    fn get_param(&self, index: usize) -> f32 {
        unsafe {
            if let Some(get_fn) = (*self.effect).get_parameter {
                get_fn(self.effect, index as i32)
            } else {
                0.0
            }
        }
    }

    fn set_param(&mut self, index: usize, value: f32) {
        unsafe {
            if let Some(set_fn) = (*self.effect).set_parameter {
                set_fn(self.effect, index as i32, value);
            }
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

impl BlockProcessor for Vst2Audio {
    fn process(&mut self, inputs: &[&[f32]], outputs: &mut [&mut [f32]], frames: usize) {
        if self.effect.is_null()
            || frames > self.block
            || inputs.len() < 2
            || outputs.len() < 2
            || inputs[..2].iter().any(|ch| ch.len() < frames)
            || outputs[..2].iter().any(|ch| ch.len() < frames)
        {
            return;
        }
        let (ins, outs) = unsafe {
            (
                (*self.effect).num_inputs as usize,
                (*self.effect).num_outputs as usize,
            )
        };
        if ins > 64 || outs > 2 + self.spare.len() / self.block {
            return;
        }
        let mut sources = [self.silent.as_ptr(); 64];
        let mut targets = [std::ptr::null_mut(); 64];
        for (target, source) in sources.iter_mut().zip(&inputs[..2]) {
            *target = source.as_ptr();
        }
        if ins == 1 {
            for (index, sample) in self.mono[..frames].iter_mut().enumerate() {
                *sample = (inputs[0][index] + inputs[1][index]) * 0.5;
            }
            sources[0] = self.mono.as_ptr();
        }
        for (target, channel) in targets.iter_mut().zip(&mut outputs[..2]) {
            *target = channel.as_mut_ptr();
        }
        for (target, channel) in targets[2..]
            .iter_mut()
            .zip(self.spare.chunks_exact_mut(self.block))
        {
            *target = channel.as_mut_ptr();
        }
        let position = self.position.load(Ordering::Relaxed);
        let previous = PROCESSING.replace(Some((
            self.effect as usize,
            self.rate,
            self.block as isize,
            position,
        )));
        unsafe {
            if let Some(process) = (*self.effect).process_replacing {
                process(
                    self.effect,
                    sources.as_ptr(),
                    targets.as_mut_ptr(),
                    frames as i32,
                );
            } else if let Some(process) = (*self.effect).process {
                for &target in &targets[..outs] {
                    std::ptr::write_bytes(target, 0, frames);
                }
                process(
                    self.effect,
                    sources.as_ptr(),
                    targets.as_mut_ptr(),
                    frames as i32,
                );
            }
        }
        PROCESSING.set(previous);
        if outs == 1 {
            let (left, right) = outputs.split_at_mut(1);
            right[0][..frames].copy_from_slice(&left[0][..frames]);
        }
        self.position
            .store(position.wrapping_add(frames as u64), Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surround_buffers_and_host_time_follow_each_short_block() {
        type Observation = (isize, isize, isize, usize, u64, u64);
        extern "C" fn dispatch(
            _: *mut AEffect,
            _: i32,
            _: i32,
            _: isize,
            _: *mut c_void,
            _: f32,
        ) -> isize {
            0
        }
        extern "C" fn process(
            effect: *mut AEffect,
            inputs: *const *const f32,
            outputs: *mut *mut f32,
            frames: i32,
        ) {
            unsafe {
                let query = |opcode| host_callback(effect, opcode, 0, 0, std::ptr::null_mut(), 0.0);
                let time = &*(query(7) as *const VstTimeInfo);
                (*(*effect).user.cast::<Vec<Observation>>()).push((
                    query(16),
                    query(17),
                    query(23),
                    frames as usize,
                    time.sample_pos as u64,
                    time.sample_rate as u64,
                ));
                for channel in 0..6 {
                    for frame in 0..frames as usize {
                        *(*outputs.add(channel)).add(frame) =
                            *(*inputs.add(channel)).add(frame) + channel as f32;
                    }
                }
            }
        }
        let mut observed = Vec::<Observation>::new();
        let mut effect = AEffect {
            magic: VST_MAGIC,
            dispatcher: dispatch,
            process: None,
            process_replacing: Some(process),
            set_parameter: None,
            get_parameter: None,
            num_programs: 1,
            num_params: 0,
            num_inputs: 6,
            num_outputs: 6,
            flags: 0,
            resvd1: 0,
            resvd2: 0,
            initial_delay: 0,
            real_qualities: 0,
            off_qualities: 0,
            io_ratio: 1.0,
            object: std::ptr::null_mut(),
            user: (&mut observed as *mut Vec<Observation>).cast(),
            unique_id: 1,
            version: 1,
        };
        let mut audio = Vst2Audio {
            effect: &mut effect,
            rate: 44100,
            block: 64,
            position: Arc::default(),
            silent: vec![0.0; 64],
            spare: vec![0.0; 64 * 4],
            mono: vec![0.0; 64],
        };
        for frames in [37, 13] {
            let mut left = [9.0; 64];
            let mut right = [9.0; 64];
            audio.process(
                &[&[0.25; 64], &[0.5; 64]],
                &mut [&mut left, &mut right],
                frames,
            );
            assert!(left[..frames].iter().all(|sample| *sample == 0.25));
            assert!(right[..frames].iter().all(|sample| *sample == 1.5));
            assert_eq!([left[frames], right[frames]], [9.0; 2]);
            for (index, channel) in audio.spare.as_chunks::<64>().0.iter().enumerate() {
                assert!(channel[..frames]
                    .iter()
                    .all(|sample| *sample == (index + 2) as f32));
            }
        }
        assert_eq!(
            observed,
            [(44100, 64, 2, 37, 0, 44100), (44100, 64, 2, 13, 37, 44100)]
        );
    }
}
