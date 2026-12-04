use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};
use vst_host::{
    plugin::{PluginInstance, PluginRect},
    rack::{PluginPreset, PluginRack, PluginSlot, RackPreset},
    scanner::VstScanner,
};

struct Analyzer;
impl PluginInstance for Analyzer {
    fn name(&self) -> String {
        "Test analyzer".into()
    }
    fn vendor(&self) -> String {
        String::new()
    }
    fn path(&self) -> &Path {
        Path::new("test-analyzer.dll")
    }
    fn num_inputs(&self) -> usize {
        2
    }
    fn num_outputs(&self) -> usize {
        0
    }
    fn process(&mut self, _: &[&[f32]], _: &mut [&mut [f32]], _: usize) {}
    fn has_editor(&self) -> bool {
        false
    }
    fn get_editor_rect(&self) -> Option<PluginRect> {
        None
    }
    fn open_editor(&mut self, _: isize) -> bool {
        false
    }
    fn close_editor(&mut self) {}
    fn is_bypassed(&self) -> bool {
        false
    }
    fn set_bypassed(&mut self, _: bool) {}
    fn get_state(&self) -> Option<Vec<u8>> {
        None
    }
    fn set_state(&mut self, _: &[u8]) -> bool {
        false
    }
    fn num_params(&self) -> usize {
        0
    }
    fn get_param(&self, _: usize) -> f32 {
        0.0
    }
    fn set_param(&mut self, _: usize, _: f32) {}
    fn get_param_name(&self, _: usize) -> String {
        String::new()
    }
}
fn missing() -> PluginPreset {
    PluginPreset {
        path: "missing-fixture/absent.vst3".into(),
        name: "丢失的效果".into(),
        bypassed: false,
        wet_dry: 0.7,
        state_base64: Some("AQID".into()),
        parameters: vec![],
    }
}
#[test]
fn analyzer_passthrough_and_missing_slot_round_trip() {
    let mut rack = PluginRack::new(48000.0, 64);
    let preset = RackPreset {
        name: "session".into(),
        plugins: vec![missing()],
    };
    rack.restore_session(&preset);
    assert!(rack.slots[0].error.is_some());
    assert_eq!(
        rack.save_preset("session").plugins[0].state_base64,
        preset.plugins[0].state_base64
    );
    rack.slots
        .push(PluginSlot::from_instance(missing(), Box::new(Analyzer)));
    let mut processor = rack.processor();
    let mut marker = [0.125; 514];
    processor.process(&mut marker, 257);
    assert_eq!(marker, [0.125; 514]);
    assert!(rack.load_preset(&preset).is_err());
    assert_eq!(rack.slots.len(), 2);
}

fn fixture(key: &str) -> PathBuf {
    PathBuf::from(
        std::env::var_os(key).unwrap_or_else(|| panic!("set {key} to the installed fixture path")),
    )
}
fn check_gain(processor: &mut vst_host::rack::RackProcessor, frames: usize) {
    let mut samples = vec![0.5; frames * 2];
    processor.process(&mut samples, frames);
    assert!(
        samples.iter().all(|sample| (*sample - 0.125).abs() < 1e-5),
        "gain mismatch: {}",
        samples[0]
    );
}
#[test]
#[ignore = "requires an installed SDK gain example in LINEIN_TEST_GAIN"]
fn sdk_gain_state_format_and_rollback() {
    let mut rack = PluginRack::new(48000.0, 256);
    rack.load_plugin(&fixture("LINEIN_TEST_GAIN")).unwrap();
    let plugin = rack.slots[0].plugin.as_ref().unwrap().clone();
    println!("gain fixture {}", plugin.lock().name());
    plugin.lock().set_param(0, 0.25);
    let mut processor = rack.processor();
    check_gain(&mut processor, 256);
    rack.slots[0].preset.bypassed = true;
    rack.slots[0].update_mix();
    let mut transition = [0.5_f32; 512];
    processor.process(&mut transition, 256);
    assert!(
        transition[0] > 0.125
            && transition[0] < 0.13
            && transition.windows(2).all(|pair| pair[0] <= pair[1])
    );
    assert_eq!(transition[511], 0.5);
    rack.slots[0].preset.bypassed = false;
    rack.slots[0].update_mix();
    transition.fill(0.5);
    processor.process(&mut transition, 256);
    check_gain(&mut processor, 64);
    let preset = rack.save_preset("fixture");
    assert!(preset.plugins[0].state_base64.is_some() || !preset.plugins[0].parameters.is_empty());
    let mut invalid = preset.clone();
    invalid.plugins.push(missing());
    assert!(rack.load_preset(&invalid).unwrap_err().contains("第 2 项"));
    check_gain(&mut processor, 64);
    rack.load_preset(&preset).unwrap();
    let mut changed = rack.reconfigured(44100.0, 64).unwrap();
    let mut processor = changed.processor();
    check_gain(&mut processor, 257);
    let blocks = Arc::new(AtomicUsize::new(0));
    let counted = blocks.clone();
    let audio = std::thread::spawn(move || {
        for _ in 0..4096 {
            check_gain(&mut processor, 64);
            counted.fetch_add(1, Ordering::Release);
        }
    });
    let directory = fixture("LINEIN_TEST_GAIN").parent().unwrap().to_owned();
    for _ in 0..10 {
        let _ = changed.save_preset("live");
        assert!(!VstScanner::scan_paths(std::slice::from_ref(&directory)).is_empty());
    }
    audio.join().unwrap();
    assert_eq!(blocks.load(Ordering::Acquire), 4096);
    changed.slots.clear();
}

