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
        let settings = dialog == Dialog::Settings;
        let scroll = ScrollArea::vertical()
            .max_height(size.y)
            .auto_shrink([false, true]);
        egui::Window::new(title)
            .id(egui::Id::new(("dialog", title)))
            .open(&mut open)
            .collapsible(false)
            .frame(
                egui::Frame::window(&ctx.style()).inner_margin(egui::Margin::symmetric(10.0, 6.0)),
            )
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .min_width(if settings { size.x.min(348.0) } else { 220.0 })
            .default_width(size.x.min(510.0))
            .max_size(size)
            .resizable([true, false])
            .show(ctx, |ui| match dialog {
                Dialog::Settings => self.settings(ui, ctx, size.y),
                Dialog::Devices(input, replace) => {
                    scroll.show(ui, |ui| self.picker(ui, input, replace.as_deref()));
                }
                Dialog::Effects => {
                    scroll.show(ui, |ui| self.browser(ui));
                }
                Dialog::Presets => {
                    scroll.show(ui, |ui| self.preset_dialog(ui));
                }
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
            let response = ui.add_enabled(!active, Theme::button(label).list_row());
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
        if ui.add(Theme::button("刷新设备")).clicked() {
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
                Theme::choice(ui, &mut self.selected_format, format, label, 56.0);
            }
            if ui.add(Theme::button("从文件添加")).clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("VST", &["dll", "vst3"])
                    .pick_file()
                {
                    self.load_plugin(path);
                }
            }
            if ui
                .add_enabled(!self.scanning, Theme::button("重新扫描"))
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
                .add(Theme::button(label).list_row())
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
                    Theme::button("保存效果链"),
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
                .add(Theme::button(name.as_str()).list_row())
                .on_hover_text(name)
                .clicked()
            {
                self.work(Work::LoadPreset(path.clone()));
            }
        }
        if let Some(message) = &self.message {
            ui.small(message);
        }
    }
    fn settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, height: f32) {
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 2.0 * ui.spacing().item_spacing.x) / 3.0;
            for (section, title) in [
                (SettingsTab::General, "常规"),
                (SettingsTab::Audio, "音频"),
                (SettingsTab::Plugins, "插件目录"),
            ] {
                let tab = Theme::choice(ui, &mut self.settings_tab, section, title, width);
                if self.focus_search && self.settings_tab == section {
                    tab.request_focus();
                    self.focus_search = false;
                }
            }
        });
        let current = (self.config.master_sample_rate, self.config.buffer_size);
        match self.settings_tab {
            SettingsTab::General => Theme::status_display(
                ui,
                concat!("LineIn Player v", env!("CARGO_PKG_VERSION")),
                match self.renderer {
                    eframe::Renderer::Wgpu => "Direct3D 12",
                    eframe::Renderer::Glow => "OpenGL",
                },
            ),
            SettingsTab::Audio => Theme::status_display(
                ui,
                "当前格式",
                &format!("{} Hz  ·  {} 帧", current.0, current.1),
            ),
            SettingsTab::Plugins => {
                let status = if self.scanning {
                    "扫描中…".to_owned()
                } else {
                    format!("已发现 {} 个插件", self.plugins.len())
                };
                Theme::status_display(ui, "VST2 / VST3", &status);
            }
        }

        let body_height = (height - 132.0).clamp(108.0, 120.0);
        Theme::channel_strip(ui, |ui| {
            ui.set_min_height(body_height);
            match self.settings_tab {
                SettingsTab::General => self.general_settings(ui, body_height),
                SettingsTab::Audio => self.audio_settings(ui),
                SettingsTab::Plugins => self.plugin_settings(ui, body_height),
            }
        });

        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                match self.settings_tab {
                    SettingsTab::General => {
                        let exit = RichText::new("退出应用").color(Theme::CLIP_RED);
                        if ui.add(Theme::button(exit).width(100.0)).clicked() {
                            self.quitting = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if self.tray.as_ref().is_some_and(SystemTray::available)
                            && ui.add(Theme::button("隐藏到托盘").width(100.0)).clicked()
                        {
                            self.hide_to_tray(ctx);
                        }
                    }
                    SettingsTab::Audio => {
                        let changed = self.draft_format != current;
                        let apply = RichText::new("应用格式").color(Theme::READOUT_INK);
                        if ui
                            .add_enabled(changed, Theme::button(apply).width(100.0))
                            .clicked()
                        {
                            self.apply_format();
                        }
                        if ui
                            .add_enabled(changed, Theme::button("还原").width(100.0))
                            .clicked()
                        {
                            self.draft_format = current;
                            self.format_error = None;
                        }
                    }
                    SettingsTab::Plugins => {
                        if ui.add(Theme::button("添加插件目录").width(112.0)).clicked() {
                            if let Some(path) = rfd::FileDialog::new().pick_folder() {
                                if !self.config.custom_vst_dirs.contains(&path) {
                                    self.config.custom_vst_dirs.push(path);
                                    self.scan();
                                    self.touch();
                                }
                            }
                        }
                        if ui
                            .add_enabled(!self.scanning, Theme::button("重新扫描").width(100.0))
                            .clicked()
                        {
                            self.scan();
                        }
                    }
                }
            });
        });
        if self.settings_tab == SettingsTab::Audio {
            if let Some(error) = &self.format_error {
                ui.add(egui::Label::new(RichText::new(error).color(Theme::SOLO_AMBER)).truncate())
                    .on_hover_text(error);
            }
        }
    }

    fn general_settings(&mut self, ui: &mut egui::Ui, height: f32) {
        ui.spacing_mut().item_spacing.y = (height - 3.0 * 28.0 - 2.0 * 2.0) / 4.0;
        ui.horizontal(|ui| {
            ui.label("界面动画");
            ui.add_space((ui.available_width() - SWITCH_WIDTH).max(0.0));
            let width = (SWITCH_WIDTH - ui.spacing().item_spacing.x) * 0.5;
            for (animation, label) in [(Animation::Reduced, "偏少"), (Animation::Rich, "丰富")]
            {
                if Theme::choice(ui, &mut self.config.animation, animation, label, width).changed()
                {
                    self.touch();
                }
            }
        });
        Theme::groove(ui);
        if setting_switch(ui, "启动应用", "自动开始监听", &mut self.config.auto_start) {
            self.touch();
        }
        Theme::groove(ui);
        if setting_switch(
            ui,
            "关闭窗口",
            "保留在托盘",
            &mut self.config.minimize_to_tray,
        ) {
            self.touch();
        }
    }

    fn audio_settings(&mut self, ui: &mut egui::Ui) {
        let before = self.draft_format;
        ui.small("引擎采样率 (kHz)");
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 4.0 * ui.spacing().item_spacing.x) / 5.0;
            for rate in [44100, 48000, 88200, 96000, 192000] {
                let label = (rate as f64 / 1000.0).to_string();
                Theme::choice(ui, &mut self.draft_format.0, rate, &label, width);
            }
        });
        let duration = self.draft_format.1 as f64 * 1000.0 / self.draft_format.0 as f64;
        ui.small(format!("处理块 (帧)    ·    每块 {duration:.2} ms"));
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 4.0 * ui.spacing().item_spacing.x) / 5.0;
            for block in [64, 128, 256, 512, 1024] {
                Theme::choice(
                    ui,
                    &mut self.draft_format.1,
                    block,
                    &block.to_string(),
                    width,
                );
            }
        });
        if before != self.draft_format {
            self.format_error = None;
        }
    }

    fn apply_format(&mut self) {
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
                (self.config.master_sample_rate, self.config.buffer_size) = (rate, block);
                self.undo = None;
                self.touch();
                self.format_error = None;
                self.message = Some("引擎格式已更新".into());
            }
            Err(error) => self.format_error = Some(format!("格式切换失败 · {error}")),
        }
    }

    fn plugin_settings(&mut self, ui: &mut egui::Ui, height: f32) {
        if setting_switch(
            ui,
            "扫描范围",
            "系统插件目录",
            &mut self.config.enable_system_vst_dirs,
        ) {
            self.scan();
            self.touch();
        }
        ui.small(format!(
            "自定义目录 ({})",
            self.config.custom_vst_dirs.len()
        ));
        let mut remove = None;
        ScrollArea::vertical()
            .id_salt("plugin-directories")
            .max_height(height - 58.0)
            .min_scrolled_height(28.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.config.custom_vst_dirs.is_empty() {
                    ui.colored_label(Theme::TEXT_MUTED, "尚未添加目录");
                }
                for (index, path) in self.config.custom_vst_dirs.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let name = path.display().to_string();
                        let width = ui.available_width() - 56.0 - ui.spacing().item_spacing.x;
                        let fitted = Theme::fit_name(ui, &name, width);
                        ui.add_sized(
                            [width, 28.0],
                            egui::Label::new(fitted).halign(Align::Min).truncate(),
                        )
                        .on_hover_text(name);
                        if ui.add(Theme::button("移除").width(56.0)).clicked() {
                            remove = Some(index);
                        }
                    });
                }
                for error in &self.scan_errors {
                    ui.colored_label(Theme::SOLO_AMBER, error);
                }
            });
        if let Some(index) = remove {
            self.config.custom_vst_dirs.remove(index);
            self.scan();
            self.touch();
        }
    }
}

const SWITCH_WIDTH: f32 = 168.0;

fn setting_switch(ui: &mut egui::Ui, label: &str, action: &str, active: &mut bool) -> bool {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add_space((ui.available_width() - SWITCH_WIDTH).max(0.0));
        let response = Theme::lamp_button(
            ui,
            RichText::new(action),
            Theme::SIGNAL_GREEN,
            *active,
            SWITCH_WIDTH,
        );
        if response.clicked() {
            *active = !*active;
        }
        response.clicked()
    })
    .inner
}
