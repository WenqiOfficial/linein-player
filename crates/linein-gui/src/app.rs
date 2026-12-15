use crate::{
    config::{Animation, AppConfig, ConfigManager, TrackConfig},
    debug_log::FrameLog,
    inventory::{Background, Catalog, Event, Work},
    meter_refresh::MeterRefresh,
    patchbay::{BusSignals, Jack, Patchbay, Signal},
    theme::AudioTheme as Theme,
    tray::{SystemTray, TrayAction},
};
use eframe::egui::{self, Align, Layout, RichText, ScrollArea};
use linein_core::{
    device::{AudioDeviceInfo, DeviceType},
    engine::{AudioEngine, Connection, EngineState, RouteTrack},
};
use std::{
    path::PathBuf,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use vst_host::{
    rack::{PluginRack, PluginSlot},
    scanner::{PluginFormat, ScannedPlugin, VstScanner},
};
#[path = "dialogs.rs"]
mod dialogs;
#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Inputs,
    Effects,
    Outputs,
    Wiring,
}
impl Section {
    const ALL: [Self; 3] = [Self::Inputs, Self::Effects, Self::Outputs];
    const TABS: [Self; 4] = [Self::Inputs, Self::Effects, Self::Outputs, Self::Wiring];
    fn title(self) -> &'static str {
        match self {
            Self::Inputs => "输入",
            Self::Effects => "效果链",
            Self::Outputs => "输出",
            Self::Wiring => "线路",
        }
    }
    fn add(self) -> Option<&'static str> {
        match self {
            Self::Inputs => Some("添加输入"),
            Self::Effects => Some("添加效果器"),
            Self::Outputs => Some("添加输出"),
            Self::Wiring => None,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Dialog {
    Devices(bool, Option<String>),
    Effects,
    Presets,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Audio,
    Plugins,
}

enum Removed {
    Track(usize, RouteTrack),
    Effect(usize, PluginSlot),
}

pub struct LineInApp {
    engine: AudioEngine,
    rack: PluginRack,
    config: AppConfig,
    tracks: Vec<RouteTrack>,
    catalog: Catalog,
    catalog_ready: bool,
    background: Option<Background>,
    tray: Option<SystemTray>,
    meters: MeterRefresh,
    patchbay: Patchbay,
    tab: Section,
    dialog: Option<Dialog>,
    dialog_opener: Option<egui::Id>,
    search: String,
    focus_search: bool,
    selected_format: Option<PluginFormat>,
    plugins: Vec<ScannedPlugin>,
    scan_errors: Vec<String>,
    scanning: bool,
    presets: Vec<(String, PathBuf)>,
    preset_name: String,
    settings_tab: SettingsTab,
    renderer: eframe::Renderer,
    draft_format: (u32, usize),
    format_error: Option<String>,
    message: Option<String>,
    undo: Option<Removed>,
    dirty: Option<Instant>,
    quitting: bool,
    hidden_to_tray: bool,
    auto_start_pending: bool,
    editor_was_open: bool,
    last_muted: Option<bool>,
    frame_log: Option<FrameLog>,
}

impl LineInApp {
    pub fn new(cc: &eframe::CreationContext<'_>, debug: bool) -> Self {
        let frame_log = debug.then(|| FrameLog::new(cc));
        Theme::apply(&cc.egui_ctx);
        let config = ConfigManager::load_at(&ConfigManager::config_file());
        let error = config
            .as_ref()
            .err()
            .map(|error| format!("配置读取失败 · {error}"));
        let mut app = Self::from_config(config.unwrap_or_default());
        app.renderer = if cc.gl.is_some() {
            eframe::Renderer::Glow
        } else {
            eframe::Renderer::Wgpu
        };
        app.frame_log = frame_log;
        app.message = error;
        app.tray = Some(SystemTray::new(cc));
        app.background = Some(Background::new(cc.egui_ctx.clone()));
        app.meters.start(cc.egui_ctx.clone());
        app.scan();
        app
    }
    fn from_config(config: AppConfig) -> Self {
        let format = (config.master_sample_rate, config.buffer_size);
        let mut engine = AudioEngine::new(format.0, format.1);
        {
            let master = engine.master_settings();
            let mut settings = master.write();
            settings.gain = config.master_gain;
            settings.mute = config.master_mute;
        }
        let mut rack = PluginRack::new(format.0 as f32, format.1);
        if let Some(preset) = &config.vst_preset {
            rack.restore_session(preset);
        }
        let tracks: Vec<_> = config
            .inputs
            .iter()
            .map(|track| track.restore(true, &[]))
            .chain(config.outputs.iter().map(|track| track.restore(false, &[])))
            .collect();
        for track in &tracks {
            engine.put(track.clone());
        }
        let app = Self {
            auto_start_pending: config.auto_start,
            config,
            engine,
            rack,
            tracks,
            catalog: Catalog::default(),
            catalog_ready: false,
            background: None,
            tray: None,
            meters: MeterRefresh::default(),
            patchbay: Patchbay::default(),
            tab: Section::Inputs,
            dialog: None,
            dialog_opener: None,
            search: String::new(),
            focus_search: false,
            selected_format: None,
            plugins: vec![],
            scan_errors: vec![],
            scanning: false,
            presets: vec![],
            preset_name: String::new(),
            settings_tab: SettingsTab::General,
            renderer: eframe::Renderer::default(),
            draft_format: format,
            format_error: None,
            message: None,
            undo: None,
            dirty: None,
            quitting: false,
            hidden_to_tray: false,
            editor_was_open: false,
            last_muted: None,
            frame_log: None,
        };
        app.publish_chain();
        app
    }
    fn publish_chain(&self) {
        let mut chain = self.rack.processor();
        self.engine
            .set_vst_callback(Some(Box::new(move |buffer, frames| {
                chain.process(buffer, frames)
            })));
    }
    fn touch(&mut self) {
        self.dirty = Some(Instant::now());
    }
    fn work(&self, task: Work) {
        if let Some(worker) = &self.background {
            worker.send(task);
        }
    }
    fn scan(&mut self) {
        let mut paths = self.config.custom_vst_dirs.clone();
        if self.config.enable_system_vst_dirs {
            paths.extend(VstScanner::default_system_paths());
        }
        self.scanning = true;
        self.work(Work::Scan(paths));
    }
    fn snapshot(&mut self) {
        let master = self.engine.master_settings();
        self.config.master_gain = master.read().gain;
        self.config.master_mute = master.read().mute;
        self.config.inputs = self
            .tracks
            .iter()
            .filter(|track| track.input)
            .map(TrackConfig::snapshot)
            .collect();
        self.config.outputs = self
            .tracks
            .iter()
            .filter(|track| !track.input)
            .map(TrackConfig::snapshot)
            .collect();
        self.config.vst_preset = Some(self.rack.save_preset("current"));
        self.config.version = 2;
    }
    fn queue_save(&mut self) {
        self.snapshot();
        self.work(Work::Save(Box::new(self.config.clone())));
        self.dirty = None;
    }
    fn inventory(&mut self, catalog: Catalog) {
        for track in &mut self.tracks {
            if let Some(found) = track.info.match_saved(catalog.devices(track.input)) {
                let migrated = track.info.id != found.id;
                track.info = found.clone();
                if migrated {
                    self.engine.put(track.clone());
                    self.dirty = Some(Instant::now());
                }
                if !self.engine.requested() {
                    *track.connection.write() = Connection::Idle;
                }
            } else if !self.engine.requested() {
                *track.connection.write() =
                    Connection::Offline("等待原设备，或选择其他端点".into());
            }
        }
        self.catalog = catalog;
        self.catalog_ready = true;
        if self.auto_start_pending {
            self.auto_start_pending = false;
            self.engine.start();
        }
    }
    fn events(&mut self) {
        while let Some(event) = self
            .background
            .as_ref()
            .and_then(|worker| worker.events.try_recv().ok())
        {
            match event {
                Event::Devices(catalog) => self.inventory(catalog),
                Event::Plugins(plugins, errors) => {
                    self.plugins = plugins;
                    self.scan_errors = errors;
                    self.scanning = false;
                }
                Event::Saved(Err(error)) => {
                    self.message = Some(format!("保存失败 · {error}"));
                    self.touch();
                }
                Event::Saved(Ok(())) => {}
                Event::Presets(items) => self.presets = items,
                Event::PresetSaved(result) => {
                    self.message = Some(
                        result
                            .map(|_| "效果链预设已保存".into())
                            .unwrap_or_else(|error| error),
                    )
                }
                Event::PresetLoaded(result) => {
                    match result.and_then(|preset| self.rack.load_preset(&preset)) {
                        Ok(()) => {
                            self.publish_chain();
                            self.undo = None;
                            self.dialog = None;
                            self.touch();
                            self.message = Some("已载入效果链预设".into());
                        }
                        Err(error) => self.message = Some(format!("载入失败 · {error}")),
                    }
                }
            }
        }
        let editor_open = self
            .rack
            .slots
            .iter()
            .any(|slot| slot.editor.as_ref().is_some_and(|editor| editor.is_open()));
        if self.editor_was_open && !editor_open {
            self.touch();
        }
        self.editor_was_open = editor_open;
        if self
            .dirty
            .is_some_and(|time| time.elapsed() >= Duration::from_millis(550))
        {
            self.queue_save();
        }
    }
    fn open(&mut self, dialog: Dialog) {
        if dialog == Dialog::Settings {
            self.draft_format = (self.config.master_sample_rate, self.config.buffer_size);
            self.format_error = None;
        }
        if dialog == Dialog::Presets {
            self.work(Work::Presets);
        }
        self.dialog = Some(dialog);
        self.search.clear();
        self.focus_search = true;
    }
    fn add_action(&mut self, section: Section) {
        self.open(match section {
            Section::Inputs => Dialog::Devices(true, None),
            Section::Outputs => Dialog::Devices(false, None),
            Section::Effects => Dialog::Effects,
            Section::Wiring => return,
        });
    }
    fn choose_device(&mut self, input: bool, replace: Option<&str>, device: AudioDeviceInfo) {
        if self.tracks.iter().any(|t| {
            t.input == input
                && t.info.id == device.id
                && t.info.device_type == device.device_type
                && Some(t.key.as_str()) != replace
        }) {
            return;
        }
        if let Some(key) = replace {
            let Some(track) = self.tracks.iter_mut().find(|track| track.key == key) else {
                return;
            };
            track.info = device;
            track.options.channel_pair = 0;
            self.engine.put(track.clone());
        } else {
            let track = RouteTrack::new(
                uuid::Uuid::new_v4().to_string(),
                device,
                input,
                Default::default(),
                Default::default(),
            );
            self.engine.put(track.clone());
            self.tracks.push(track);
        }
        self.tab = if input {
            Section::Inputs
        } else {
            Section::Outputs
        };
        self.dialog = None;
        self.message = None;
        self.touch();
    }
    fn toggle_mute(&mut self) {
        let master = self.engine.master_settings();
        let mut settings = master.write();
        settings.mute = !settings.mute;
        drop(settings);
        self.touch();
    }
    fn control(&mut self) {
        self.auto_start_pending = false;
        if self.engine.requested() {
            self.engine.stop();
            return;
        }
        match self.engine.state() {
            EngineState::NeedsInput => self.add_action(Section::Inputs),
            EngineState::NeedsOutput => self.add_action(Section::Outputs),
            _ => self.engine.start(),
        }
    }
    fn undo(&mut self) {
        match self.undo.take() {
            Some(Removed::Track(index, track)) => {
                if self.tracks.iter().any(|existing| {
                    existing.input == track.input
                        && existing.info.device_type == track.info.device_type
                        && existing.info.id == track.info.id
                }) {
                    return;
                }
                self.engine.put(track.clone());
                self.tracks.insert(index.min(self.tracks.len()), track);
            }
            Some(Removed::Effect(index, slot)) => {
                self.rack
                    .slots
                    .insert(index.min(self.rack.slots.len()), slot);
                self.publish_chain();
            }
            None => return,
        }
        self.message = None;
        self.touch();
    }
    fn draw(&mut self, ctx: &egui::Context) {
        self.meters.begin_frame();
        let mut patchbay = std::mem::take(&mut self.patchbay);
        patchbay.clear();
        let enabled = self.dialog.is_none();
        let transport = self.engine.state();
        let requested = self.engine.requested();
        let mut animate_patchbay = None;
        egui::TopBottomPanel::top("transport")
            .frame(Theme::faceplate(12.0))
            .show(ctx, |ui| {
                if !enabled {
                    ui.disable();
                }
                let wide = ui.available_width() >= 560.0;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("LineIn").strong().size(24.0));
                    ui.separator();
                    let state = match transport {
                        EngineState::NeedsInput => "缺少输入",
                        EngineState::NeedsOutput => "缺少输出",
                        EngineState::Ready => "就绪",
                        EngineState::Starting => "连接中",
                        EngineState::Listening => "监听中",
                        EngineState::Offline => "设备离线",
                    };
                    Theme::indicator(
                        ui,
                        state,
                        if transport == EngineState::Listening {
                            Theme::SIGNAL_GREEN
                        } else {
                            Theme::SOLO_AMBER
                        },
                        transport != EngineState::Ready,
                    );
                    let clicked = match (requested, transport) {
                        (false, EngineState::NeedsInput) => dialog_button(
                            ui.add(Theme::button("添加输入")),
                            &mut self.dialog_opener,
                        ),
                        (false, EngineState::NeedsOutput) => dialog_button(
                            ui.add(Theme::button("添加输出")),
                            &mut self.dialog_opener,
                        ),
                        _ => Theme::listen_button(ui, requested).clicked(),
                    };
                    if clicked {
                        self.control();
                    }
                    if wide {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            self.transport_tools(ui);
                        });
                    }
                });
                if !wide {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        self.transport_tools(ui);
                    });
                }
            });
        egui::TopBottomPanel::bottom("master")
            .frame(Theme::faceplate(10.0))
            .show(ctx, |ui| {
                if !enabled {
                    ui.disable();
                }
                let master = self.engine.master_settings();
                let meter = self.engine.master_meter();
                let settings = master.read().clone();
                let wide = ui.available_width() >= 760.0;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("总输出").strong().size(16.0));
                    if Theme::toggle(ui, settings.mute, "总静音").clicked() {
                        self.toggle_mute();
                    }
                    let space = ui.available_width();
                    let width = if wide { space * 0.36 } else { space };
                    if let Some(gain) = gain_control(ui, settings.gain, width) {
                        master.write().gain = gain;
                        self.touch();
                    }
                    if wide {
                        Theme::draw_hardware_vu_meter(
                            ui,
                            &self.meters,
                            &meter,
                            ui.available_width(),
                            24.0,
                        );
                    }
                });
                if !wide {
                    Theme::draw_hardware_vu_meter(
                        ui,
                        &self.meters,
                        &meter,
                        ui.available_width(),
                        20.0,
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    let rate = self.config.master_sample_rate;
                    ui.label(
                        RichText::new(format!(
                            "{} kHz · {} 帧 · 处理块 {:.2} ms",
                            rate as f64 / 1000.0,
                            self.config.buffer_size,
                            self.config.buffer_size as f64 * 1000.0 / rate as f64
                        ))
                        .monospace()
                        .size(11.0)
                        .color(Theme::READOUT_INK),
                    );
                    if self.undo.is_some() && ui.add(Theme::button("撤销移除")).clicked() {
                        self.undo();
                    }
                    if let Some(message) = &self.message {
                        ui.add(egui::Label::new(RichText::new(message).small()).truncate())
                            .on_hover_text(message);
                    }
                });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(Theme::BG_APP).inner_margin(12.0))
            .show(ctx, |ui| {
                if !enabled {
                    ui.disable();
                }
                if ui.available_width() >= 960.0 {
                    let gap = (ui.available_width() * 0.028).clamp(28.0, 46.0);
                    ui.spacing_mut().item_spacing.x = gap;
                    let width = ui.available_width() - gap * 2.0;
                    let effects = (width * 0.27).clamp(252.0, 332.0);
                    let route_width = (width - effects) / 2.0;
                    ui.horizontal_top(|ui| {
                        for (section, width) in
                            Section::ALL
                                .into_iter()
                                .zip([route_width, effects, route_width])
                        {
                            let height = ui.available_height();
                            ui.allocate_ui_with_layout(
                                egui::vec2(width, height),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    ui.set_width(width);
                                    self.section(ui, section, Some(&mut patchbay));
                                },
                            );
                        }
                    });
                    animate_patchbay =
                        patchbay.paint(ui, self.config.animation, self.bus_signals(&patchbay));
                } else {
                    ui.horizontal(|ui| {
                        for section in Section::TABS {
                            Theme::choice(ui, &mut self.tab, section, section.title(), 58.0);
                        }
                        if let Some(label) = self.tab.add().filter(|_| self.count(self.tab) > 0) {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if dialog_button(
                                    ui.add(Theme::button(label)),
                                    &mut self.dialog_opener,
                                ) {
                                    self.add_action(self.tab);
                                }
                            });
                        }
                    });
                    ui.add_space(5.0);
                    if self.tab == Section::Wiring {
                        animate_patchbay = self.wiring_page(ui, &mut patchbay);
                    } else {
                        self.section(ui, self.tab, None);
                    }
                }
            });
        self.dialogs(ctx);
        if self.dialog.is_none() {
            if enabled {
                self.dialog_opener = None;
            } else {
                ctx.request_repaint();
            }
        }
        self.meters.end_frame(
            self.engine.requested(),
            self.config.animation == Animation::Rich,
            animate_patchbay,
        );
        self.patchbay = patchbay;
    }

    fn transport_tools(&mut self, ui: &mut egui::Ui) {
        if dialog_button(ui.add(Theme::button("设置")), &mut self.dialog_opener) {
            self.open(Dialog::Settings);
        }
        if dialog_button(ui.add(Theme::button("效果链预设")), &mut self.dialog_opener) {
            self.open(Dialog::Presets);
        }
    }

    fn count(&self, section: Section) -> usize {
        match section {
            Section::Effects => self.rack.slots.len(),
            Section::Wiring => self.tracks.len(),
            _ => self
                .tracks
                .iter()
                .filter(|track| track.input == (section == Section::Inputs))
                .count(),
        }
    }

    fn wiring_live(&self) -> bool {
        self.engine.requested()
            && self
                .tracks
                .iter()
                .any(|track| !track.input && track.has_callback())
    }

    fn bus_signals(&self, patchbay: &Patchbay) -> BusSignals {
        if !patchbay.has_hub() {
            return BusSignals::default();
        }
        let live = self.wiring_live();
        let any_solo = self.any_solo();
        let upstream = live
            && self.tracks.iter().any(|track| {
                track.input
                    && track.has_callback()
                    && Jack::passes(true, &track.settings.read(), any_solo, true)
            });
        let processing = self.rack.slots.iter().any(|slot| slot.processing_enabled());
        let [send, returned] = self.engine.effect_meters();
        BusSignals {
            send: self.signal(send, upstream),
            returned: self.signal(returned, live && processing),
            output: self.signal(&self.engine.master_meter(), live && self.master_passes()),
            processing,
        }
    }

    fn signal(
        &self,
        source: &std::sync::Arc<linein_core::meter::LevelMeter>,
        enabled: bool,
    ) -> Signal {
        Signal {
            enabled,
            flow: self.meters.flow(source, enabled),
        }
    }

    fn any_solo(&self) -> bool {
        self.tracks
            .iter()
            .any(|track| track.input && track.has_callback() && track.settings.read().solo)
    }

    fn master_passes(&self) -> bool {
        let master = self.engine.master_settings();
        let settings = master.read();
        !settings.mute && settings.gain > 0.0
    }

    fn wiring_page(&mut self, ui: &mut egui::Ui, patchbay: &mut Patchbay) -> Option<Duration> {
        Theme::panel()
            .show(ui, |ui| {
                if self.tracks.is_empty() {
                    for section in [Section::Inputs, Section::Outputs] {
                        if section.add().is_some_and(|label| {
                            dialog_button(
                                Theme::draw_channel_empty_placeholder(ui, label),
                                &mut self.dialog_opener,
                            )
                        }) {
                            self.add_action(section);
                        }
                    }
                    return None;
                }
                ui.horizontal(|ui| {
                    ui.strong("输入设备");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.strong("输出设备");
                    });
                });
                let any_solo = self.any_solo();
                let master_passes = self.master_passes();
                let live = self.wiring_live();
                ScrollArea::vertical()
                    .id_salt("wiring")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let row_height = 46.0;
                        let inputs = self.count(Section::Inputs);
                        let outputs = self.count(Section::Outputs);
                        let width = ui.available_width();
                        let (area, _) = ui.allocate_exact_size(
                            egui::vec2(
                                width,
                                (inputs.max(outputs) as f32 * row_height + 8.0).max(116.0),
                            ),
                            egui::Sense::hover(),
                        );
                        let plate_width = 74.0;
                        let visible = ui.clip_rect().intersect(area);
                        patchbay.compact_hub(visible);
                        let cable_width = ((width - plate_width) * 0.16).clamp(26.0, 78.0);
                        let left_edge = visible.center().x - plate_width / 2.0 - cable_width;
                        let right_edge = visible.center().x + plate_width / 2.0 + cable_width;
                        let mut lanes = [0; 2];
                        for track in &self.tracks {
                            let side = usize::from(!track.input);
                            let lane = lanes[side];
                            lanes[side] += 1;
                            let top = area.top() + 4.0 + lane as f32 * row_height;
                            let (left, right) = if track.input {
                                (area.left(), left_edge)
                            } else {
                                (right_edge, area.right())
                            };
                            let rect = egui::Rect::from_min_max(
                                egui::pos2(left, top),
                                egui::pos2(right, top + row_height - 8.0),
                            );
                            let passing = live
                                && track.has_callback()
                                && Jack::passes(
                                    track.input,
                                    &track.settings.read(),
                                    any_solo,
                                    master_passes,
                                );
                            patchbay.jack(
                                visible,
                                Jack::new(
                                    rect,
                                    track.input,
                                    lane,
                                    self.signal(track.route_meter(), passing),
                                ),
                            );
                            if !ui.is_rect_visible(rect) {
                                continue;
                            }
                            let response = ui
                                .interact(rect, ui.id().with(&track.key), egui::Sense::hover())
                                .on_hover_text(&track.info.name);
                            Theme::readout_well(ui, rect, response.hovered());
                            ui.painter().text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                Theme::fit_name(
                                    ui,
                                    &track.info.name,
                                    (rect.width() - 20.0).max(0.0),
                                ),
                                egui::TextStyle::Body.resolve(ui.style()),
                                Theme::TEXT_PRIMARY,
                            );
                        }
                        patchbay.paint(ui, self.config.animation, self.bus_signals(patchbay))
                    })
                    .inner
            })
            .inner
    }

    fn section(
        &mut self,
        ui: &mut egui::Ui,
        section: Section,
        mut patchbay: Option<&mut Patchbay>,
    ) {
        ui.push_id(section as usize, |ui| {
            Theme::panel().show(ui, |ui| {
                ui.set_min_height((ui.available_height() - 2.0).max(0.0));
                ui.set_min_width(ui.available_width());
                let count = self.count(section);
                if patchbay.is_some() {
                    Theme::channel_strip(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(section.title()).strong().size(16.0));
                            if count > 0 {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if section.add().is_some_and(|label| {
                                        dialog_button(
                                            ui.add(Theme::button(label)),
                                            &mut self.dialog_opener,
                                        )
                                    }) {
                                        self.add_action(section);
                                    }
                                });
                            } else {
                                ui.allocate_space(egui::vec2(0.0, 28.0));
                            }
                        });
                    });
                    ui.add_space(5.0);
                }
                if let Some(patchbay) = patchbay
                    .as_deref_mut()
                    .filter(|_| section == Section::Effects && !self.tracks.is_empty())
                {
                    patchbay.reserve_hub(ui);
                }
                ScrollArea::vertical()
                    .id_salt("items")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if count == 0 {
                            if section.add().is_some_and(|label| {
                                dialog_button(
                                    Theme::draw_channel_empty_placeholder(ui, label),
                                    &mut self.dialog_opener,
                                )
                            }) {
                                self.add_action(section);
                            }
                        } else if section == Section::Effects {
                            self.effects(ui, patchbay);
                        } else {
                            self.routes(ui, section == Section::Inputs, patchbay);
                        }
                    });
            })
        });
    }
    fn routes(&mut self, ui: &mut egui::Ui, input: bool, mut patchbay: Option<&mut Patchbay>) {
        let mut remove = None;
        let mut replace = None;
        let mut changed = false;
        let any_solo = self.any_solo();
        let master_passes = self.master_passes();
        let live = patchbay.is_some() && self.wiring_live();
        for (lane, (index, track)) in self
            .tracks
            .iter_mut()
            .enumerate()
            .filter(|(_, track)| track.input == input)
            .enumerate()
        {
            let known = track
                .info
                .match_saved(self.catalog.devices(input))
                .is_some();
            let state = track.connection.read().clone();
            let has_callback = track.has_callback();
            let mut carries_signal = false;
            let mut reconfigure = false;
            ui.push_id(egui::Id::new(&track.key), |ui| {
                let strip = card(ui, |ui| {
                    Theme::nameplate(ui, &track.info.name);
                    let mut settings = track.settings.read().clone();
                    let mut settings_changed = false;
                    let offline =
                        matches!(state, Connection::Offline(_)) || (self.catalog_ready && !known);
                    let label = if offline && known {
                        "连接失败"
                    } else if offline {
                        "设备离线"
                    } else if matches!(state, Connection::Opening) {
                        "连接中"
                    } else if track.info.device_type.follows_default() {
                        "跟随系统"
                    } else if track.info.device_type == DeviceType::Loopback {
                        "桌面回环"
                    } else if has_callback {
                        "已连接"
                    } else {
                        "待监听"
                    };
                    ui.horizontal_wrapped(|ui| {
                        Theme::indicator(
                            ui,
                            label,
                            if offline {
                                Theme::SOLO_AMBER
                            } else {
                                Theme::SIGNAL_GREEN
                            },
                            offline || has_callback,
                        );
                        if Theme::toggle(ui, settings.mute, "静音").clicked() {
                            settings.mute = !settings.mute;
                            settings_changed = true;
                        }
                        if input && Theme::toggle(ui, settings.solo, "独奏").clicked() {
                            settings.solo = !settings.solo;
                            settings_changed = true;
                        }
                        if offline {
                            if dialog_button(
                                ui.add(Theme::button("更换设备")),
                                &mut self.dialog_opener,
                            ) {
                                replace = Some(track.key.clone());
                            }
                            if ui.add(Theme::button("重试")).clicked() {
                                self.engine.retry();
                                if let Some(worker) = &self.background {
                                    worker.send(Work::Refresh);
                                }
                            }
                        }
                    });
                    ui.horizontal_top(|ui| {
                        let width =
                            ui.available_width() - Theme::PAN_WIDTH - ui.spacing().item_spacing.x;
                        ui.allocate_ui_with_layout(
                            egui::vec2(width, 0.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(width);
                                Theme::draw_hardware_vu_meter(
                                    ui,
                                    &self.meters,
                                    &track.meter,
                                    width,
                                    21.0,
                                );
                                if let Some(gain) = gain_control(ui, settings.gain, width) {
                                    settings.gain = gain;
                                    settings_changed = true;
                                }
                            },
                        );
                        settings_changed |= Theme::draw_hardware_pan(ui, &mut settings.pan);
                    });
                    ui.collapsing("轨道详情", |ui| {
                        let channels = match &state {
                            Connection::Open(format) => {
                                ui.small(format!(
                                    "{} Hz · {:?} · {} 声道",
                                    format.rate, format.sample, format.channels
                                ));
                                let stats = &format.stats;
                                if stats.clock_reference.load(Ordering::Relaxed) {
                                    ui.small("时钟参考输出");
                                }
                                ui.small(format!(
                                    "回调 {} 帧 · 队列 {} 帧",
                                    stats.callback_frames.load(Ordering::Relaxed),
                                    stats.queued.load(Ordering::Relaxed)
                                ));
                                ui.small(format!(
                                    "欠载 {} · 溢出 {} 帧 · 迟到 {} 次",
                                    stats.underflow.load(Ordering::Relaxed),
                                    stats.overflow.load(Ordering::Relaxed),
                                    stats.late_callbacks.load(Ordering::Relaxed)
                                ));
                                if track
                                    .options
                                    .custom_sample_rate
                                    .is_some_and(|requested| requested != format.rate)
                                {
                                    ui.small(format!("已回退至 {} Hz", format.rate));
                                }
                                if track.options.custom_buffer_size.is_some()
                                    && format.buffer_frames.is_none()
                                {
                                    ui.small("设备缓冲已回退至自动");
                                }
                                format.channels
                            }
                            Connection::Offline(error) => {
                                ui.colored_label(Theme::SOLO_AMBER, error);
                                track.info.channels
                            }
                            _ => track.info.channels,
                        };
                        let previous = track.options;
                        ui.horizontal_wrapped(|ui| {
                            if channels > 2 {
                                egui::ComboBox::from_label("声道")
                                    .selected_text(channel_label(
                                        track.options.channel_pair,
                                        channels,
                                    ))
                                    .show_ui(ui, |ui| {
                                        for pair in 0..(channels as usize).div_ceil(2) {
                                            ui.selectable_value(
                                                &mut track.options.channel_pair,
                                                pair,
                                                channel_label(pair, channels),
                                            );
                                        }
                                    });
                            }
                            egui::ComboBox::from_label("设备采样率")
                                .selected_text(
                                    track
                                        .options
                                        .custom_sample_rate
                                        .map_or("自动".into(), |rate| format!("{rate} Hz")),
                                )
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut track.options.custom_sample_rate,
                                        None,
                                        "自动",
                                    );
                                    for &rate in &track.info.supported_sample_rates {
                                        ui.selectable_value(
                                            &mut track.options.custom_sample_rate,
                                            Some(rate),
                                            format!("{rate} Hz"),
                                        );
                                    }
                                });
                            egui::ComboBox::from_label("设备缓冲")
                                .selected_text(
                                    track
                                        .options
                                        .custom_buffer_size
                                        .map_or("自动".into(), |size| format!("{size} 帧")),
                                )
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut track.options.custom_buffer_size,
                                        None,
                                        "自动",
                                    );
                                    for size in [64, 128, 256, 512, 1024] {
                                        ui.selectable_value(
                                            &mut track.options.custom_buffer_size,
                                            Some(size),
                                            format!("{size} 帧"),
                                        );
                                    }
                                });
                        });
                        reconfigure = previous != track.options;
                        ui.horizontal(|ui| {
                            if !offline
                                && dialog_button(
                                    ui.add(Theme::button("更换设备")),
                                    &mut self.dialog_opener,
                                )
                            {
                                replace = Some(track.key.clone());
                            }
                            if ui.add(Theme::button("移除")).clicked() {
                                remove = Some(index);
                            }
                        });
                    });
                    carries_signal = Jack::passes(input, &settings, any_solo, master_passes);
                    if settings_changed {
                        *track.settings.write() = settings;
                        changed = true;
                    }
                });
                if let Some(patchbay) = patchbay.as_deref_mut() {
                    let enabled = live && has_callback && carries_signal;
                    patchbay.jack(
                        ui.clip_rect(),
                        Jack::new(
                            strip,
                            input,
                            lane,
                            Signal {
                                enabled,
                                flow: self.meters.flow(track.route_meter(), enabled),
                            },
                        ),
                    );
                }
            });
            if reconfigure {
                self.engine.put(track.clone());
                changed = true;
            }
        }
        if let Some(index) = remove {
            let track = self.tracks.remove(index);
            self.engine.remove(&track.key);
            self.undo = Some(Removed::Track(index, track));
            self.message = Some("已移除轨道".into());
            changed = true;
        }
        if let Some(key) = replace {
            self.open(Dialog::Devices(input, Some(key)));
        }
        if changed {
            self.touch();
        }
    }

    fn hide_to_tray(&mut self, ctx: &egui::Context) {
        self.hidden_to_tray = true;
        self.meters.suspend();
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }
    fn effects(&mut self, ui: &mut egui::Ui, mut patchbay: Option<&mut Patchbay>) {
        let count = self.rack.slots.len();
        let mut remove = None;
        let mut swap = None;
        let mut edit = None;
        let mut retry = None;
        let mut changed = false;
        let mut mix_changed = false;
        if let Some(patchbay) = patchbay.as_deref_mut() {
            patchbay.effect_viewport(ui.clip_rect());
        }
        for (index, slot) in self.rack.slots.iter_mut().enumerate() {
            let strip = ui
                .push_id(index, |ui| {
                    card(ui, |ui| {
                        Theme::nameplate(ui, &slot.preset.name);
                        ui.horizontal_wrapped(|ui| {
                            if Theme::toggle(ui, slot.preset.bypassed, "旁路").clicked() {
                                slot.preset.bypassed = !slot.preset.bypassed;
                                slot.update_mix();
                                mix_changed = true;
                            }
                            if slot.has_editor && ui.add(Theme::button("编辑")).clicked() {
                                edit = Some(index);
                            }
                            if ui
                                .add_enabled(index > 0, Theme::button("↑").width(28.0))
                                .on_hover_text("上移")
                                .clicked()
                            {
                                swap = Some((index, index - 1));
                            }
                            if ui
                                .add_enabled(index + 1 < count, Theme::button("↓").width(28.0))
                                .on_hover_text("下移")
                                .clicked()
                            {
                                swap = Some((index, index + 1));
                            }
                            if ui.add(Theme::button("移除")).clicked() {
                                remove = Some(index);
                            }
                        });
                        if let Some(error) = &slot.error {
                            ui.colored_label(Theme::SOLO_AMBER, error);
                            if ui.add(Theme::button("重试载入")).clicked() {
                                retry = Some(index);
                            }
                        } else if Theme::draw_hardware_slider(
                            ui,
                            &mut slot.preset.wet_dry,
                            ui.available_width(),
                            "混合",
                        ) {
                            slot.update_mix();
                            mix_changed = true;
                        }
                    })
                })
                .inner;
            if let Some(patchbay) = patchbay.as_deref_mut() {
                patchbay.effect_card(strip);
            }
        }
        if let Some(index) = retry {
            match self.rack.retry(index) {
                Ok(()) => changed = true,
                Err(error) => self.message = Some(error),
            }
        }
        if let Some(index) = edit {
            self.rack.open_editor(index);
            self.editor_was_open = true;
        }
        if let Some((first, second)) = swap {
            self.rack.slots.swap(first, second);
            changed = true;
        }
        if let Some(index) = remove {
            let mut slot = self.rack.slots.remove(index);
            slot.editor.take();
            self.undo = Some(Removed::Effect(index, slot));
            self.message = Some("已移除效果器".into());
            changed = true;
        }
        if changed {
            self.publish_chain();
        }
        if changed || mix_changed {
            self.touch();
        }
    }
}

