use crate::plugin::{BlockProcessor, PluginInstance, PluginRect, SharedProcessor};
use crate::vst3_host::{plug_frame, Changes, Handler, Host, MemoryStream};
use libloading::Library;
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    ffi::{c_char, c_void},
    path::{Path, PathBuf},
    ptr,
    sync::{Arc, OnceLock, Weak},
};
use vst3::{
    ComPtr, ComWrapper, Interface,
    Steinberg::{Vst::*, *},
};

struct Module(Library);
impl Module {
    fn open(path: &Path) -> Result<Arc<Self>, String> {
        let binary = if path.is_dir() {
            let arch = if cfg!(target_arch = "aarch64") {
                "arm64-win"
            } else {
                "x86_64-win"
            };
            let dir = path.join("Contents").join(arch);
            let named = dir.join(path.file_name().ok_or("无效的插件路径")?);
            if named.is_file() {
                named
            } else {
                std::fs::read_dir(dir)
                    .map_err(|e| e.to_string())?
                    .flatten()
                    .map(|entry| entry.path())
                    .find(|p| {
                        p.extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("vst3"))
                    })
                    .ok_or("插件包中缺少 Windows 模块")?
            }
        } else {
            path.to_owned()
        };
        let binary = binary.canonicalize().map_err(|e| e.to_string())?;
        static MODULES: OnceLock<Mutex<HashMap<PathBuf, Weak<Module>>>> = OnceLock::new();
        let mut modules = MODULES.get_or_init(Default::default).lock();
        if let Some(module) = modules.get(&binary).and_then(Weak::upgrade) {
            return Ok(module);
        }
        let library = unsafe { Library::new(&binary) }.map_err(|e| e.to_string())?;
        unsafe {
            library
                .get::<unsafe extern "system" fn() -> *mut IPluginFactory>(b"GetPluginFactory\0")
                .map_err(|e| e.to_string())?;
            if let Ok(init) = library.get::<unsafe extern "system" fn() -> bool>(b"InitDll\0") {
                if !init() {
                    return Err("InitDll 失败".into());
                }
            }
        }
        let module = Arc::new(Self(library));
        modules.insert(binary, Arc::downgrade(&module));
        Ok(module)
    }
}
impl Drop for Module {
    fn drop(&mut self) {
        unsafe {
            if let Ok(exit) = self
                .0
                .get::<unsafe extern "system" fn() -> bool>(b"ExitDll\0")
            {
                exit();
            }
        }
    }
}

fn text(chars: &[c_char]) -> String {
    String::from_utf8_lossy(
        &chars
            .iter()
            .take_while(|&&ch| ch != 0)
            .map(|&ch| ch as u8)
            .collect::<Vec<_>>(),
    )
    .into_owned()
}
fn check(result: tresult, operation: &str) -> Result<(), String> {
    if result == kResultOk {
        Ok(())
    } else {
        Err(format!("{operation} (0x{result:08x})"))
    }
}
unsafe fn create<I: Interface>(
    factory: &ComPtr<IPluginFactory>,
    class: &TUID,
    iid: &TUID,
) -> Result<ComPtr<I>, String> {
    let mut object = ptr::null_mut();
    check(
        factory.createInstance(class.as_ptr(), iid.as_ptr(), &mut object),
        "createInstance",
    )?;
    ComPtr::from_raw(object.cast()).ok_or_else(|| "插件返回空接口".into())
}
fn stream_ptr(stream: &ComWrapper<MemoryStream>) -> *mut IBStream {
    stream.as_com_ref::<IBStream>().unwrap().as_ptr()
}

pub struct Vst3Plugin {
    component: ComPtr<IComponent>,
    processor: ComPtr<IAudioProcessor>,
    controller: Option<ComPtr<IEditController>>,
    connections: Option<(ComPtr<IConnectionPoint>, ComPtr<IConnectionPoint>)>,
    view: Option<ComPtr<IPlugView>>,
    frame: Option<ComPtr<IPlugFrame>>,
    _host: ComWrapper<Host>,
    handler: ComWrapper<Handler>,
    changes: ComWrapper<Changes>,
    parameters: Vec<ParameterInfo>,
    initialized: bool,
    separate: bool,
    active: bool,
    processing: bool,
    attached: bool,
    path: PathBuf,
    name: String,
    vendor: String,
    bypassed: bool,
    channels: [usize; 2],
    audio: Option<Arc<Mutex<Vst3Audio>>>,
    _module: Arc<Module>,
}
unsafe impl Send for Vst3Plugin {}

