use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Layout, RichText, ScrollArea, Slider, Stroke, Vec2};
use parking_lot::{Mutex, RwLock};

use linein_core::device::{AudioDeviceInfo, DeviceManager, DeviceType};
use linein_core::engine::AudioEngine;
use linein_core::meter::LevelMeter;
use linein_core::mixer::TrackSettings;
use vst_host::rack::PluginRack;

use crate::config::{AppConfig, ConfigManager, TrackConfig};
use crate::theme::AudioTheme;
use crate::tray::{SystemTray, TrayAction};

pub struct ActiveTrackItem {
    pub info: AudioDeviceInfo,
    pub settings: Arc<RwLock<TrackSettings>>,
    pub meter: Arc<LevelMeter>,
}

pub struct LineInApp {
    engine: AudioEngine,
    rack: Arc<Mutex<PluginRack>>,
    config: AppConfig,
    tray: SystemTray,

    // Devices
    available_inputs: Vec<AudioDeviceInfo>,
    available_outputs: Vec<AudioDeviceInfo>,
    available_loopbacks: Vec<AudioDeviceInfo>,

    selected_input_idx: usize,
    selected_output_idx: usize,

    active_inputs: Vec<ActiveTrackItem>,
    active_outputs: Vec<ActiveTrackItem>,

    engine_running: bool,
    status_msg: Option<(String, Instant)>,
    preset_name_input: String,
    show_preset_modal: bool,

    // Deletion confirmation targets (prevents accidental misclicks)
    confirm_delete_input: Option<usize>,
    confirm_delete_output: Option<usize>,
    confirm_delete_vst: Option<usize>,

    // Debounced configuration saving
    config_dirty: bool,
    last_config_change: Instant,
}

impl LineInApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        AudioTheme::apply(&cc.egui_ctx);

        let config = ConfigManager::load();
        let master_rate = config.master_sample_rate;
        let buffer_size = config.buffer_size;

        let engine = AudioEngine::new(master_rate, buffer_size);
        let rack = Arc::new(Mutex::new(PluginRack::new(master_rate as f32, buffer_size)));

        // Hook VST rack processing into engine
        let rack_clone = rack.clone();
        engine.set_vst_callback(Some(Box::new(move |buffer: &mut [f32], frames: usize| {
            let mut r = rack_clone.lock();
            r.process_interleaved_stereo(buffer, frames);
        })));

        let tray = SystemTray::new();

        let mut app = Self {
            engine,
            rack,
            config,
            tray,
            available_inputs: Vec::new(),
            available_outputs: Vec::new(),
            available_loopbacks: Vec::new(),
            selected_input_idx: 0,
            selected_output_idx: 0,
            active_inputs: Vec::new(),
            active_outputs: Vec::new(),
            engine_running: false,
            status_msg: None,
            preset_name_input: String::new(),
            show_preset_modal: false,
            confirm_delete_input: None,
            confirm_delete_output: None,
            confirm_delete_vst: None,
            config_dirty: false,
            last_config_change: Instant::now(),
        };

        app.refresh_devices();
        app.restore_from_config();

        app
    }

    pub fn refresh_devices(&mut self) {
        self.available_inputs = DeviceManager::list_input_devices();
        self.available_outputs = DeviceManager::list_output_devices();
        self.available_loopbacks = DeviceManager::list_loopback_devices();
    }

    fn restore_from_config(&mut self) {
        // Restore VST rack preset
        if let Some(ref preset) = self.config.vst_preset {
            let mut r = self.rack.lock();
            r.load_preset(preset);
        }

        // Restore Inputs
        let saved_inputs = self.config.inputs.clone();
        for item in saved_inputs {
            let dev_type = match item.device_type.as_str() {
                "Loopback" => DeviceType::Loopback,
                _ => DeviceType::Input,
            };

            let info = AudioDeviceInfo {
                id: item.id.clone(),
                name: item.name.clone(),
                device_type: dev_type,
                default_sample_rate: self.config.master_sample_rate,
                channels: 2,
                is_default: false,
            };

            if let Ok((meter, settings)) = self.engine.add_input(info.clone()) {
                {
                    let mut s = settings.write();
                    s.gain = item.gain;
                    s.pan = item.pan;
                    s.mute = item.mute;
                    s.solo = item.solo;
                }
                self.active_inputs.push(ActiveTrackItem {
                    info,
                    settings,
                    meter,
                });
            }
        }

        // Restore Outputs
        let saved_outputs = self.config.outputs.clone();
        for item in saved_outputs {
            let info = AudioDeviceInfo {
                id: item.id.clone(),
                name: item.name.clone(),
                device_type: DeviceType::Output,
                default_sample_rate: self.config.master_sample_rate,
                channels: 2,
                is_default: false,
            };

            if let Ok((meter, settings)) = self.engine.add_output(info.clone()) {
                {
                    let mut s = settings.write();
                    s.gain = item.gain;
                    s.pan = item.pan;
                    s.mute = item.mute;
                }
                self.active_outputs.push(ActiveTrackItem {
                    info,
                    settings,
                    meter,
                });
            }
        }

        if self.config.auto_start {
            self.engine.start();
            self.engine_running = true;
        }
    }

    pub fn mark_config_dirty(&mut self) {
        self.config_dirty = true;
        self.last_config_change = Instant::now();
    }

    pub fn save_current_config_to_disk(&mut self) {
        self.config.inputs = self
            .active_inputs
            .iter()
            .map(|i| {
                let s = i.settings.read();
                TrackConfig {
                    id: i.info.id.clone(),
                    name: i.info.name.clone(),
                    device_type: format!("{:?}", i.info.device_type),
                    gain: s.gain,
                    pan: s.pan,
                    mute: s.mute,
                    solo: s.solo,
                }
            })
            .collect();

        self.config.outputs = self
            .active_outputs
            .iter()
            .map(|o| {
                let s = o.settings.read();
                TrackConfig {
                    id: o.info.id.clone(),
                    name: o.info.name.clone(),
                    device_type: "Output".to_string(),
                    gain: s.gain,
                    pan: s.pan,
                    mute: s.mute,
                    solo: false,
                }
            })
            .collect();

        let r = self.rack.lock();
        self.config.vst_preset = Some(r.save_preset("current"));

        ConfigManager::save(&self.config);
        self.config_dirty = false;
    }

    fn set_status(&mut self, text: impl Into<String>) {
        self.status_msg = Some((text.into(), Instant::now()));
    }
}