impl eframe::App for LineInApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.events();
        let available_tray = self.tray.as_ref().is_some_and(SystemTray::available);
        if ctx.input(|input| input.viewport().close_requested())
            && available_tray
            && self.config.minimize_to_tray
            && !self.quitting
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide_to_tray(ctx);
        }
        while let Some(action) = self.tray.as_ref().and_then(SystemTray::next_action) {
            match action {
                TrayAction::ToggleMute => {
                    self.toggle_mute();
                    self.queue_save();
                }
                TrayAction::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    if let Some(tray) = &self.tray {
                        tray.wake_hidden();
                    }
                }
                TrayAction::ShowWindow => {
                    self.hidden_to_tray = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
            }
        }
        let minimized = ctx.input(|input| input.viewport().minimized.unwrap_or(false));
        let drawing = !self.hidden_to_tray && !minimized;
        if let Some(frame_log) = &mut self.frame_log {
            frame_log.update(ctx, frame, minimized, drawing, self.engine.requested());
        }
        if drawing {
            self.draw(ctx);
            if self.engine.requested() {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        } else {
            self.meters.suspend();
        }
        let muted = self.engine.master_settings().read().mute;
        if self.last_muted != Some(muted) {
            if let Some(tray) = &self.tray {
                tray.set_muted(muted);
            }
            self.last_muted = Some(muted);
        }
        if self.editor_was_open {
            ctx.request_repaint_after(Duration::from_millis(160));
        }
        if let Some(time) = self.dirty {
            ctx.request_repaint_after(Duration::from_millis(560).saturating_sub(time.elapsed()));
        }
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.meters.suspend();
        self.engine.stop();
        if self.dirty.is_some() || self.rack.slots.iter().any(|slot| slot.plugin.is_some()) {
            self.queue_save();
        }
        if let Some(worker) = &mut self.background {
            worker.finish();
            for event in worker.events.try_iter() {
                if let Event::Saved(Err(error)) = event {
                    log::error!("保存配置失败 · {error}");
                }
            }
        }
    }
}

fn dialog_button(response: egui::Response, opener: &mut Option<egui::Id>) -> bool {
    if *opener == Some(response.id) && response.enabled() && response.interact_rect.is_positive() {
        response.request_focus();
        *opener = None;
    }
    if response.clicked() {
        *opener = Some(response.id);
        return true;
    }
    false
}

fn card(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) -> egui::Rect {
    let rect = Theme::channel_strip(ui, content);
    ui.add_space(6.0);
    rect
}
fn channel_label(pair: usize, channels: u16) -> String {
    if pair >= usize::from(channels).div_ceil(2) {
        return "超出声道范围".into();
    }
    let left = pair * 2 + 1;
    format!("{left} / {}", (left + 1).min(channels as usize))
}
fn gain_control(ui: &mut egui::Ui, gain: f32, width: f32) -> Option<f32> {
    let mut value = if gain > 0.0 {
        20.0 * gain.log10()
    } else {
        f32::NEG_INFINITY
    };
    Theme::draw_hardware_fader(ui, &mut value, width).then(|| 10.0_f32.powf(value / 20.0))
}
