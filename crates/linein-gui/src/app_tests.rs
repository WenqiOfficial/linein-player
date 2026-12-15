use super::*;
use egui::{Event, Key, Pos2, Rect, Vec2};
use serde::Serialize;

fn device(name: &str, input: bool) -> AudioDeviceInfo {
    AudioDeviceInfo {
        id: format!("WASAPI:{name}"),
        name: name.into(),
        device_type: if input {
            DeviceType::Input
        } else {
            DeviceType::Output
        },
        default_sample_rate: 48000,
        channels: 2,
        is_default: false,
        supported_sample_rates: vec![44100, 48000],
    }
}
#[test]
fn offline_legacy_session_survives_save_restart_and_reconnect() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let old = r#"{"master_sample_rate":44100,"master_gain":1,"auto_start":false,
        "inputs":[{"id":"Input:1:麦克风","name":"麦克风","device_type":"Input","gain":0.5,"pan":-0.2,"mute":true,"solo":true,"custom_sample_rate":96000,"custom_buffer_size":64}],
        "outputs":[{"id":"Output:7:耳机","name":"耳机","device_type":"Output","gain":0.8,"pan":0.25,"mute":false,"custom_sample_rate":44100,"custom_buffer_size":128}]}"#;
    std::fs::write(&path, old).unwrap();
    let mut app = LineInApp::from_config(ConfigManager::load_at(&path).unwrap());
    app.inventory(Catalog::default());
    app.engine.master_settings().write().gain = 0.9;
    app.snapshot();
    ConfigManager::save_at(&path, &app.config).unwrap();
    let keys: Vec<_> = app.tracks.iter().map(|track| track.key.clone()).collect();
    let mut reopened = LineInApp::from_config(ConfigManager::load_at(&path).unwrap());
    reopened.inventory(Catalog {
        inputs: vec![device("麦克风", true)],
        outputs: vec![device("耳机", false)],
    });
    reopened.snapshot();
    assert_eq!(
        (reopened.config.inputs.len(), reopened.config.outputs.len()),
        (1, 1)
    );
    let (input, output) = (&reopened.config.inputs[0], &reopened.config.outputs[0]);
    assert_eq!((&input.track_id, &output.track_id), (&keys[0], &keys[1]));
    assert_eq!(
        (
            input.gain,
            input.pan,
            input.mute,
            input.solo,
            input.custom_sample_rate,
            input.custom_buffer_size
        ),
        (0.5, -0.2, true, true, Some(96000), Some(64))
    );
    assert_eq!(
        (
            output.gain,
            output.pan,
            output.custom_sample_rate,
            output.custom_buffer_size
        ),
        (0.8, 0.25, Some(44100), Some(128))
    );
    assert_eq!(input.id, "WASAPI:麦克风");
    assert_eq!(output.id, "WASAPI:耳机");
    assert_eq!(reopened.config.master_gain, 0.9);
}