impl eframe::App for LineInApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Debounced config saving (save 1.5 seconds after user stops adjusting sliders)
        if self.config_dirty && self.last_config_change.elapsed() > Duration::from_millis(1500) {
            self.save_current_config_to_disk();
        }

        // Handle Tray actions
        match self.tray.update() {
            TrayAction::ShowWindow => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            TrayAction::ToggleMute(m) => {
                self.config.master_mute = m;
                self.engine.master_settings().write().mute = m;
                self.mark_config_dirty();
            }
            TrayAction::Quit => {
                self.save_current_config_to_disk();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            TrayAction::None => {}
        }

        // Top Header
        egui::TopBottomPanel::top("header_panel")
            .frame(egui::Frame::none().fill(AudioTheme::PANEL_BG).inner_margin(12.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading(
                        RichText::new("LineIn Player")
                            .color(AudioTheme::ACCENT_CYAN)
                            .strong(),
                    );
                    ui.label(
                        RichText::new("极轻量音频路由 & VST 宿主")
                            .color(AudioTheme::TEXT_MUTED)
                            .small(),
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("📌 最小化到托盘").clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                        }

                        if ui.button("💾 场景预设").clicked() {
                            self.show_preset_modal = !self.show_preset_modal;
                        }

                        if ui.button("🔄 刷新设备").clicked() {
                            self.refresh_devices();
                            self.set_status("设备列表已刷新");
                        }

                        let (btn_text, btn_color) = if self.engine_running {
                            ("■ 停止引擎", AudioTheme::CLIP_RED)
                        } else {
                            ("▶ 启动引擎", AudioTheme::SIGNAL_GREEN)
                        };

                        if ui
                            .button(RichText::new(btn_text).color(btn_color).strong())
                            .clicked()
                        {
                            if self.engine_running {
                                self.engine.stop();
                                self.engine_running = false;
                                self.set_status("音频引擎已停止");
                            } else {
                                self.engine.start();
                                self.engine_running = true;
                                self.set_status("音频引擎已启动");
                            }
                        }

                        let status_text = if self.engine_running {
                            RichText::new("● 实时直通中").color(AudioTheme::SIGNAL_GREEN)
                        } else {
                            RichText::new("■ 引擎就绪").color(AudioTheme::TEXT_MUTED)
                        };
                        ui.label(status_text);
                    });
                });
            });

        // Bottom Master Section
        egui::TopBottomPanel::bottom("master_panel")
            .frame(egui::Frame::none().fill(AudioTheme::PANEL_BG).inner_margin(10.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("主总线 (Master)").color(AudioTheme::ACCENT_CYAN).strong());

                    let mut master_set = self.engine.master_settings().read().clone();
                    let mute_btn_text = if master_set.mute { "🔇 已静音" } else { "🔊 正常" };
                    if ui.button(mute_btn_text).clicked() {
                        master_set.mute = !master_set.mute;
                        *self.engine.master_settings().write() = master_set.clone();
                        self.mark_config_dirty();
                    }

                    ui.label("总音量:");
                    let mut gain_db = if master_set.gain <= 0.0001 { -60.0 } else { 20.0 * master_set.gain.log10() };
                    let db_slider = Slider::new(&mut gain_db, -48.0..=6.0)
                        .custom_formatter(|v, _| {
                            if v <= -47.5 {
                                "-∞ dB (静音)".to_string()
                            } else {
                                format!("{:+.1} dB", v)
                            }
                        });

                    if ui.add(db_slider).changed() {
                        let new_gain = if gain_db <= -47.5 { 0.0 } else { 10.0f32.powf(gain_db / 20.0) };
                        master_set.gain = new_gain;
                        *self.engine.master_settings().write() = master_set;
                        self.mark_config_dirty();
                    }

                    let levels = self.engine.master_meter().get_levels();
                    AudioTheme::draw_stereo_vu_meter(ui, &levels, 190.0, 18.0);

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ms = (self.config.buffer_size as f32 / self.config.master_sample_rate as f32) * 1000.0;
                        ui.label(
                            RichText::new(format!(
                                "采样率: {}Hz | 缓冲: {} 点 (~{:.1}ms)",
                                self.config.master_sample_rate, self.config.buffer_size, ms
                            ))
                            .color(AudioTheme::TEXT_MUTED)
                            .small(),
                        );
                    });
                });

                // Status message toast with auto clean-up
                if let Some((msg, time)) = &self.status_msg {
                    if time.elapsed() < Duration::from_secs(3) {
                        ui.separator();
                        ui.label(RichText::new(msg).color(AudioTheme::METER_YELLOW).small());
                    } else {
                        self.status_msg = None;
                    }
                }
            });

        // Central Multi-Column View
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(AudioTheme::BG_DARK).inner_margin(12.0))
            .show(ctx, |ui| {
                let avail_width = ui.available_width();
                // Ensure columns have minimum width for readable layout
                let col_width = ((avail_width - 24.0) / 3.0).max(280.0);

                ScrollArea::horizontal().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.scope(|ui| {
                            ui.set_width(col_width);
                            self.render_inputs_column(ui, col_width);
                        });

                        ui.add_space(8.0);

                        ui.scope(|ui| {
                            ui.set_width(col_width);
                            self.render_vst_column(ui, col_width);
                        });

                        ui.add_space(8.0);

                        ui.scope(|ui| {
                            ui.set_width(col_width);
                            self.render_outputs_column(ui, col_width);
                        });
                    });
                });
            });

        // Preset Modal Window
        if self.show_preset_modal {
            egui::Window::new("场景预设管理")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("预设名称:");
                        ui.text_edit_singleline(&mut self.preset_name_input);
                        if ui.button("保存当前").clicked() && !self.preset_name_input.is_empty() {
                            let preset = {
                                let r = self.rack.lock();
                                r.save_preset(&self.preset_name_input)
                            };
                            if let Ok(p) = ConfigManager::save_preset(&self.preset_name_input, &preset) {
                                self.set_status(format!("预设已保存: {}", p.display()));
                            }
                        }
                    });

                    ui.separator();
                    ui.label("已保存的场景预设:");

                    let presets = ConfigManager::list_presets();
                    ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                        for (name, path) in presets {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&name).strong());
                                if ui.button("载入").clicked() {
                                    if let Ok(preset) = ConfigManager::load_preset(&path) {
                                        self.rack.lock().load_preset(&preset);
                                        self.set_status(format!("已载入预设: {}", name));
                                    }
                                }
                            });
                        }
                    });

                    ui.separator();
                    if ui.button("关闭").clicked() {
                        self.show_preset_modal = false;
                    }
                });
        }

        ctx.request_repaint_after(Duration::from_millis(16));
    }
}