impl Vst3Plugin {
    pub fn load(path: &Path, rate: f32, block: usize) -> Result<Self, String> {
        Self::load_with_sizes(path, rate, block, &[0, 1])
    }
    fn load_with_sizes(
        path: &Path,
        rate: f32,
        block: usize,
        sizes: &[i32],
    ) -> Result<Self, String> {
        if !(1..=8192).contains(&block) || !rate.is_finite() || rate <= 0.0 {
            return Err("无效的插件处理格式".into());
        }
        let module = Module::open(path)?;
        unsafe {
            let get_factory = module
                .0
                .get::<unsafe extern "system" fn() -> *mut IPluginFactory>(b"GetPluginFactory\0")
                .map_err(|e| e.to_string())?;
            let factory = ComPtr::from_raw(get_factory()).ok_or("GetPluginFactory 返回空指针")?;
            let host = ComWrapper::new(Host);
            let context = host
                .as_com_ref::<IHostApplication>()
                .unwrap()
                .as_ptr()
                .cast();
            if let Some(factory3) = factory.cast::<IPluginFactory3>() {
                factory3.setHostContext(context);
            }
            let mut factory_info = std::mem::zeroed();
            factory.getFactoryInfo(&mut factory_info);
            let class = (0..factory.countClasses())
                .find_map(|index| {
                    let mut info: PClassInfo = std::mem::zeroed();
                    (factory.getClassInfo(index, &mut info) == kResultOk
                        && text(&info.category) == "Audio Module Class")
                        .then_some(info)
                })
                .ok_or("插件中没有音频处理类")?;
            let component: ComPtr<IComponent> = create(&factory, &class.cid, &IComponent_iid)?;
            let processor = component
                .cast::<IAudioProcessor>()
                .ok_or("插件没有 IAudioProcessor")?;
            let (handler, changes) = Changes::new(&[]);
            let mut plugin = Self {
                component,
                processor,
                controller: None,
                connections: None,
                view: None,
                frame: None,
                _host: host,
                handler,
                changes,
                parameters: vec![],
                initialized: false,
                separate: false,
                active: false,
                processing: false,
                attached: false,
                path: path.into(),
                name: text(&class.name),
                vendor: text(&factory_info.vendor),
                bypassed: false,
                channels: [0; 2],
                audio: None,
                _module: module,
            };
            check(
                plugin.component.initialize(context),
                "IComponent::initialize",
            )?;
            plugin.initialized = true;
            plugin.controller = plugin.component.cast::<IEditController>();
            if plugin.controller.is_none() {
                let mut cid = [0; 16];
                if plugin.component.getControllerClassId(&mut cid) == kResultOk {
                    let controller: ComPtr<IEditController> =
                        create(&factory, &cid, &IEditController_iid)?;
                    check(
                        controller.initialize(context),
                        "IEditController::initialize",
                    )?;
                    plugin.separate = true;
                    plugin.controller = Some(controller);
                }
            }
            if let Some(controller) = &plugin.controller {
                plugin.parameters = (0..controller.getParameterCount().clamp(0, 65536))
                    .filter_map(|index| {
                        let mut info = std::mem::zeroed();
                        (controller.getParameterInfo(index, &mut info) == kResultOk).then_some(info)
                    })
                    .collect();
                (plugin.handler, plugin.changes) = Changes::new(
                    &plugin
                        .parameters
                        .iter()
                        .map(|info| info.id)
                        .collect::<Vec<_>>(),
                );
                controller.setComponentHandler(
                    plugin
                        .handler
                        .as_com_ref::<IComponentHandler>()
                        .unwrap()
                        .as_ptr(),
                );
                if plugin.separate {
                    if let (Some(source), Some(dest)) = (
                        plugin.component.cast::<IConnectionPoint>(),
                        controller.cast::<IConnectionPoint>(),
                    ) {
                        check(source.connect(dest.as_ptr()), "连接组件")?;
                        if let Err(error) = check(dest.connect(source.as_ptr()), "连接控制器")
                        {
                            source.disconnect(dest.as_ptr());
                            return Err(error);
                        }
                        plugin.connections = Some((source, dest));
                    }
                }
                let memory = MemoryStream::new(&[]);
                if plugin.component.getState(stream_ptr(&memory)) == kResultOk {
                    memory.seek(0, 0, ptr::null_mut());
                    controller.setComponentState(stream_ptr(&memory));
                }
                plugin.view = ComPtr::from_raw(controller.createView(c"editor".as_ptr()))
                    .filter(|view| view.isPlatformTypeSupported(c"HWND".as_ptr()) == kResultOk);
            }
            let precision = sizes
                .iter()
                .copied()
                .find(|&size| plugin.processor.canProcessSampleSize(size) == kResultOk)
                .ok_or("插件缺少可用的浮点处理格式")?;
            let mut arrangements = [Vec::new(), Vec::new()];
            for (direction, buses) in arrangements.iter_mut().enumerate() {
                let count = plugin.component.getBusCount(0, direction as i32);
                if !(0..=64).contains(&count) || direction == 0 && count == 0 {
                    return Err("需要带音频输入的效果器".into());
                }
                for index in 0..count {
                    let mut arrangement = 0;
                    check(
                        plugin.processor.getBusArrangement(
                            direction as i32,
                            index,
                            &mut arrangement,
                        ),
                        "getBusArrangement",
                    )?;
                    buses.push(if index == 0 {
                        SpeakerArr::kStereo
                    } else {
                        arrangement
                    });
                }
            }
            let [ins, outs] = &mut arrangements;
            plugin.processor.setBusArrangements(
                ins.as_mut_ptr(),
                ins.len() as i32,
                outs.as_mut_ptr(),
                outs.len() as i32,
            );
            for (direction, buses) in arrangements.iter_mut().enumerate() {
                for (index, actual) in buses.iter_mut().enumerate() {
                    check(
                        plugin
                            .processor
                            .getBusArrangement(direction as i32, index as i32, actual),
                        "总线格式",
                    )?;
                    let count = actual.count_ones() as usize;
                    if index == 0 {
                        if !(1..=2).contains(&count) {
                            return Err(format!("主总线需要 {count} 声道"));
                        }
                        plugin.channels[direction] = count;
                        check(
                            plugin.component.activateBus(0, direction as i32, 0, 1),
                            "activateBus",
                        )?;
                    } else {
                        check(
                            plugin
                                .component
                                .activateBus(0, direction as i32, index as i32, 0),
                            "停用辅助总线",
                        )?;
                    }
                }
            }
            let mut setup = ProcessSetup {
                processMode: 0,
                symbolicSampleSize: precision,
                maxSamplesPerBlock: block as i32,
                sampleRate: rate as f64,
            };
            check(
                plugin.processor.setupProcessing(&mut setup),
                "setupProcessing",
            )?;
            plugin.activate()?;
            plugin.audio = Some(Arc::new(Mutex::new(Vst3Audio {
                processor: plugin.processor.clone(),
                changes: plugin.changes.clone(),
                channels: plugin.channels,
                buses: arrangements.map(|arrangements| ProcessBuses::new(&arrangements)),
                double: (precision == 1).then(|| std::array::from_fn(|_| vec![0.0_f64; block])),
                mono: vec![0.0; block],
                rate: rate as f64,
                position: 0,
                enabled: true,
                _module: plugin._module.clone(),
            })));
            Ok(plugin)
        }
    }
    unsafe fn activate(&mut self) -> Result<(), String> {
        check(self.component.setActive(1), "setActive")?;
        self.active = true;
        let result = self.processor.setProcessing(1);
        if result != kNotImplemented {
            check(result, "setProcessing")?;
        }
        self.processing = true;
        if let Some(audio) = &self.audio {
            audio.lock().enabled = true;
        }
        Ok(())
    }
    unsafe fn deactivate(&mut self) {
        if let Some(audio) = &self.audio {
            audio.lock().enabled = false;
        }
        if self.processing {
            self.processor.setProcessing(0);
            self.processing = false;
        }
        if self.active {
            self.component.setActive(0);
            self.active = false;
        }
    }
}