#[test]
fn atomic_write_failure_and_damaged_config_preserve_original_bytes() {
    struct Broken;
    impl Serialize for Broken {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("injected write failure"))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    ConfigManager::save_at(&path, &AppConfig::default()).unwrap();
    let original = std::fs::read(&path).unwrap();
    assert!(ConfigManager::write_json(&path, &Broken).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    std::fs::write(&path, "damaged").unwrap();
    assert!(ConfigManager::load_at(&path).is_err());
    ConfigManager::save_at(&path, &AppConfig::default()).unwrap();
    assert!(std::fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .any(|entry| std::fs::read(entry.path()).unwrap() == b"damaged"));
}

struct Screen {
    ctx: egui::Context,
    size: Vec2,
    scale: f32,
    time: f64,
    labels: Vec<(String, Rect, Rect)>,
}
impl Screen {
    fn new(width: f32, height: f32, scale: f32) -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        Theme::apply(&ctx);
        Self {
            ctx,
            size: Vec2::new(width, height),
            scale,
            time: 0.0,
            labels: vec![],
        }
    }
    fn frame(&mut self, app: &mut LineInApp, events: Vec<Event>) {
        self.time += 0.04;
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(self.scale);
        let output = self.ctx.run(input, |ctx| app.draw(ctx));
        let accessibility = output.platform_output.accesskit_update.as_ref().unwrap();
        assert!(
            accessibility
                .nodes
                .iter()
                .any(|(id, _)| *id == accessibility.focus),
            "unpublished keyboard focus after {:?}, dialog open: {}",
            accessibility.focus,
            app.dialog.is_some()
        );
        self.labels = output
            .shapes
            .into_iter()
            .filter_map(|item| {
                if let egui::Shape::Text(text) = item.shape {
                    Some((
                        text.galley.text().into(),
                        text.visual_bounding_rect(),
                        item.clip_rect,
                    ))
                } else {
                    None
                }
            })
            .collect();
    }
    fn pos(&self, label: &str) -> Pos2 {
        self.labels
            .iter()
            .filter(|(text, rect, clip)| text == label && clip.contains(rect.center()))
            .map(|(_, rect, _)| rect.center())
            .next_back()
            .unwrap_or_else(|| {
                panic!(
                    "missing {label}: {:?}",
                    self.labels.iter().map(|item| &item.0).collect::<Vec<_>>()
                )
            })
    }
    fn click(&mut self, app: &mut LineInApp, pos: Pos2) {
        self.click_with(app, pos, egui::PointerButton::Primary);
    }
    fn click_with(&mut self, app: &mut LineInApp, pos: Pos2, button: egui::PointerButton) {
        for pressed in [true, false] {
            self.frame(
                app,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
        self.frame(app, vec![]);
    }
    fn key(&mut self, app: &mut LineInApp, key: Key) {
        for pressed in [true, false] {
            self.frame(
                app,
                vec![Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers: Default::default(),
                }],
            );
        }
    }
    fn activate(&mut self, app: &mut LineInApp, label: &str) {
        for _ in 0..80 {
            let focused = self
                .ctx
                .memory(|memory| memory.focused())
                .and_then(|id| self.ctx.read_response(id));
            if focused.is_some_and(|response| {
                response.enabled() && response.rect.contains(self.pos(label))
            }) {
                self.key(app, Key::Enter);
                return;
            }
            self.key(app, Key::Tab);
        }
        panic!("Tab could not reach {label}");
    }
}

#[test]
fn transport_readings_stay_inside_window_at_breakpoints_and_dpi() {
    let mut app = LineInApp::from_config(AppConfig {
        master_sample_rate: 44100,
        ..Default::default()
    });
    let mut screen = Screen::new(680.0, 600.0, 1.0);
    for (width, height, scale) in [
        (680.0, 600.0, 1.0),
        (967.0, 600.0, 1.0),
        (969.0, 600.0, 1.0),
        (1280.0, 800.0, 1.0),
        (1366.0 / 1.5, 768.0 / 1.5, 1.5),
        (683.0, 384.0, 2.0),
        (420.0, 340.0, 2.0),
    ] {
        screen.size = Vec2::new(width, height);
        screen.scale = scale;
        screen.frame(&mut app, vec![]);
        screen.frame(&mut app, vec![]);
        for label in [
            "缺少输入",
            "添加输入",
            "总静音",
            "设置",
            "44.1 kHz · 256 帧 · 处理块 5.80 ms",
        ] {
            let (_, rect, clip) = screen
                .labels
                .iter()
                .find(|(text, _, _)| text == label)
                .unwrap();
            assert!(
                Rect::from_min_size(Pos2::ZERO, screen.size)
                    .expand(1.0)
                    .contains_rect(*rect)
                    && clip.expand(1.0).contains_rect(*rect),
                "{width} {label} {rect:?} {clip:?}"
            );
        }
    }
}

#[test]
fn picker_creates_route_and_scroll_preserves_all_gains() {
    let mut app = LineInApp::from_config(AppConfig::default());
    let inputs: Vec<_> = (0..8)
        .map(|index| {
            device(
                &format!("录音设备-{index} · 中文长名称外置多声道音频接口"),
                true,
            )
        })
        .collect();
    app.inventory(Catalog {
        inputs: inputs.clone(),
        outputs: vec![device("监听耳机", false)],
    });
    let mut screen = Screen::new(680.0, 600.0, 1.0);
    screen.frame(&mut app, vec![]);
    screen.frame(&mut app, vec![]);
    screen.click(&mut app, screen.pos("+"));
    assert!(matches!(app.dialog, Some(Dialog::Devices(true, None))));
    screen.click(&mut app, screen.pos(&inputs[0].name));
    assert_eq!(app.tracks.len(), 1);
    assert!(app.dialog.is_none());
    assert!(!app.engine.requested());
    for device in inputs.into_iter().skip(1) {
        app.choose_device(true, None, device);
    }
    screen.frame(&mut app, vec![]);
    let pos = screen.pos("音量") + egui::vec2(65.0, 0.0);
    screen.frame(
        &mut app,
        vec![
            Event::PointerMoved(pos),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -120.0),
                modifiers: Default::default(),
            },
        ],
    );
    assert!(app
        .tracks
        .iter()
        .all(|track| track.settings.read().gain == 1.0));
    assert_eq!(app.engine.master_settings().read().gain, 1.0);
    screen.click(&mut app, screen.pos("总静音"));
    assert!(app.engine.master_settings().read().mute);
    app.toggle_mute();
    assert!(!app.engine.master_settings().read().mute);
}

#[test]
fn keyboard_fader_steps_and_double_click_reset() {
    let mut app = LineInApp::from_config(AppConfig::default());
    let mut screen = Screen::new(680.0, 600.0, 1.0);
    screen.frame(&mut app, vec![]);
    screen.frame(&mut app, vec![]);
    let pos = screen.pos("音量") + egui::vec2(140.0, 0.0);
    screen.click(&mut app, pos);
    let before = app.engine.master_settings().read().gain;
    screen.key(&mut app, Key::ArrowRight);
    let after = app.engine.master_settings().read().gain;
    assert!((20.0 * (after / before).log10() - 0.1).abs() < 0.005);
    screen.time += 0.6;
    screen.click(&mut app, pos);
    screen.click(&mut app, pos);
    assert_eq!(app.engine.master_settings().read().gain, 1.0);
}