impl LineInApp {
    fn render_inputs_column(&mut self, ui: &mut egui::Ui, width: f32) {
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("🎤 输入与捕获源").color(AudioTheme::ACCENT_CYAN).strong());
            });

            ui.add_space(4.0);

            let all_inputs: Vec<AudioDeviceInfo> = self
                .available_inputs
                .iter()
                .cloned()
                .chain(self.available_loopbacks.iter().cloned())
                .collect();

            if !all_inputs.is_empty() {
                ui.horizontal(|ui| {
                    let cur_idx = self.selected_input_idx.min(all_inputs.len().saturating_sub(1));
                    let cur_name = all_inputs[cur_idx].name.clone();

                    egui::ComboBox::from_id_salt("input_combo")
                        .width(width - 80.0)
                        .selected_text(&cur_name)
                        .show_ui(ui, |ui| {
                            for (i, dev) in all_inputs.iter().enumerate() {
                                ui.selectable_value(&mut self.selected_input_idx, i, &dev.name);
                            }
                        });

                    if ui.button("➕ 添加").clicked() {
                        let dev = all_inputs[cur_idx].clone();
                        if !self.active_inputs.iter().any(|i| i.info.id == dev.id) {
                            match self.engine.add_input(dev.clone()) {
                                Ok((meter, settings)) => {
                                    self.active_inputs.push(ActiveTrackItem {
                                        info: dev.clone(),
                                        settings,
                                        meter,
                                    });
                                    self.mark_config_dirty();
                                    self.set_status(format!("已添加输入: {}", dev.name));
                                }
                                Err(e) => {
                                    self.set_status(format!("添加失败: {}", e));
                                }
                            }
                        }
                    }
                });
            }

            ui.add_space(8.0);

            // Active Inputs List
            ScrollArea::vertical().id_salt("input_scroll").show(ui, |ui| {
                let mut remove_idx = None;
                let mut new_confirm = self.confirm_delete_input;
                let mut any_changed = false;

                for (idx, track) in self.active_inputs.iter().enumerate() {
                    let frame = egui::Frame::none()
                        .fill(AudioTheme::CARD_BG)
                        .stroke(Stroke::new(1.0_f32, AudioTheme::BORDER_COLOR))
                        .rounding(4.0)
                        .inner_margin(8.0);

                    frame.show(ui, |ui| {
                        let mut settings = track.settings.read().clone();
                        let mut settings_changed = false;

                        ui.horizontal(|ui| {
                            let icon = match track.info.device_type {
                                DeviceType::Loopback => "🖥 [桌面回环]",
                                _ => "🎤 [麦克风/输入]",
                            };
                            ui.label(RichText::new(icon).color(AudioTheme::ACCENT_CYAN).small());

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                // Delete with confirmation
                                if new_confirm == Some(idx) {
                                    if ui.button(RichText::new("⚠️ 确认移除?").color(AudioTheme::CLIP_RED)).clicked() {
                                        remove_idx = Some(idx);
                                        new_confirm = None;
                                    }
                                } else if ui.button("🗑").on_hover_text("移除此输入").clicked() {
                                    new_confirm = Some(idx);
                                }

                                // Mute Button
                                let mute_text = if settings.mute { "🔇" } else { "🔊" };
                                if ui.button(mute_text).clicked() {
                                    settings.mute = !settings.mute;
                                    settings_changed = true;
                                }

                                // Solo Button
                                let solo_btn = if settings.solo {
                                    RichText::new("S").color(AudioTheme::METER_YELLOW).strong()
                                } else {
                                    RichText::new("S").color(AudioTheme::TEXT_MUTED)
                                };
                                if ui.button(solo_btn).on_hover_text("独奏 (Solo)").clicked() {
                                    settings.solo = !settings.solo;
                                    settings_changed = true;
                                }
                            });
                        });

                        ui.label(RichText::new(&track.info.name).strong());

                        // Real-time VU meter with dB ticks
                        let levels = track.meter.get_levels();
                        AudioTheme::draw_stereo_vu_meter(ui, &levels, width - 24.0, 14.0);

                        // Gain Slider in dB (Function Bug U2 fixed: updates engine!)
                        ui.horizontal(|ui| {
                            ui.label("音量:");
                            let mut gain_db = if settings.gain <= 0.0001 { -60.0 } else { 20.0 * settings.gain.log10() };
                            let slider = Slider::new(&mut gain_db, -48.0..=6.0)
                                .custom_formatter(|v, _| {
                                    if v <= -47.5 {
                                        "-∞ dB (静音)".to_string()
                                    } else {
                                        format!("{:+.1} dB", v)
                                    }
                                });

                            if ui.add(slider).changed() {
                                settings.gain = if gain_db <= -47.5 { 0.0 } else { 10.0f32.powf(gain_db / 20.0) };
                                settings_changed = true;
                            }
                        });

                        // Pan Slider
                        ui.horizontal(|ui| {
                            ui.label("声相:");
                            let slider = Slider::new(&mut settings.pan, -1.0..=1.0)
                                .custom_formatter(|v, _| {
                                    if v.abs() < 0.05 {
                                        "C (居中)".to_string()
                                    } else if v < 0.0 {
                                        format!("L {:.0}%", -v * 100.0)
                                    } else {
                                        format!("R {:.0}%", v * 100.0)
                                    }
                                });

                            if ui.add(slider).changed() {
                                settings_changed = true;
                            }
                        });

                        // Write back directly to real-time engine settings!
                        if settings_changed {
                            *track.settings.write() = settings;
                            any_changed = true;
                        }
                    });

                    ui.add_space(6.0);
                }

                self.confirm_delete_input = new_confirm;
                if any_changed {
                    self.mark_config_dirty();
                }

                if let Some(idx) = remove_idx {
                    let track = self.active_inputs.remove(idx);
                    self.engine.remove_input(&track.info.id);
                    self.mark_config_dirty();
                }
            });
        });
    }

    fn render_vst_column(&mut self, ui: &mut egui::Ui, _width: f32) {
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("🎛 VST 效果机架").color(AudioTheme::ACCENT_CYAN).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("➕ 载入 VST 插件").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("VST 插件 (*.dll, *.vst3)", &["dll", "vst3"])
                            .pick_file()
                        {
                            let load_result = {
                                let mut r = self.rack.lock();
                                match r.load_plugin(&path) {
                                    Ok(idx) => {
                                        r.open_editor(idx);
                                        Ok(())
                                    }
                                    Err(e) => Err(e),
                                }
                            };

                            match load_result {
                                Ok(()) => {
                                    self.set_status("已载入并打开 VST 插件");
                                    self.mark_config_dirty();
                                }
                                Err(e) => {
                                    self.set_status(format!("载入 VST 失败: {}", e));
                                }
                            }
                        }
                    }
                });
            });

            ui.add_space(8.0);

            // VST Slot List
            let mut action_remove = None;
            let mut action_up = None;
            let mut action_down = None;
            let mut action_open_gui = None;

            {
                let mut r = self.rack.lock();
                let num_slots = r.slots.len();

                if num_slots == 0 {
                    ui.add_space(30.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("当前无激活的 VST 插件").color(AudioTheme::TEXT_MUTED));
                        ui.label(
                            RichText::new("支持加载 VST2 (.dll) 与 VST3 (.vst3)\n点击上方按钮添加降噪、均衡、混响等效果")
                                .color(AudioTheme::TEXT_MUTED)
                                .small(),
                        );
                    });
                } else {
                    ScrollArea::vertical().id_salt("vst_scroll").show(ui, |ui| {
                        for i in 0..num_slots {
                            let slot = &mut r.slots[i];
                            let mut plugin = slot.plugin.lock();
                            let name = plugin.name();
                            let bypassed = plugin.is_bypassed();

                            let frame = egui::Frame::none()
                                .fill(AudioTheme::CARD_BG)
                                .stroke(Stroke::new(1.0_f32, AudioTheme::BORDER_COLOR))
                                .rounding(4.0)
                                .inner_margin(8.0);

                            frame.show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("#{}: {}", i + 1, name))
                                            .strong()
                                            .color(if bypassed { AudioTheme::TEXT_MUTED } else { Color32::WHITE }),
                                    );

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        // Deletion with confirmation
                                        if self.confirm_delete_vst == Some(i) {
                                            if ui.button(RichText::new("⚠️ 确认移除?").color(AudioTheme::CLIP_RED)).clicked() {
                                                action_remove = Some(i);
                                                self.confirm_delete_vst = None;
                                            }
                                        } else if ui.button("🗑").clicked() {
                                            self.confirm_delete_vst = Some(i);
                                        }

                                        if ui.button("▼").clicked() {
                                            action_down = Some(i);
                                        }
                                        if ui.button("▲").clicked() {
                                            action_up = Some(i);
                                        }
                                    });
                                });

                                ui.horizontal(|ui| {
                                    let bypass_btn = if bypassed { "⚪ 旁路 (Bypassed)" } else { "🟢 激活 (Active)" };
                                    if ui.button(bypass_btn).clicked() {
                                        plugin.set_bypassed(!bypassed);
                                    }

                                    if plugin.has_editor() {
                                        if ui.button("🎛 打开界面").clicked() {
                                            action_open_gui = Some(i);
                                        }
                                    }
                                });

                                // Wet/Dry percentage slider (U7 fixed: formatted as integer percentage)
                                ui.horizontal(|ui| {
                                    ui.label("干湿比:");
                                    let slider = Slider::new(&mut slot.wet_dry, 0.0..=1.0)
                                        .custom_formatter(|v, _| format!("{:.0}%", v * 100.0));
                                    ui.add(slider);
                                });
                            });

                            ui.add_space(6.0);
                        }
                    });
                }
            }

            if let Some(i) = action_remove {
                self.rack.lock().remove_plugin(i);
                self.mark_config_dirty();
            }
            if let Some(i) = action_up {
                self.rack.lock().move_up(i);
                self.mark_config_dirty();
            }
            if let Some(i) = action_down {
                self.rack.lock().move_down(i);
                self.mark_config_dirty();
            }
            if let Some(i) = action_open_gui {
                self.rack.lock().open_editor(i);
            }
        });
    }

    fn render_outputs_column(&mut self, ui: &mut egui::Ui, width: f32) {
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("🔊 输出与虚拟麦克风").color(AudioTheme::ACCENT_CYAN).strong());
            });

            ui.add_space(4.0);

            let all_outputs = self.available_outputs.clone();
            if !all_outputs.is_empty() {
                ui.horizontal(|ui| {
                    let cur_idx = self.selected_output_idx.min(all_outputs.len().saturating_sub(1));
                    let cur_name = all_outputs[cur_idx].name.clone();

                    egui::ComboBox::from_id_salt("output_combo")
                        .width(width - 80.0)
                        .selected_text(&cur_name)
                        .show_ui(ui, |ui| {
                            for (i, dev) in all_outputs.iter().enumerate() {
                                ui.selectable_value(&mut self.selected_output_idx, i, &dev.name);
                            }
                        });

                    if ui.button("➕ 添加").clicked() {
                        let dev = all_outputs[cur_idx].clone();
                        if !self.active_outputs.iter().any(|o| o.info.id == dev.id) {
                            match self.engine.add_output(dev.clone()) {
                                Ok((meter, settings)) => {
                                    self.active_outputs.push(ActiveTrackItem {
                                        info: dev.clone(),
                                        settings,
                                        meter,
                                    });
                                    self.mark_config_dirty();
                                    self.set_status(format!("已添加输出: {}", dev.name));
                                }
                                Err(e) => {
                                    self.set_status(format!("添加输出失败: {}", e));
                                }
                            }
                        }
                    }
                });
            }

            ui.add_space(8.0);

            // Active Outputs List
            ScrollArea::vertical().id_salt("output_scroll").show(ui, |ui| {
                let mut remove_idx = None;
                let mut new_confirm = self.confirm_delete_output;
                let mut any_changed = false;

                for (idx, track) in self.active_outputs.iter().enumerate() {
                    let frame = egui::Frame::none()
                        .fill(AudioTheme::CARD_BG)
                        .stroke(Stroke::new(1.0_f32, AudioTheme::BORDER_COLOR))
                        .rounding(4.0)
                        .inner_margin(8.0);

                    frame.show(ui, |ui| {
                        let mut settings = track.settings.read().clone();
                        let mut settings_changed = false;

                        ui.horizontal(|ui| {
                            let icon = if track.info.name.to_lowercase().contains("cable")
                                || track.info.name.to_lowercase().contains("virtual")
                                || track.info.name.to_lowercase().contains("voicemeeter")
                            {
                                "🎙 [虚拟麦克风通道]"
                            } else {
                                "🎧 [物理耳机/扬声器]"
                            };
                            ui.label(RichText::new(icon).color(AudioTheme::ACCENT_CYAN).small());

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                // Delete with confirmation
                                if new_confirm == Some(idx) {
                                    if ui.button(RichText::new("⚠️ 确认移除?").color(AudioTheme::CLIP_RED)).clicked() {
                                        remove_idx = Some(idx);
                                        new_confirm = None;
                                    }
                                } else if ui.button("🗑").on_hover_text("移除此输出").clicked() {
                                    new_confirm = Some(idx);
                                }

                                let mute_text = if settings.mute { "🔇" } else { "🔊" };
                                if ui.button(mute_text).clicked() {
                                    settings.mute = !settings.mute;
                                    settings_changed = true;
                                }
                            });
                        });

                        ui.label(RichText::new(&track.info.name).strong());

                        // Real-time VU meter with dB ticks
                        let levels = track.meter.get_levels();
                        AudioTheme::draw_stereo_vu_meter(ui, &levels, width - 24.0, 14.0);

                        // Gain Slider in dB (Function Bug U2 fixed: updates engine!)
                        ui.horizontal(|ui| {
                            ui.label("音量:");
                            let mut gain_db = if settings.gain <= 0.0001 { -60.0 } else { 20.0 * settings.gain.log10() };
                            let slider = Slider::new(&mut gain_db, -48.0..=6.0)
                                .custom_formatter(|v, _| {
                                    if v <= -47.5 {
                                        "-∞ dB (静音)".to_string()
                                    } else {
                                        format!("{:+.1} dB", v)
                                    }
                                });

                            if ui.add(slider).changed() {
                                settings.gain = if gain_db <= -47.5 { 0.0 } else { 10.0f32.powf(gain_db / 20.0) };
                                settings_changed = true;
                            }
                        });

                        // Pan Slider (Issue U5 fixed: output also has pan!)
                        ui.horizontal(|ui| {
                            ui.label("声相:");
                            let slider = Slider::new(&mut settings.pan, -1.0..=1.0)
                                .custom_formatter(|v, _| {
                                    if v.abs() < 0.05 {
                                        "C (居中)".to_string()
                                    } else if v < 0.0 {
                                        format!("L {:.0}%", -v * 100.0)
                                    } else {
                                        format!("R {:.0}%", v * 100.0)
                                    }
                                });

                            if ui.add(slider).changed() {
                                settings_changed = true;
                            }
                        });

                        // Write back directly to real-time engine settings!
                        if settings_changed {
                            *track.settings.write() = settings;
                            any_changed = true;
                        }
                    });

                    ui.add_space(6.0);
                }

                self.confirm_delete_output = new_confirm;
                if any_changed {
                    self.mark_config_dirty();
                }

                if let Some(idx) = remove_idx {
                    let track = self.active_outputs.remove(idx);
                    self.engine.remove_output(&track.info.id);
                    self.mark_config_dirty();
                }
            });
        });
    }
}
