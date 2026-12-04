use super::*;
use crate::config::Animation;

impl LineInApp {
    pub(super) fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialog.clone() else {
            return;
        };
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.dialog = None;
            return;
        }
        let title = match &dialog {
            Dialog::Devices(_, Some(_)) => "更换设备",
            Dialog::Devices(true, _) => "添加输入",
            Dialog::Devices(false, _) => "添加输出",
            Dialog::Effects => "添加效果器",
            Dialog::Presets => "效果链预设",
            Dialog::Settings => "设置",
        };
        let mut open = true;
        let size = ctx.screen_rect().size() - egui::vec2(44.0, 100.0);
        egui::Window::new(title)
            .id(egui::Id::new(("dialog", title)))
            .open(&mut open)
            .collapsible(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .min_width(220.0)
            .default_width(size.x.min(510.0))
            .max_size(size)
            .resizable([true, false])
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .max_height(size.y)
                    .auto_shrink([false, true])
                    .show(ui, |ui| match dialog {
                        Dialog::Devices(input, replace) => {
                            self.picker(ui, input, replace.as_deref())
                        }
                        Dialog::Effects => self.browser(ui),
                        Dialog::Presets => self.preset_dialog(ui),
                        Dialog::Settings => self.settings(ui, ctx),
                    })
            });
        if !open {
            self.dialog = None;
        }
    }

    fn search_box(&mut self, ui: &mut egui::Ui, hint: &str) {
        let edit = ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .desired_width(f32::INFINITY)
                .hint_text(hint),
        );
        if self.focus_search {
            edit.request_focus();
            self.focus_search = false;
        }
    }
    fn feedback_risk(&self, device: &AudioDeviceInfo, input: bool) -> bool {
        let endpoint = |info: &AudioDeviceInfo| {
            if info.device_type == DeviceType::DefaultOutput {
                self.catalog
                    .outputs
                    .iter()
                    .find(|candidate| {
                        candidate.device_type == DeviceType::Output && candidate.is_default
                    })
                    .map(|candidate| candidate.id.clone())
            } else {
                Some(info.id.clone())
            }
        };
        self.tracks.iter().any(|track| {
            track.input != input
                && (if input {
                    device.device_type
                } else {
                    track.info.device_type
                }) == DeviceType::Loopback
                && endpoint(&track.info) == endpoint(device)
        })
    }
    fn picker(&mut self, ui: &mut egui::Ui, input: bool, replace: Option<&str>) {
        self.search_box(ui, "搜索设备");
        let query = self.search.trim().to_lowercase();
        let mut chosen = None;
        let mut category = None;
        let mut count = 0;
        for device in self.catalog.devices(input).iter().filter(|device| {
            device.name.to_lowercase().contains(&query)
                || device.category().display_label().contains(&query)
        }) {
            count += 1;
            if category != Some(device.category()) {
                category = Some(device.category());
                ui.add_space(4.0);
                ui.small(device.category().display_label());
            }
            let active = self.tracks.iter().any(|track| {
                track.input == input
                    && track.info.id == device.id
                    && track.info.device_type == device.device_type
                    && Some(track.key.as_str()) != replace
            });
            let suffix = if active {
                "  ·  已添加"
            } else if self.feedback_risk(device, input) {
                "  ·  同端点回环"
            } else {
                ""
            };
            let suffix_width = ui
                .painter()
                .layout_no_wrap(
                    suffix.into(),
                    egui::TextStyle::Button.resolve(ui.style()),
                    Theme::TEXT_PRIMARY,
                )
                .size()
                .x;
            let name = Theme::fit_name(
                ui,
                &device.name,
                ui.available_width() - 2.0 * ui.spacing().button_padding.x - suffix_width,
            );
            let label = format!("{name}{suffix}");
            let response = ui.add_enabled(
                !active,
                egui::Button::new(label)
                    .truncate()
                    .min_size(egui::vec2(ui.available_width(), 32.0)),
            );
            if response.on_hover_text(&device.name).clicked() {
                chosen = Some(device.clone());
            }
        }
        if count == 0 {
            ui.label(if self.catalog_ready {
                "没有匹配的设备"
            } else {
                "正在读取设备…"
            });
        }
        if ui.button("刷新设备").clicked() {
            self.work(Work::Refresh);
            self.engine.retry();
        }
        if let Some(device) = chosen {
            self.choose_device(input, replace, device);
        }
    }
    fn browser(&mut self, ui: &mut egui::Ui) {
        self.search_box(ui, "搜索插件名称或路径");
        ui.horizontal_wrapped(|ui| {
            for (format, label) in [
                (None, "全部"),
                (Some(PluginFormat::Vst2), "VST2"),
                (Some(PluginFormat::Vst3), "VST3"),
            ] {
                ui.selectable_value(&mut self.selected_format, format, label);
            }
            if ui.button("从文件添加").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("VST", &["dll", "vst3"])
                    .pick_file()
                {
                    self.load_plugin(path);
                }
            }
            if ui
                .add_enabled(!self.scanning, egui::Button::new("重新扫描"))
                .clicked()
            {
                self.scan();
            }
        });
        if self.scanning {
            ui.spinner();
        }
        for error in &self.scan_errors {
            ui.colored_label(Theme::SOLO_AMBER, error);
        }
        let query = self.search.trim().to_lowercase();
        let mut selection = None;
        let mut count = 0;
        for plugin in &self.plugins {
            if self
                .selected_format
                .is_some_and(|format| plugin.format != format)
                || !plugin
                    .path
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(&query)
            {
                continue;
            }
            count += 1;
            let label = format!(
                "{} · {}",
                plugin.name,
                if plugin.format == PluginFormat::Vst3 {
                    "VST3"
                } else {
                    "VST2"
                }
            );
            if ui
                .add_sized(
                    [ui.available_width(), 32.0],
                    egui::Button::new(label).truncate(),
                )
                .on_hover_text(plugin.path.display().to_string())
                .clicked()
            {
                selection = Some(plugin.path.clone());
            }
        }
        if count == 0 && !self.scanning {
            ui.label("没有匹配的效果器");
        }
        if let Some(path) = selection {
            self.load_plugin(path);
        }
        if let Some(message) = &self.message {
            ui.small(message);
        }
    }
    fn load_plugin(&mut self, path: PathBuf) {
        match self.rack.load_plugin(&path) {
            Ok(_) => {
                self.publish_chain();
                self.dialog = None;
                self.tab = Section::Effects;
                self.message = None;
                self.touch();
            }
            Err(error) => self.message = Some(format!("{} · {error}", path.display())),
        }
    }
    fn preset_dialog(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let name = ui.add(
                egui::TextEdit::singleline(&mut self.preset_name)
                    .hint_text("预设名称")
                    .desired_width(180.0),
            );
            if self.focus_search {
                name.request_focus();
                self.focus_search = false;
            }
            if ui
                .add_enabled(
                    !self.preset_name.trim().is_empty(),
                    egui::Button::new("保存效果链"),
                )
                .clicked()
            {
                let name = self.preset_name.trim().to_string();
                self.work(Work::SavePreset(name.clone(), self.rack.save_preset(&name)));
            }
        });
        ui.separator();
        if self.presets.is_empty() {
            ui.label("暂无预设");
        }
        for (name, path) in &self.presets {
            if ui
                .add_sized(
                    [ui.available_width(), 32.0],
                    egui::Button::new(name).truncate(),
                )
                .on_hover_text("载入效果链")
                .clicked()
            {
                self.work(Work::LoadPreset(path.clone()));
            }
        }
        if let Some(message) = &self.message {
            ui.small(message);
        }
    }
    fn settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            for (section, title) in [
                (SettingsTab::General, "常规"),
                (SettingsTab::Audio, "音频"),
                (SettingsTab::Plugins, "插件目录"),
            ] {
                let tab = ui.selectable_value(&mut self.settings_tab, section, title);
                if self.focus_search && self.settings_tab == section {
                    tab.request_focus();
                    self.focus_search = false;
                }
            }
        });
        ui.separator();
        match self.settings_tab {
            SettingsTab::Audio => {
                egui::ComboBox::from_label("引擎采样率")
                    .selected_text(format!("{} Hz", self.draft_format.0))
                    .show_ui(ui, |ui| {
                        for rate in [44100, 48000, 88200, 96000, 192000] {
                            ui.selectable_value(
                                &mut self.draft_format.0,
                                rate,
                                format!("{rate} Hz"),
                            );
                        }
                    });
                egui::ComboBox::from_label("处理块")
                    .selected_text(format!("{} 帧", self.draft_format.1))
                    .show_ui(ui, |ui| {
                        for block in [64, 128, 256, 512, 1024] {
                            ui.selectable_value(
                                &mut self.draft_format.1,
                                block,
                                format!("{block} 帧"),
                            );
                        }
                    });
                if ui
                    .add_enabled(
                        self.draft_format
                            != (self.config.master_sample_rate, self.config.buffer_size),
                        egui::Button::new("应用格式"),
                    )
                    .clicked()
                {
                    let (rate, block) = self.draft_format;
                    let prepared = self.rack.reconfigured(rate as f32, block).and_then(|rack| {
                        let mut processor = rack.processor();
                        self.engine.change_format(
                            rate,
                            block,
                            Some(Box::new(move |audio, frames| {
                                processor.process(audio, frames)
                            })),
                        )?;
                        Ok(rack)
                    });
                    match prepared {
                        Ok(rack) => {
                            self.rack = rack;
                            (self.config.master_sample_rate, self.config.buffer_size) =
                                (rate, block);
                            self.undo = None;
                            self.touch();
                            self.message = Some("引擎格式已更新".into());
                        }
                        Err(error) => self.message = Some(format!("格式切换失败 · {error}")),
                    }
                }
                if let Some(message) = &self.message {
                    ui.small(message);
                }
            }
            SettingsTab::Plugins => {
                if ui
                    .checkbox(&mut self.config.enable_system_vst_dirs, "扫描系统插件目录")
                    .changed()
                {
                    self.scan();
                    self.touch();
                }
                let mut remove = None;
                for (index, path) in self.config.custom_vst_dirs.iter().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        if ui.small_button("移除").clicked() {
                            remove = Some(index);
                        }
                        ui.label(path.display().to_string());
                    });
                }
                if let Some(index) = remove {
                    self.config.custom_vst_dirs.remove(index);
                    self.scan();
                    self.touch();
                }
                if ui.button("添加插件目录").clicked() {
                    if let Some(path) = rfd::FileDialog::new().pick_folder() {
                        if !self.config.custom_vst_dirs.contains(&path) {
                            self.config.custom_vst_dirs.push(path);
                            self.scan();
                            self.touch();
                        }
                    }
                }
                if ui
                    .add_enabled(!self.scanning, egui::Button::new("重新扫描"))
                    .clicked()
                {
                    self.scan();
                }
                for error in &self.scan_errors {
                    ui.colored_label(Theme::SOLO_AMBER, error);
                }
            }
            SettingsTab::General => {
                ui.label(concat!("LineIn Player v", env!("CARGO_PKG_VERSION")));
                ui.horizontal(|ui| {
                    ui.label("界面动画");
                    for (animation, label) in
                        [(Animation::Reduced, "偏少"), (Animation::Rich, "丰富")]
                    {
                        if ui
                            .selectable_value(&mut self.config.animation, animation, label)
                            .changed()
                        {
                            self.touch();
                        }
                    }
                });
                if ui
                    .checkbox(&mut self.config.auto_start, "打开应用时启动已保存的监听")
                    .changed()
                {
                    self.touch();
                }
                if ui
                    .checkbox(&mut self.config.minimize_to_tray, "关闭窗口时保留在托盘")
                    .changed()
                {
                    self.touch();
                }
                ui.separator();
                if self.tray.as_ref().is_some_and(SystemTray::available)
                    && ui.button("隐藏到托盘").clicked()
                {
                    self.hide_to_tray(ctx);
                }
                if ui.button("退出应用").clicked() {
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }
}