#[test]
fn rotary_pan_accepts_keyboard_and_returns_to_center() {
    let mut app = LineInApp::from_config(AppConfig::default());
    app.choose_device(true, None, device("测试输入", true));
    let mut screen = Screen::new(680.0, 600.0, 1.0);
    screen.frame(&mut app, vec![]);
    screen.frame(&mut app, vec![]);
    let knob = screen.pos("声像") + egui::vec2(0.0, 29.0);
    screen.click(&mut app, knob);
    screen.key(&mut app, Key::ArrowRight);
    assert!((app.tracks[0].settings.read().pan - 0.01).abs() < 1e-6);
    screen.time += 0.6;
    screen.click(&mut app, knob);
    screen.click(&mut app, knob);
    assert_eq!(app.tracks[0].settings.read().pan, 0.0);
}

#[test]
fn readouts_edit_independently_with_mouse_keyboard_and_cancel() {
    let mut app = LineInApp::from_config(AppConfig::default());
    app.choose_device(true, None, device("直输验收输入", true));
    let mut screen = Screen::new(680.0, 600.0, 1.0);
    screen.frame(&mut app, vec![]);
    screen.frame(&mut app, vec![]);
    let master = screen
        .labels
        .iter()
        .filter(|(label, ..)| label == "+0.00 dB")
        .map(|(_, rect, _)| rect.center())
        .max_by(|first, second| first.y.total_cmp(&second.y))
        .unwrap();
    screen.click(&mut app, master);
    screen.frame(&mut app, vec![Event::Paste("+12 dB".into())]);
    screen.key(&mut app, Key::Enter);
    assert_eq!(app.engine.master_settings().read().gain, 1.0);
    screen.key(&mut app, Key::Escape);

    screen.click_with(&mut app, master, egui::PointerButton::Secondary);
    screen.frame(&mut app, vec![Event::Paste("-48 dB".into())]);
    screen.key(&mut app, Key::Enter);
    assert!((app.engine.master_settings().read().gain - 10.0_f32.powf(-2.4)).abs() < 1e-7);
    assert_eq!(app.tracks[0].settings.read().gain, 1.0);

    screen.activate(&mut app, "+0.00 dB");
    screen.frame(&mut app, vec![Event::Paste("-inf".into())]);
    screen.key(&mut app, Key::Enter);
    assert_eq!(app.tracks[0].settings.read().gain, 0.0);

    screen.click_with(&mut app, screen.pos("C"), egui::PointerButton::Secondary);
    screen.frame(&mut app, vec![Event::Paste("L 27.5".into())]);
    screen.key(&mut app, Key::Enter);
    assert_eq!(app.tracks[0].settings.read().pan, -0.275);
    screen.click(&mut app, screen.pos("L 27.5"));
    screen.frame(&mut app, vec![Event::Paste("R100".into())]);
    screen.click(&mut app, screen.pos("声像"));
    assert_eq!(app.tracks[0].settings.read().pan, -0.275);
}

#[test]
fn changing_panels_cancels_readout_and_discards_missing_dialog_opener() {
    let mut app = LineInApp::from_config(AppConfig::default());
    app.choose_device(true, None, device("测试输入", true));
    let mut screen = Screen::new(680.0, 600.0, 1.0);
    screen.frame(&mut app, vec![]);
    screen.click(&mut app, screen.pos("C"));
    screen.frame(&mut app, vec![Event::Paste("R100".into())]);
    screen.click(&mut app, screen.pos("线路"));
    assert!(app.tab == Section::Wiring);
    screen.click(&mut app, screen.pos("输入"));
    assert_eq!(app.tracks[0].settings.read().pan, 0.0);

    screen.activate(&mut app, "添加输入");
    assert!(app.dialog.is_some());
    screen.size.x = 1280.0;
    screen.key(&mut app, Key::Escape);
    screen.frame(&mut app, vec![]);
    assert!(app.dialog.is_none());
    screen.click(&mut app, screen.pos("C"));
    screen.frame(&mut app, vec![Event::Paste("R25".into())]);
    screen.key(&mut app, Key::Enter);
    assert_eq!(app.tracks[0].settings.read().pan, 0.25);
}

#[test]
fn wiring_follows_track_count_and_animation_setting_survives_restart() {
    let mut app = LineInApp::from_config(serde_json::from_str("{}").unwrap());
    assert_eq!(app.config.animation, crate::config::Animation::Reduced);
    for (input, name) in [(true, "麦克风"), (true, "线路输入"), (false, "耳机")] {
        app.choose_device(input, None, device(name, input));
    }
    let mut screen = Screen::new(1280.0, 800.0, 1.0);
    screen.frame(&mut app, vec![]);
    assert_eq!(app.patchbay.jack_count(), 3);
    app.choose_device(false, None, device("音箱", false));
    screen.frame(&mut app, vec![]);
    assert_eq!(app.patchbay.jack_count(), 4);
    screen.size.x = 680.0;
    screen.frame(&mut app, vec![]);
    screen.frame(&mut app, vec![]);
    screen.click(&mut app, screen.pos("线路"));
    assert!(app.tab == Section::Wiring, "线路标签未激活");
    assert_eq!(app.patchbay.jack_count(), 4, "{:?}", screen.labels);
    assert!(screen.pos("总线").x > screen.pos("麦克风").x);
    assert!(screen.pos("总线").x < screen.pos("音箱").x);
    let removed = app.tracks.remove(0);
    app.engine.remove(&removed.key);
    screen.frame(&mut app, vec![]);
    assert_eq!(app.patchbay.jack_count(), 3);

    screen.click(&mut app, screen.pos("设置"));
    screen.click(&mut app, screen.pos("常规"));
    screen.click(&mut app, screen.pos("丰富"));
    assert_eq!(app.config.animation, crate::config::Animation::Rich);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    app.snapshot();
    ConfigManager::save_at(&path, &app.config).unwrap();
    assert_eq!(
        ConfigManager::load_at(&path).unwrap().animation,
        crate::config::Animation::Rich
    );
}