#[test]
#[ignore = "requires an installed meter plugin in LINEIN_TEST_METER"]
fn installed_meter_preserves_audio_and_preset() {
    let mut rack = PluginRack::new(48000.0, 256);
    rack.load_plugin(&fixture("LINEIN_TEST_METER")).unwrap();
    let slot = &rack.slots[0];
    let plugin = slot.plugin.as_ref().unwrap().lock();
    println!(
        "{}: {} in / {} out, {} parameters, editor {:?}",
        plugin.name(),
        plugin.num_inputs(),
        plugin.num_outputs(),
        plugin.num_params(),
        plugin.get_editor_rect()
    );
    drop(plugin);
    let mut independent = rack.processor();
    let control = slot.plugin.as_ref().unwrap().lock();
    let (send, receive) = std::sync::mpsc::channel();
    let audio = std::thread::spawn(move || {
        let mut samples = [0.25_f32; 512];
        independent.process(&mut samples, 256);
        send.send(samples).unwrap();
    });
    let samples = receive.recv_timeout(std::time::Duration::from_secs(3));
    drop(control);
    audio.join().unwrap();
    assert!(samples
        .unwrap()
        .iter()
        .all(|value| (*value - 0.25).abs() < 1e-4));
    for (rate, block) in [(48000.0, 256), (44100.0, 64)] {
        let mut chain = rack.processor();
        let mut input = vec![0.25_f32; block * 2];
        for _ in 0..64 {
            input.fill(0.25);
            chain.process(&mut input, block);
        }
        let peak = input.iter().copied().fold(0.0_f32, f32::max);
        assert!((peak - 0.25).abs() < 1e-4, "passthrough {peak} at {rate}");
        let preset = rack.save_preset("meter");
        assert!(
            preset.plugins[0].state_base64.is_some() || !preset.plugins[0].parameters.is_empty()
        );
        rack.load_preset(&preset).unwrap();
        rack = rack.reconfigured(44100.0, 64).unwrap();
    }
}

#[test]
#[ignore = "opens the native SDK editor on a Windows desktop"]
fn native_non_square_editor_and_immediate_close() {
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
    };
    let initialized =
        unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) >= 0 };
    {
        let mut rack = PluginRack::new(48000.0, 256);
        rack.load_plugin(&fixture("LINEIN_TEST_GAIN")).unwrap();
        rack.slots[0]
            .plugin
            .as_ref()
            .unwrap()
            .lock()
            .set_param(0, 0.25);
        let mut processor = rack.processor();
        let blocks = Arc::new(AtomicUsize::new(0));
        let counted = blocks.clone();
        let (stop, running) = std::sync::mpsc::channel::<()>();
        let audio = std::thread::spawn(move || {
            while matches!(
                running.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Empty)
            ) {
                check_gain(&mut processor, 64);
                counted.fetch_add(1, Ordering::Release);
                std::thread::yield_now();
            }
        });
        for _ in 0..3 {
            rack.open_editor(0);
            assert!(rack.save_preset("editor").plugins[0].state_base64.is_some());
            let slot = &mut rack.slots[0];
            let editor = slot.editor.as_mut().unwrap();
            assert!(editor.is_open());
            let rect = slot
                .plugin
                .as_ref()
                .unwrap()
                .lock()
                .get_editor_rect()
                .unwrap();
            assert!(rect.width() > 0 && rect.height() > 0 && rect.width() != rect.height());
            println!("editor {} x {}", rect.width(), rect.height());
            editor.close_and_wait();
            assert!(!editor.is_open());
        }
        let control = rack.slots[0].plugin.as_ref().unwrap().lock();
        let start = blocks.load(Ordering::Acquire);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while blocks.load(Ordering::Acquire) < start + 64 && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        drop(control);
        stop.send(()).unwrap();
        audio.join().unwrap();
        assert!(blocks.load(Ordering::Acquire) >= start + 64);
        println!(
            "{} contiguous gain blocks across editor activity",
            blocks.load(Ordering::Acquire)
        );
    }
    if initialized {
        unsafe {
            CoUninitialize();
        }
    }
}