impl Drop for Vst3Plugin {
    fn drop(&mut self) {
        self.close_editor();
        self.view.take();
        unsafe {
            self.deactivate();
            if let Some((source, dest)) = self.connections.take() {
                dest.disconnect(source.as_ptr());
                source.disconnect(dest.as_ptr());
            }
            if let Some(controller) = &self.controller {
                controller.setComponentHandler(ptr::null_mut());
                if self.separate {
                    controller.terminate();
                }
            }
            if self.initialized {
                self.component.terminate();
            }
        }
    }
}

struct Vst3Audio {
    processor: ComPtr<IAudioProcessor>,
    changes: ComWrapper<Changes>,
    channels: [usize; 2],
    buses: [ProcessBuses; 2],
    double: Option<[Vec<f64>; 4]>,
    mono: Vec<f32>,
    rate: f64,
    position: i64,
    enabled: bool,
    _module: Arc<Module>,
}

struct ProcessBuses {
    descriptors: Vec<AudioBusBuffers>,
    channels: Box<[*mut c_void]>,
}
unsafe impl Send for ProcessBuses {}

impl ProcessBuses {
    fn new(arrangements: &[u64]) -> Self {
        let mut channels = vec![
            ptr::null_mut::<c_void>();
            arrangements
                .iter()
                .map(|bus| bus.count_ones() as usize)
                .sum()
        ]
        .into_boxed_slice();
        let mut remaining = &mut channels[..];
        let descriptors = arrangements
            .iter()
            .map(|bus| {
                let count = bus.count_ones() as usize;
                let (pointers, tail) = std::mem::take(&mut remaining).split_at_mut(count);
                remaining = tail;
                AudioBusBuffers {
                    numChannels: count as i32,
                    silenceFlags: 0,
                    __field0: AudioBusBuffers__type0 {
                        channelBuffers32: pointers.as_mut_ptr().cast(),
                    },
                }
            })
            .collect();
        Self {
            descriptors,
            channels,
        }
    }
    fn prepare(&mut self, main: [*mut c_void; 2]) -> *mut AudioBusBuffers {
        let Some(first) = self.descriptors.first_mut() else {
            return ptr::null_mut();
        };
        let count = first.numChannels as usize;
        self.channels[..count].copy_from_slice(&main[..count]);
        first.silenceFlags = 0;
        for other in &mut self.descriptors[1..] {
            other.silenceFlags = u64::MAX;
        }
        self.descriptors.as_mut_ptr()
    }
}
impl BlockProcessor for Vst3Audio {
    fn process(&mut self, inputs: &[&[f32]], outputs: &mut [&mut [f32]], frames: usize) {
        if !self.enabled
            || frames > self.mono.len()
            || inputs.len() < 2
            || outputs.len() < 2
            || inputs[..2].iter().any(|ch| ch.len() < frames)
            || outputs[..2].iter().any(|ch| ch.len() < frames)
        {
            return;
        }
        if self.channels[0] == 1 {
            for (index, mono) in self.mono[..frames].iter_mut().enumerate() {
                *mono = 0.5 * (inputs[0][index] + inputs[1][index]);
            }
        }
        let left = if self.channels[0] == 1 {
            &self.mono[..frames]
        } else {
            inputs[0]
        };
        let (sources, destinations) = if let Some([in_l, in_r, out_l, out_r]) = &mut self.double {
            for (dest, source) in [(&mut *in_l, left), (&mut *in_r, inputs[1])] {
                for (value, sample) in dest[..frames].iter_mut().zip(source) {
                    *value = f64::from(*sample);
                }
            }
            (
                [in_l.as_mut_ptr().cast(), in_r.as_mut_ptr().cast()],
                [out_l.as_mut_ptr().cast(), out_r.as_mut_ptr().cast()],
            )
        } else {
            (
                [
                    left.as_ptr().cast_mut().cast(),
                    inputs[1].as_ptr().cast_mut().cast(),
                ],
                [
                    outputs[0].as_mut_ptr().cast(),
                    outputs[1].as_mut_ptr().cast(),
                ],
            )
        };
        unsafe {
            let mut context: ProcessContext = std::mem::zeroed();
            context.sampleRate = self.rate;
            context.projectTimeSamples = self.position;
            context.state = 1 << 1;
            let mut data: ProcessData = std::mem::zeroed();
            data.symbolicSampleSize = i32::from(self.double.is_some());
            data.numSamples = frames as i32;
            data.numInputs = self.buses[0].descriptors.len() as i32;
            data.inputs = self.buses[0].prepare(sources);
            data.numOutputs = self.buses[1].descriptors.len() as i32;
            data.outputs = self.buses[1].prepare(destinations);
            data.processContext = &mut context;
            if self.changes.collect() {
                data.inputParameterChanges = self
                    .changes
                    .as_com_ref::<IParameterChanges>()
                    .unwrap()
                    .as_ptr();
            }
            if self.processor.process(&mut data) == kResultOk {
                for (index, channel) in outputs.iter_mut().enumerate().take(self.channels[1]) {
                    if self.buses[1].descriptors[0].silenceFlags & (1 << index) != 0 {
                        channel[..frames].fill(0.0);
                    } else if let Some(double) = &self.double {
                        for (value, source) in channel[..frames].iter_mut().zip(&double[2 + index])
                        {
                            *value = *source as f32;
                        }
                    }
                }
                if self.channels[1] == 1 {
                    let (left, right) = outputs.split_at_mut(1);
                    right[0][..frames].copy_from_slice(&left[0][..frames]);
                }
            } else {
                for (dest, source) in outputs.iter_mut().zip(inputs) {
                    dest[..frames].copy_from_slice(&source[..frames]);
                }
            }
        }
        self.position += frames as i64;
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
        self.channels[0]
    }
    fn num_outputs(&self) -> usize {
        self.channels[1]
    }
    fn realtime(&self) -> Option<SharedProcessor> {
        self.audio
            .as_ref()
            .map(|audio| audio.clone() as SharedProcessor)
    }
    fn process(&mut self, inputs: &[&[f32]], outputs: &mut [&mut [f32]], frames: usize) {
        if !self.bypassed {
            if let Some(audio) = &self.audio {
                audio.lock().process(inputs, outputs, frames);
            }
        }
    }
    fn save_controller_parameters(&self) -> bool {
        true
    }
    fn has_editor(&self) -> bool {
        self.view.is_some()
    }
    fn get_editor_rect(&self) -> Option<PluginRect> {
        let view = self.view.as_ref()?;
        unsafe {
            let mut rect = std::mem::zeroed();
            (view.getSize(&mut rect) == kResultOk).then_some(PluginRect {
                left: rect.left,
                top: rect.top,
                right: rect.right,
                bottom: rect.bottom,
            })
        }
    }
    fn open_editor(&mut self, hwnd: isize) -> bool {
        if hwnd == 0 {
            return false;
        }
        if let Some(view) = &self.view {
            unsafe {
                let frame = plug_frame(hwnd);
                view.setFrame(frame.as_ptr());
                self.attached = view.attached(hwnd as *mut c_void, c"HWND".as_ptr()) == kResultOk;
                if self.attached {
                    self.frame = Some(frame);
                } else {
                    view.setFrame(ptr::null_mut());
                }
            }
        }
        self.attached
    }
    fn close_editor(&mut self) {
        if self.attached {
            if let Some(view) = &self.view {
                unsafe {
                    view.removed();
                    view.setFrame(ptr::null_mut());
                }
            }
            self.attached = false;
            self.frame.take();
        }
    }
    fn editor_scale(&mut self, scale: f32) {
        if let Some(support) = self
            .view
            .as_ref()
            .and_then(|view| view.cast::<IPlugViewContentScaleSupport>())
        {
            unsafe {
                support.setContentScaleFactor(scale);
            }
        }
    }
    fn is_bypassed(&self) -> bool {
        self.bypassed
    }
    fn set_bypassed(&mut self, value: bool) {
        self.bypassed = value;
    }
    fn get_state(&self) -> Option<Vec<u8>> {
        let component = MemoryStream::new(&[]);
        let controller = MemoryStream::new(&[]);
        unsafe {
            let first = if self.component.getState(stream_ptr(&component)) == kResultOk {
                component.bytes()
            } else {
                Vec::new()
            };
            let second = self
                .controller
                .as_ref()
                .filter(|ctrl| ctrl.getState(stream_ptr(&controller)) == kResultOk)
                .map(|_| controller.bytes())
                .unwrap_or_default();
            if first.is_empty() && second.is_empty() {
                return None;
            }
            let mut bytes = b"LVS3".to_vec();
            bytes.extend_from_slice(&(first.len() as u32).to_le_bytes());
            bytes.extend(first);
            bytes.extend(second);
            Some(bytes)
        }
    }
    fn set_state(&mut self, bytes: &[u8]) -> bool {
        if bytes.get(..4) != Some(b"LVS3") || bytes.len() < 8 {
            return false;
        }
        let size = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        let Some((first, second)) = bytes[8..].split_at_checked(size) else {
            return false;
        };
        unsafe {
            self.deactivate();
            let memory = MemoryStream::new(first);
            let mut ok =
                first.is_empty() || self.component.setState(stream_ptr(&memory)) == kResultOk;
            if let Some(controller) = &self.controller {
                if ok && !first.is_empty() {
                    memory.seek(0, 0, ptr::null_mut());
                    let result = controller.setComponentState(stream_ptr(&memory));
                    ok = result == kResultOk || result == kNotImplemented;
                }
                if !second.is_empty() {
                    ok &= controller.setState(stream_ptr(&MemoryStream::new(second))) == kResultOk;
                }
            } else {
                ok &= second.is_empty();
            }
            self.activate().is_ok() && ok
        }
    }
    fn num_params(&self) -> usize {
        self.parameters.len()
    }
    fn get_param(&self, index: usize) -> f32 {
        self.controller
            .as_ref()
            .zip(self.parameters.get(index))
            .map_or(0.0, |(ctrl, info)| unsafe {
                ctrl.getParamNormalized(info.id) as f32
            })
    }
    fn set_param(&mut self, index: usize, value: f32) {
        if let (Some(ctrl), Some(info)) = (&self.controller, self.parameters.get(index)) {
            if info.flags & ParameterInfo_::ParameterFlags_::kIsReadOnly != 0 {
                return;
            }
            let value = value.clamp(0.0, 1.0) as f64;
            unsafe {
                ctrl.setParamNormalized(info.id, value);
            }
            self.handler.edit(info.id, value);
        }
    }
    fn get_param_name(&self, index: usize) -> String {
        self.parameters
            .get(index)
            .map(|info| {
                String::from_utf16_lossy(
                    &info.title[..info
                        .title
                        .iter()
                        .position(|&ch| ch == 0)
                        .unwrap_or(info.title.len())],
                )
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inactive_bus_keeps_negotiated_channel_pointers() {
        let mut layout = ProcessBuses::new(&[SpeakerArr::kStereo, SpeakerArr::k51]);
        let mut channels = [1.0_f32, 2.0];
        let main = channels
            .each_mut()
            .map(|value| std::ptr::from_mut(value).cast());
        let descriptors = layout.prepare(main);
        unsafe {
            assert_eq!((*descriptors).numChannels, 2);
            assert_eq!(**(*descriptors).__field0.channelBuffers32, 1.0);
            let aux = &*descriptors.add(1);
            assert_eq!(aux.numChannels, 6);
            assert!(std::slice::from_raw_parts(aux.__field0.channelBuffers32, 6)
                .iter()
                .all(|channel| channel.is_null()));
        }
    }
    #[test]
    #[ignore = "requires a double-precision SDK effect in LINEIN_TEST_GAIN"]
    fn sdk_double_precision_blocks() {
        let path = PathBuf::from(std::env::var_os("LINEIN_TEST_GAIN").unwrap());
        let mut plugin = Vst3Plugin::load_with_sizes(&path, 44100.0, 64, &[1]).unwrap();
        plugin.set_param(0, 0.25);
        let (mut left, mut right) = ([0.0; 37], [0.0; 37]);
        plugin.process(&[&[0.5; 37], &[0.25; 37]], &mut [&mut left, &mut right], 37);
        assert_eq!((left, right), ([0.125; 37], [0.0625; 37]));
    }
}