#[test]
fn scrolling_merges_routes_at_both_edges_in_wide_and_compact_layouts() {
    for width in [1280.0, 680.0] {
        let mut app = LineInApp::from_config(AppConfig::default());
        for index in 0..30 {
            app.choose_device(true, None, device(&format!("输入 {index}"), true));
            app.choose_device(false, None, device(&format!("输出 {index}"), false));
        }
        app.tab = Section::Wiring;
        let mut screen = Screen::new(width, 650.0, 1.0);
        screen.frame(&mut app, vec![]);
        assert_eq!(app.patchbay.edge_presence(), [[false, true]; 2]);
        let scroll = |x| {
            vec![
                Event::PointerMoved(Pos2::new(x, 290.0)),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: Vec2::new(0.0, -470.0),
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        for _ in 0..8 {
            screen.frame(&mut app, scroll(220.0));
            if width > 960.0 {
                screen.frame(&mut app, scroll(width - 180.0));
            }
            if app.patchbay.edge_presence() == [[true, true]; 2] {
                break;
            }
        }
        assert_eq!(app.patchbay.edge_presence(), [[true, true]; 2], "{width}");
        assert!(app.patchbay.jack_count() < 45);
    }
}

#[test]
fn keyboard_can_pick_both_ends_and_open_effects() {
    let mut app = LineInApp::from_config(AppConfig::default());
    app.inventory(Catalog {
        inputs: vec![device("麦克风", true)],
        outputs: vec![device("耳机", false)],
    });
    let mut screen = Screen::new(680.0, 600.0, 1.0);
    screen.frame(&mut app, vec![]);
    screen.frame(&mut app, vec![]);
    screen.key(&mut app, Key::Tab);
    screen.key(&mut app, Key::Enter);
    assert!(matches!(app.dialog, Some(Dialog::Devices(true, None))));
    screen.key(&mut app, Key::Tab);
    screen.key(&mut app, Key::Enter);
    assert_eq!(app.tracks.len(), 1);
    screen.activate(&mut app, "添加输出");
    assert!(matches!(app.dialog, Some(Dialog::Devices(false, None))));
    screen.key(&mut app, Key::Tab);
    screen.key(&mut app, Key::Enter);
    assert_eq!(app.engine.state(), EngineState::Ready);
    screen.activate(&mut app, "监听");
    assert!(app.engine.requested());
    screen.activate(&mut app, "总静音");
    assert!(app.engine.master_settings().read().mute);
    screen.activate(&mut app, "监听");
    assert!(!app.engine.requested());
    screen.activate(&mut app, "效果链");
    screen.activate(&mut app, "添加效果器");
    assert!(matches!(app.dialog, Some(Dialog::Effects)));
    screen.key(&mut app, Key::Escape);
    assert!(app.dialog.is_none());
    screen.key(&mut app, Key::Enter);
    assert!(matches!(app.dialog, Some(Dialog::Effects)));
    screen.key(&mut app, Key::Escape);
    let replacement = device("替换耳机", false);
    let original = app.tracks[1].key.clone();
    app.inventory(Catalog {
        inputs: vec![device("麦克风", true)],
        outputs: vec![replacement.clone()],
    });
    screen.activate(&mut app, "输出");
    screen.activate(&mut app, "更换设备");
    screen.key(&mut app, Key::Tab);
    screen.key(&mut app, Key::Enter);
    assert_eq!(
        (&app.tracks[1].key, &app.tracks[1].info.id),
        (&original, &replacement.id)
    );
    screen.activate(&mut app, "设置");
    assert!(app.settings_tab == SettingsTab::General);
    assert!(screen.pos("常规").x < screen.pos("音频").x);
    assert!(screen.pos("音频").x < screen.pos("插件目录").x);
    screen.pos(concat!("LineIn Player v", env!("CARGO_PKG_VERSION")));
    screen.activate(&mut app, "退出应用");
    assert!(app.quitting);
}

#[test]
fn immediate_exit_commits_latest_pending_edit() {
    use eframe::App;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let mut app = LineInApp::from_config(AppConfig::default());
    app.background = Some(Background::with_config_file(
        egui::Context::default(),
        path.clone(),
    ));
    app.choose_device(true, None, device("离线麦克风", true));
    app.queue_save();
    app.toggle_mute();
    app.on_exit(None);
    let config = ConfigManager::load_at(&path).unwrap();
    assert!(config.master_mute);
    assert_eq!(config.inputs[0].track_id, app.tracks[0].key);
}

#[test]
fn long_names_undo_and_scan_failure_remain_actionable() {
    let mut app = LineInApp::from_config(AppConfig {
        auto_start: false,
        ..Default::default()
    });
    let first = device(&format!("{}输入 01", "录音棚外置声卡".repeat(9)), true);
    let second = device(&format!("{}输入 02", "录音棚外置声卡".repeat(9)), true);
    app.inventory(Catalog {
        inputs: vec![first.clone(), second.clone()],
        outputs: vec![],
    });
    app.choose_device(true, None, first.clone());
    app.choose_device(true, None, second);
    let key = app.tracks[0].key.clone();
    let mut screen = Screen::new(680.0, 600.0, 1.0);
    screen.frame(&mut app, vec![]);
    screen.frame(&mut app, vec![]);
    assert!(screen
        .labels
        .iter()
        .any(|(name, _, _)| name.contains('…') && name.ends_with("01")));
    assert!(screen
        .labels
        .iter()
        .any(|(name, _, _)| name.contains('…') && name.ends_with("02")));
    let details = screen
        .labels
        .iter()
        .find(|(name, _, _)| name == "轨道详情")
        .unwrap()
        .1
        .center();
    screen.click(&mut app, details);
    for _ in 0..6 {
        screen.frame(&mut app, vec![]);
    }
    for _ in 0..10 {
        if screen
            .labels
            .iter()
            .any(|(label, rect, clip)| label == "移除" && clip.contains(rect.center()))
        {
            break;
        }
        screen.frame(
            &mut app,
            vec![
                Event::PointerMoved(egui::pos2(320.0, 400.0)),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -55.0),
                    modifiers: Default::default(),
                },
            ],
        );
        screen.frame(&mut app, vec![]);
    }
    screen.click(&mut app, screen.pos("移除"));
    assert_eq!(app.tracks.len(), 1);
    screen.click(&mut app, screen.pos("撤销移除"));
    assert_eq!(app.tracks[0].key, key);
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing");
    let (_, errors) = VstScanner::scan_with_errors(&[missing]);
    assert_eq!(errors.len(), 1);
    app.scan_errors = errors;
    app.open(Dialog::Effects);
    screen.frame(&mut app, vec![]);
    screen.frame(&mut app, vec![]);
    assert!(screen
        .labels
        .iter()
        .any(|(text, _, _)| text.contains("missing")));
    screen.activate(&mut app, "重新扫描");
    assert!(app.scanning);
}

#[test]
#[ignore = "requires SDK AGain in LINEIN_TEST_GAIN and a Windows editor window"]
fn scrolling_scanning_editing_and_saving_keep_gain_on_every_block() {
    use std::{
        sync::{atomic::AtomicUsize, mpsc, Arc},
        thread,
    };
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
    };
    let initialized =
        unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) >= 0 };
    let dir = tempfile::tempdir().unwrap();
    let fixture = PathBuf::from(std::env::var_os("LINEIN_TEST_GAIN").unwrap());
    {
        let mut app = LineInApp::from_config(AppConfig {
            auto_start: false,
            enable_system_vst_dirs: false,
            custom_vst_dirs: vec![fixture.parent().unwrap().to_owned()],
            ..Default::default()
        });
        let mut screen = Screen::new(680.0, 600.0, 1.0);
        app.background = Some(Background::with_config_file(
            screen.ctx.clone(),
            dir.path().join("config.json"),
        ));
        for index in 0..8 {
            app.choose_device(true, None, device(&format!("监听输入 {index}"), true));
        }
        app.scan();
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.scanning {
            assert!(Instant::now() < deadline);
            app.events();
            thread::sleep(Duration::from_millis(1));
        }
        let label = format!(
            "{} · VST3",
            app.plugins
                .iter()
                .find(|plugin| plugin.path == fixture)
                .unwrap()
                .name
        );
        app.add_action(Section::Effects);
        screen.frame(&mut app, vec![]);
        screen.frame(&mut app, vec![]);
        screen.click(&mut app, screen.pos(&label));
        assert!(app.dialog.is_none());
        screen.click_with(&mut app, screen.pos("100%"), egui::PointerButton::Secondary);
        screen.frame(&mut app, vec![Event::Paste("37.5%".into())]);
        screen.key(&mut app, Key::Enter);
        assert_eq!(app.rack.slots[0].preset.wet_dry, 0.375);
        app.snapshot();
        assert_eq!(
            app.config.vst_preset.as_ref().unwrap().plugins[0].wet_dry,
            0.375
        );
        screen.click(&mut app, screen.pos("37.5%"));
        screen.frame(&mut app, vec![Event::Paste("100".into())]);
        screen.key(&mut app, Key::Enter);
        assert_eq!(app.rack.slots[0].preset.wet_dry, 1.0);
        app.rack.slots[0]
            .plugin
            .as_ref()
            .unwrap()
            .lock()
            .set_param(0, 0.25);
        let mut processor = app.rack.processor();
        let blocks = Arc::new(AtomicUsize::new(0));
        let counted = blocks.clone();
        let (stop, running) = mpsc::channel::<()>();
        let audio = thread::spawn(move || {
            let mut samples = [0.5_f32; 128];
            while matches!(running.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                samples.fill(0.5);
                processor.process(&mut samples, 64);
                assert!(samples.iter().all(|value| (*value - 0.125).abs() < 1e-5));
                counted.fetch_add(1, Ordering::Release);
                thread::yield_now();
            }
        });
        app.tab = Section::Inputs;
        screen.frame(&mut app, vec![]);
        screen.frame(&mut app, vec![]);
        let pos = screen.pos("音量") + egui::vec2(65.0, 0.0);
        app.scan();
        for _ in 0..3 {
            app.rack.open_editor(0);
            let editor = app.rack.slots[0].editor.as_mut().unwrap();
            assert!(editor.is_open());
            editor.close_and_wait();
            screen.frame(
                &mut app,
                vec![
                    Event::PointerMoved(pos),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, -120.0),
                        modifiers: Default::default(),
                    },
                ],
            );
        }
        app.work(Work::SavePreset(
            "live".into(),
            app.rack.save_preset("live"),
        ));
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.scanning || app.presets.is_empty() || blocks.load(Ordering::Acquire) < 4096 {
            assert!(Instant::now() < deadline);
            app.events();
            thread::sleep(Duration::from_millis(1));
        }
        stop.send(()).unwrap();
        audio.join().unwrap();
        assert!(!app.plugins.is_empty() && app.scan_errors.is_empty());
        assert!(app
            .tracks
            .iter()
            .all(|track| track.settings.read().gain == 1.0));
        let preset = ConfigManager::load_preset(&app.presets[0].1).unwrap();
        assert_eq!(preset.plugins.len(), 1);
        println!(
            "{} verified GUI-concurrent blocks",
            blocks.load(Ordering::Acquire)
        );
    }
    if initialized {
        unsafe {
            CoUninitialize();
        }
    }
}

#[test]
#[ignore = "requires a native Windows desktop with its notification area"]
fn native_tray_hide_mute_restore_and_quit() {
    use std::{ptr, sync::mpsc, thread};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let target = path.clone();
    let saved = path.clone();
    let finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let exited = finished.clone();
    let (send, receive) = mpsc::channel::<[usize; 3]>();
    fn wait_for(mut condition: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(4);
        while !condition() {
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(15));
        }
        true
    }
    fn find_window(
        class: Option<&str>,
        title: Option<&str>,
    ) -> windows_sys::Win32::Foundation::HWND {
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<_>>();
        let class = class.map(wide);
        let title = title.map(wide);
        let mut found = ptr::null_mut();
        unsafe {
            loop {
                found = FindWindowExW(
                    ptr::null_mut(),
                    found,
                    class.as_ref().map_or(ptr::null(), |value| value.as_ptr()),
                    title.as_ref().map_or(ptr::null(), |value| value.as_ptr()),
                );
                if found.is_null() {
                    return found;
                }
                let mut pid = 0;
                GetWindowThreadProcessId(found, &mut pid);
                if pid == std::process::id() {
                    return found;
                }
            }
        }
    }
    let title = "LineIn · 托盘验收";
    let probe = thread::spawn(move || {
        let [show, mute, quit] = receive.recv_timeout(Duration::from_secs(10)).unwrap();
        let main = find_window(None, Some(title));
        let tray = find_window(Some("tray_icon_app"), None);
        assert!(!main.is_null() && !tray.is_null());
        unsafe {
            let visible = || IsWindowVisible(main) != 0;
            let shown = wait_for(visible);
            PostMessageW(main, WM_CLOSE, 0, 0);
            let hidden = wait_for(|| !visible());
            PostMessageW(tray, WM_COMMAND, mute, 0);
            let muted_while_hidden = wait_for(|| {
                ConfigManager::load_at(&saved).is_ok_and(|config| config.master_mute) && !visible()
            });
            PostMessageW(tray, WM_COMMAND, show, 0);
            let restored = wait_for(visible);
            if !restored {
                ShowWindowAsync(main, SW_SHOW);
            }
            PostMessageW(main, WM_CLOSE, 0, 0);
            let hidden_again = wait_for(|| !visible());
            PostMessageW(tray, WM_COMMAND, quit, 0);
            let exited = wait_for(|| exited.load(Ordering::Acquire));
            if !exited {
                ShowWindowAsync(main, SW_SHOW);
                PostMessageW(tray, WM_COMMAND, quit, 0);
            }
            [
                shown,
                hidden,
                muted_while_hidden,
                restored,
                hidden_again,
                exited,
            ]
        }
    });
    let options = eframe::NativeOptions {
        wgpu_options: crate::dx12_options(),
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([680.0, 600.0]),
        persist_window: false,
        event_loop_builder: Some(Box::new(|builder| {
            builder.with_any_thread(true);
        })),
        ..Default::default()
    };
    eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            let mut app = LineInApp::from_config(AppConfig {
                auto_start: false,
                ..Default::default()
            });
            Theme::apply(&cc.egui_ctx);
            app.choose_device(true, None, device("托盘验收输入", true));
            app.choose_device(false, None, device("托盘验收输出", false));
            app.dirty = None;
            app.engine.start();
            app.meters.start(cc.egui_ctx.clone());
            let tray = SystemTray::new(cc);
            assert!(tray.available());
            send.send(tray.commands).unwrap();
            app.tray = Some(tray);
            app.background = Some(Background::with_config_file(cc.egui_ctx.clone(), target));
            Ok(Box::new(app))
        }),
    )
    .unwrap();
    finished.store(true, Ordering::Release);
    assert_eq!(probe.join().unwrap(), [true; 6]);
    assert!(ConfigManager::load_at(&path).unwrap().master_mute);
}

#[test]
#[ignore = "measures process CPU and frame count on a native Windows desktop"]
fn native_silent_meter_render_load() {
    use std::sync::mpsc;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    use winit::platform::windows::EventLoopBuilderExtWindows;

    fn process_cpu() -> Duration {
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        assert_ne!(
            unsafe {
                GetProcessTimes(
                    GetCurrentProcess(),
                    &mut created,
                    &mut exited,
                    &mut kernel,
                    &mut user,
                )
            },
            0
        );
        let ticks =
            |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
    }

    struct Probe {
        app: LineInApp,
        created: Instant,
        start: Option<(Instant, Duration)>,
        frames: usize,
        result: mpsc::Sender<(usize, Duration, Duration)>,
    }

    impl eframe::App for Probe {
        fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
            self.app.update(ctx, frame);
            if self.created.elapsed() >= Duration::from_secs(5) && self.start.is_none() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            if self.created.elapsed() < Duration::from_secs(1) {
                return;
            }
            let (start, cpu) = *self
                .start
                .get_or_insert_with(|| (Instant::now(), process_cpu()));
            self.frames += 1;
            if start.elapsed() >= Duration::from_secs(3) {
                self.result
                    .send((self.frames, start.elapsed(), process_cpu() - cpu))
                    .unwrap();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    let options = eframe::NativeOptions {
        wgpu_options: crate::dx12_options(),
        viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 800.0]),
        persist_window: false,
        event_loop_builder: Some(Box::new(|builder| {
            builder.with_any_thread(true);
        })),
        ..Default::default()
    };
    let (result, receive) = mpsc::channel();
    eframe::run_native(
        "LineIn · 静音绘制开销",
        options,
        Box::new(move |cc| {
            Theme::apply(&cc.egui_ctx);
            let mut app = LineInApp::from_config(AppConfig::default());
            for index in 0..4 {
                app.choose_device(true, None, device(&format!("静音验收输入 {index}"), true));
                app.choose_device(false, None, device(&format!("静音验收输出 {index}"), false));
            }
            app.dirty = None;
            app.engine.start();
            app.meters.start(cc.egui_ctx.clone());
            let wake = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(5));
                wake.request_repaint();
            });
            Ok(Box::new(Probe {
                app,
                created: Instant::now(),
                start: None,
                frames: 0,
                result,
            }))
        }),
    )
    .unwrap();
    let (frames, elapsed, cpu) = receive.try_recv().unwrap();
    println!("Silent listening: {frames} frames in {elapsed:?}, process CPU {cpu:?}");
    assert!(frames as f64 / elapsed.as_secs_f64() <= 7.0);
}

#[test]
#[ignore = "moves focus to a second native Windows window while the main meter is active"]
fn native_unfocused_meter_cadence() {
    use std::sync::{mpsc, Arc};
    use std::thread;
    use winit::platform::windows::EventLoopBuilderExtWindows;

    struct Probe {
        app: LineInApp,
        started: Instant,
        helper_open: Arc<std::sync::atomic::AtomicBool>,
        helper_focused: Arc<std::sync::atomic::AtomicBool>,
        frames: Vec<Instant>,
        result: mpsc::Sender<(usize, Duration)>,
    }

    impl eframe::App for Probe {
        fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
            self.app.update(ctx, frame);
            let opened = self.helper_open.clone();
            let helper = self.helper_focused.clone();
            ctx.show_viewport_deferred(
                egui::ViewportId::from_hash_of("focus-probe"),
                egui::ViewportBuilder::default()
                    .with_title("LineIn · 焦点验收")
                    .with_position([16.0, 16.0])
                    .with_inner_size([190.0, 90.0])
                    .with_active(true),
                move |ctx, _| {
                    if !opened.swap(true, Ordering::AcqRel) {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                    let focused = ctx.input(|input| input.viewport().focused == Some(true));
                    helper.store(focused, Ordering::Release);
                },
            );

            if self.started.elapsed() >= Duration::from_millis(800)
                && self.helper_open.load(Ordering::Acquire)
                && ctx.input(|input| input.viewport().focused == Some(false))
            {
                self.frames.push(Instant::now());
                if self.frames.last().unwrap().duration_since(self.frames[0])
                    >= Duration::from_secs(1)
                {
                    let max_gap = self
                        .frames
                        .windows(2)
                        .map(|frames| frames[1] - frames[0])
                        .max()
                        .unwrap();
                    self.result.send((self.frames.len() - 1, max_gap)).unwrap();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            } else {
                self.frames.clear();
            }
            if self.started.elapsed() >= Duration::from_secs(4) {
                eprintln!(
                    "focus probe: helper opened={}, helper focused={}, root={:?}, observed frames={}",
                    self.helper_open.load(Ordering::Acquire),
                    self.helper_focused.load(Ordering::Acquire),
                    ctx.input(|input| input.viewport().focused),
                    self.frames.len()
                );
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    let options = eframe::NativeOptions {
        wgpu_options: crate::dx12_options(),
        viewport: egui::ViewportBuilder::default()
            .with_position([250.0, 100.0])
            .with_inner_size([680.0, 600.0]),
        persist_window: false,
        event_loop_builder: Some(Box::new(|builder| {
            builder.with_any_thread(true);
        })),
        ..Default::default()
    };
    let (result, receive) = mpsc::channel();
    eframe::run_native(
        "LineIn · 后台电表验收",
        options,
        Box::new(move |cc| {
            Theme::apply(&cc.egui_ctx);
            let mut app = LineInApp::from_config(AppConfig::default());
            app.choose_device(true, None, device("电表验收输入", true));
            app.choose_device(false, None, device("电表验收输出", false));
            app.dirty = None;
            app.engine.start();
            app.meters.start(cc.egui_ctx.clone());
            let meter = Arc::downgrade(&app.engine.master_meter());
            let wake = cc.egui_ctx.clone();
            thread::spawn(move || {
                let start = Instant::now();
                while start.elapsed() < Duration::from_millis(4100) {
                    let Some(meter) = meter.upgrade() else {
                        return;
                    };
                    let progress = (start.elapsed().as_secs_f32() * 2.8).fract();
                    let db = -38.0 + 35.0 * progress;
                    let level = 10.0_f32.powf(db / 20.0);
                    meter.process_interleaved_stereo(&[level, level * 0.64]);
                    drop(meter);
                    thread::sleep(Duration::from_millis(23));
                }
                wake.request_repaint();
            });
            Ok(Box::new(Probe {
                app,
                started: Instant::now(),
                helper_open: Arc::default(),
                helper_focused: Arc::default(),
                frames: Vec::new(),
                result,
            }))
        }),
    )
    .unwrap();
    let (frames, max_gap) = receive
        .try_recv()
        .expect("the main window did not sustain one second without focus");
    println!("Unfocused main window: {frames} frames over one second, max gap {max_gap:?}");
    assert!((16..=42).contains(&frames));
    assert!(max_gap < Duration::from_millis(130));
}

#[test]
#[ignore = "renders the native egui window and writes its own framebuffers under target/acceptance"]
fn native_workspace_frames() {
    use winit::platform::windows::EventLoopBuilderExtWindows;
    struct Preview {
        app: LineInApp,
        stage: usize,
        start: Instant,
        directory: PathBuf,
    }
    impl eframe::App for Preview {
        fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
            let names = ["workspace", "compact", "wiring", "picker"];
            let image = ctx.input(|input| {
                input.events.iter().find_map(|event| {
                    if let Event::Screenshot { image, .. } = event {
                        Some(image.clone())
                    } else {
                        None
                    }
                })
            });
            if let Some(image) = image {
                let bytes: Vec<_> = image
                    .pixels
                    .iter()
                    .flat_map(|pixel| pixel.to_array())
                    .collect();
                image::save_buffer(
                    self.directory.join(format!("{}.png", names[self.stage])),
                    &bytes,
                    image.width() as u32,
                    image.height() as u32,
                    image::ColorType::Rgba8,
                )
                .unwrap();
                self.stage += 1;
                self.start = Instant::now();
                match self.stage {
                    1 => ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                        680.0, 600.0,
                    ))),
                    2 => self.app.tab = Section::Wiring,
                    3 => self.app.open(Dialog::Devices(true, None)),
                    _ => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        return;
                    }
                }
            }
            for (track, levels) in
                self.app
                    .tracks
                    .iter()
                    .zip([[0.65, 0.32], [0.0, 0.0], [0.38, 0.28], [0.15, 0.4]])
            {
                track.meter.process_interleaved_stereo(&levels);
            }
            let mut signal = [0.39, 0.24].repeat(63);
            signal.extend([1.0, 0.65]);
            self.app
                .engine
                .master_meter()
                .process_interleaved_stereo(&signal);
            self.app.draw(ctx);
            if self.start.elapsed() > Duration::from_millis(350) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
                self.start = Instant::now();
            }
            ctx.request_repaint_after(Duration::from_millis(40));
        }
    }
    let options = eframe::NativeOptions {
        wgpu_options: crate::dx12_options(),
        viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 800.0]),
        persist_window: false,
        event_loop_builder: Some(Box::new(|builder| {
            builder.with_any_thread(true);
        })),
        ..Default::default()
    };
    let directory =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/acceptance/bus-ports");
    std::fs::create_dir_all(&directory).unwrap();
    eframe::run_native(
        "LineIn · 布局验收",
        options,
        Box::new(move |cc| {
            Theme::apply(&cc.egui_ctx);
            let mut app = LineInApp::from_config(AppConfig {
                master_sample_rate: 44100,
                auto_start: false,
                animation: Animation::Rich,
                ..Default::default()
            });
            let devices = Catalog {
                inputs: vec![
                    device("麦克风 · USB 桌面音频接口", true),
                    device("线路输入 · 调音台", true),
                ],
                outputs: vec![
                    device("监听耳机 · USB DAC", false),
                    device("录音室音箱", false),
                ],
            };
            for (input, device) in [
                (true, devices.inputs[0].clone()),
                (true, device("外置声卡 · 录音室二号输入", true)),
                (false, devices.outputs[0].clone()),
                (false, devices.outputs[1].clone()),
            ] {
                app.choose_device(input, None, device);
            }
            if let Some(path) = std::env::var_os("LINEIN_TEST_GAIN") {
                let path = PathBuf::from(path);
                app.rack.load_plugin(&path).unwrap();
                app.rack.load_plugin(&path).unwrap();
                app.rack.slots[0].preset.wet_dry = 0.375;
            }
            app.tab = Section::Inputs;
            app.inventory(devices);
            app.tracks[0].settings.write().pan = -0.28;
            app.tracks[0].settings.write().gain = 0.7;
            Ok(Box::new(Preview {
                app,
                stage: 0,
                start: Instant::now(),
                directory,
            }))
        }),
    )
    .unwrap();
}
