use crate::{
    meter_display::{db_position, FLOOR_DB, SEGMENTS, STEP_DB},
    meter_refresh::MeterRefresh,
    readout::{self, Parameter},
    system_font::chinese_font,
};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2};
use linein_core::meter::LevelMeter;
use std::sync::Arc;

pub struct AudioTheme;

enum ButtonKind {
    Action,
    List,
    Choice(bool),
    Lamp(Color32, bool),
}

pub struct PanelButton {
    text: egui::WidgetText,
    kind: ButtonKind,
    width: Option<f32>,
}

impl PanelButton {
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn list_row(mut self) -> Self {
        self.kind = ButtonKind::List;
        self
    }
}

impl egui::Widget for PanelButton {
    fn ui(self, ui: &mut Ui) -> egui::Response {
        let row = matches!(self.kind, ButtonKind::List);
        let padding = match self.kind {
            ButtonKind::Lamp(..) => 28.0,
            ButtonKind::Choice(_) => 12.0,
            ButtonKind::Action if self.width.is_some_and(|width| width <= 32.0) => 6.0,
            _ => 2.0 * ui.spacing().button_padding.x,
        };
        let width = if row {
            Some(ui.available_width())
        } else {
            self.width
        };
        let truncate = width.is_some() && !matches!(self.kind, ButtonKind::Lamp(..));
        let galley = self.text.into_galley(
            ui,
            Some(if truncate {
                egui::TextWrapMode::Truncate
            } else {
                egui::TextWrapMode::Extend
            }),
            (width.unwrap_or(f32::INFINITY) - padding).max(1.0),
            egui::TextStyle::Button,
        );
        let width = match width {
            Some(width) if truncate => width,
            _ => width.unwrap_or(28.0).max(galley.size().x + padding),
        };
        let size = egui::vec2(width, if row { 32.0 } else { 28.0 });
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let enabled = ui.is_enabled();
        response.widget_info(|| match self.kind {
            ButtonKind::Lamp(_, active) => egui::WidgetInfo::selected(
                egui::WidgetType::Checkbox,
                enabled,
                active,
                galley.text(),
            ),
            ButtonKind::Choice(selected) => egui::WidgetInfo::selected(
                egui::WidgetType::RadioButton,
                enabled,
                selected,
                galley.text(),
            ),
            _ => egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, galley.text()),
        });
        if ui.is_rect_visible(rect) {
            let selected = matches!(self.kind, ButtonKind::Choice(true));
            let pressed = selected
                || matches!(self.kind, ButtonKind::Lamp(_, true))
                || response.is_pointer_button_down_on();
            AudioTheme::button_face(ui.painter(), rect, &response, pressed);
            let mut center = rect.center();
            if pressed {
                center.y += 1.0;
            }
            if let ButtonKind::Lamp(color, active) = self.kind {
                AudioTheme::lamp(
                    ui.painter(),
                    egui::pos2(rect.left() + 11.0, center.y),
                    4.5,
                    color,
                    active,
                );
                center.x += 7.0;
            }
            let mut origin = center - galley.size() * 0.5;
            if row {
                origin.x = rect.left() + ui.spacing().button_padding.x;
            }
            if selected {
                ui.painter().galley_with_override_text_color(
                    origin,
                    galley,
                    AudioTheme::SOLO_AMBER,
                );
            } else {
                ui.painter()
                    .galley(origin, galley, AudioTheme::TEXT_PRIMARY);
            }
        }
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    }
}

impl AudioTheme {
    pub const BG_APP: Color32 = Color32::from_rgb(27, 32, 39);
    pub const PANEL_BG: Color32 = Color32::from_rgb(43, 50, 61);
    const CARD_BG: Color32 = Color32::from_rgb(69, 77, 88);
    const CARD_HOVER: Color32 = Color32::from_rgb(89, 101, 114);
    const CARD_INNER: Color32 = Color32::from_rgb(33, 40, 49);
    const BORDER_COLOR: Color32 = Color32::from_rgb(69, 82, 97);
    const BORDER_LIGHT: Color32 = Color32::from_rgb(119, 134, 147);
    pub const SIGNAL_GREEN: Color32 = Color32::from_rgb(156, 214, 108);
    pub const METER_YELLOW: Color32 = Color32::from_rgb(235, 184, 78);
    pub const CLIP_RED: Color32 = Color32::from_rgb(255, 143, 111);
    pub const SOLO_AMBER: Color32 = Color32::from_rgb(248, 206, 127);
    pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(246, 243, 232);
    pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(220, 224, 226);
    pub const TEXT_MUTED: Color32 = Color32::from_rgb(200, 211, 219);
    pub const READOUT_INK: Color32 = Color32::from_rgb(196, 233, 169);
    const TRACK_TRENCH: Color32 = Color32::from_rgb(20, 25, 31);
    const DISPLAY_GLASS: Color32 = Color32::from_rgb(19, 26, 25);
    const DARK_EDGE: Color32 = Color32::from_rgb(14, 19, 26);
    const PLATE_HIGHLIGHT: Color32 = Color32::from_rgb(77, 89, 102);
    const PLATE_SHADOW: Color32 = Color32::from_rgb(52, 60, 72);
    const CAP: Color32 = Color32::from_rgb(169, 178, 183);

    pub fn apply(ctx: &egui::Context) {
        let mut fonts = egui::FontDefinitions::default();
        if let Some(font_bytes) = chinese_font() {
            fonts.font_data.insert(
                "chinese_font".to_owned(),
                egui::FontData::from_static(font_bytes),
            );
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "chinese_font".to_owned());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .push("chinese_font".to_owned());
        }
        ctx.set_fonts(fonts);

        let mut style = (*ctx.style()).clone();
        style
            .text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(14.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, FontId::proportional(14.0));
        style
            .text_styles
            .insert(egui::TextStyle::Small, FontId::proportional(12.0));
        style
            .text_styles
            .insert(egui::TextStyle::Heading, FontId::proportional(21.0));
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(9.0, 4.0);
        style.spacing.menu_margin = egui::Margin::same(6.0);
        style.spacing.interact_size.y = 28.0;
        style.visuals = egui::Visuals::dark();
        style.visuals.override_text_color = Some(Self::TEXT_PRIMARY);
        style.visuals.panel_fill = Self::BG_APP;
        style.visuals.window_fill = Self::PANEL_BG;
        style.visuals.window_stroke = Stroke::new(1.0_f32, Self::BORDER_LIGHT);
        style.visuals.window_rounding = 3.0.into();
        style.visuals.menu_rounding = 3.0.into();
        style.visuals.extreme_bg_color = Self::DISPLAY_GLASS;
        style.visuals.widgets.noninteractive.bg_fill = Self::CARD_INNER;
        style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, Self::BORDER_COLOR);
        style.visuals.widgets.noninteractive.rounding = 2.0.into();
        style.visuals.widgets.inactive.bg_fill = Self::CARD_BG;
        style.visuals.widgets.inactive.weak_bg_fill = Self::CARD_BG;
        style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Self::BORDER_LIGHT);
        style.visuals.widgets.inactive.rounding = 2.0.into();
        style.visuals.widgets.hovered.bg_fill = Self::CARD_HOVER;
        style.visuals.widgets.hovered.weak_bg_fill = Self::CARD_HOVER;
        style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Self::BORDER_LIGHT);
        style.visuals.widgets.hovered.rounding = 2.0.into();
        style.visuals.widgets.active.bg_fill = Self::CARD_INNER;
        style.visuals.widgets.active.weak_bg_fill = Self::CARD_INNER;
        style.visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, Self::SIGNAL_GREEN);
        style.visuals.widgets.active.rounding = 2.0.into();
        style.visuals.selection.bg_fill = Self::TRACK_TRENCH;
        style.visuals.selection.stroke = Stroke::new(1.0_f32, Self::SOLO_AMBER);
        ctx.set_style(style);
    }

    pub fn panel() -> egui::Frame {
        egui::Frame::none()
            .fill(Self::PANEL_BG)
            .stroke(Stroke::new(1.0_f32, Self::BORDER_COLOR))
            .rounding(3.0)
            .inner_margin(8.0)
    }

    pub fn faceplate(margin: f32) -> egui::Frame {
        egui::Frame::none()
            .fill(Self::PANEL_BG)
            .stroke(Stroke::new(1.0_f32, Self::BORDER_LIGHT))
            .inner_margin(margin)
    }

    pub fn channel_strip(ui: &mut Ui, content: impl FnOnce(&mut Ui)) -> Rect {
        let strip = egui::Frame::none()
            .fill(Self::CARD_BG)
            .stroke(Stroke::new(1.0_f32, Self::DARK_EDGE))
            .rounding(3.0)
            .inner_margin(8.0)
            .show(ui, |ui| {
                let surface = ui.painter().add(egui::Shape::Noop);
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                content(ui);
                surface
            });
        let response = strip.response;
        let surface_rect = response.rect.shrink(3.0);
        let mut sheen = egui::Mesh::default();
        sheen.colored_vertex(surface_rect.left_top(), Self::PLATE_HIGHLIGHT);
        sheen.colored_vertex(surface_rect.right_top(), Self::PLATE_HIGHLIGHT);
        sheen.colored_vertex(surface_rect.left_bottom(), Self::PLATE_SHADOW);
        sheen.colored_vertex(surface_rect.right_bottom(), Self::PLATE_SHADOW);
        sheen.add_triangle(0, 1, 2);
        sheen.add_triangle(2, 1, 3);
        ui.painter().set(strip.inner, egui::Shape::mesh(sheen));
        let top = response.rect.min.y + 1.5;
        ui.painter().hline(
            response.rect.min.x + 5.0..=response.rect.max.x - 5.0,
            top,
            Stroke::new(1.0_f32, Self::BORDER_LIGHT),
        );
        let bottom = response.rect.max.y - 0.5;
        ui.painter().hline(
            response.rect.min.x + 4.0..=response.rect.max.x - 4.0,
            bottom,
            Stroke::new(2.0_f32, Self::DARK_EDGE),
        );
        response.rect
    }

    pub fn nameplate(ui: &mut Ui, name: &str) {
        egui::Frame::none()
            .fill(Self::CARD_INNER)
            .stroke(Stroke::new(1.0_f32, Self::DARK_EDGE))
            .rounding(2.0)
            .inner_margin(egui::Margin::symmetric(8.0, 4.0))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let fitted = Self::fit_name(ui, name, ui.available_width());
                ui.add(egui::Label::new(RichText::new(fitted).strong()).truncate())
                    .on_hover_text(name);
            });
    }

    pub fn indicator(ui: &mut Ui, label: &str, color: Color32, active: bool) {
        let (lamp, _) = ui.allocate_exact_size(egui::vec2(10.0, 12.0), Sense::hover());
        Self::lamp(ui.painter(), lamp.center(), 4.5, color, active);
        ui.label(RichText::new(label).size(12.0).color(Self::TEXT_MUTED));
    }

    fn lamp(painter: &egui::Painter, center: Pos2, radius: f32, color: Color32, active: bool) {
        painter.circle_filled(center, radius, Self::DARK_EDGE);
        painter.circle_filled(
            center,
            radius - 1.0,
            if active {
                color
            } else {
                color.gamma_multiply(0.3)
            },
        );
        painter.circle_filled(
            center - egui::vec2(0.6, 0.8),
            1.0,
            if active {
                Self::TEXT_PRIMARY
            } else {
                Self::BORDER_LIGHT
            },
        );
    }

    pub fn readout_well(ui: &Ui, rect: Rect, active: bool) {
        ui.painter().rect_filled(rect, 2.0, Self::DISPLAY_GLASS);
        ui.painter().rect_stroke(
            rect,
            2.0,
            Stroke::new(
                1.0_f32,
                if active {
                    Self::SOLO_AMBER
                } else {
                    Self::BORDER_LIGHT
                },
            ),
        );
        ui.painter().hline(
            rect.shrink(2.0).x_range(),
            rect.min.y + 1.5,
            Stroke::new(1.0_f32, Self::DARK_EDGE),
        );
    }

    pub fn status_display(ui: &mut Ui, label: &str, value: &str) {
        egui::Frame::none()
            .fill(Self::DISPLAY_GLASS)
            .stroke(Stroke::new(1.0_f32, Self::BORDER_LIGHT))
            .inner_margin(egui::Margin::symmetric(10.0, 2.0))
            .rounding(2.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(label).color(Self::TEXT_MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(value).monospace().color(Self::READOUT_INK));
                    });
                });
            });
    }

    pub fn groove(ui: &mut Ui) {
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 2.0), Sense::hover());
        ui.painter().hline(
            rect.x_range(),
            rect.top(),
            Stroke::new(1.0_f32, Self::CARD_INNER),
        );
        ui.painter().hline(
            rect.x_range(),
            rect.top() + 1.0,
            Stroke::new(1.0_f32, Self::CARD_HOVER),
        );
    }

    pub fn fit_name(ui: &Ui, name: &str, width: f32) -> String {
        let font = egui::TextStyle::Body.resolve(ui.style());
        let layout = ui
            .painter()
            .layout_no_wrap(name.into(), font.clone(), Self::TEXT_PRIMARY);
        if layout.size().x <= width {
            return name.into();
        }
        let Some(row) = layout.rows.first() else {
            return name.into();
        };
        let remaining = (width - ui.fonts(|fonts| fonts.glyph_width(&font, '…')) - 2.0).max(0.0);
        let head = row
            .glyphs
            .iter()
            .take_while(|glyph| glyph.max_x() <= remaining * 0.56)
            .count();
        let tail = row
            .glyphs
            .partition_point(|glyph| glyph.pos.x < layout.size().x - remaining * 0.44);
        row.glyphs[..head]
            .iter()
            .map(|glyph| glyph.chr)
            .chain(['…'])
            .chain(row.glyphs[tail..].iter().map(|glyph| glyph.chr))
            .collect()
    }

    pub fn listen_button(ui: &mut Ui, running: bool) -> egui::Response {
        Self::lamp_button(
            ui,
            RichText::new("监听").strong(),
            Self::SIGNAL_GREEN,
            running,
            114.0,
        )
    }

    pub fn draw_hardware_fader(ui: &mut Ui, gain_db: &mut f32, width: f32) -> bool {
        Self::draw_fader(ui, gain_db, width, "音量")
    }

    pub fn toggle(ui: &mut Ui, active: bool, label: &str) -> egui::Response {
        let color = if label.contains("静音") {
            Self::CLIP_RED
        } else {
            Self::SOLO_AMBER
        };
        Self::lamp_button(ui, RichText::new(label).size(12.0), color, active, 58.0)
    }

    pub fn button(text: impl Into<egui::WidgetText>) -> PanelButton {
        PanelButton {
            text: text.into(),
            kind: ButtonKind::Action,
            width: None,
        }
    }

    pub fn choice<Value: PartialEq>(
        ui: &mut Ui,
        current: &mut Value,
        value: Value,
        label: &str,
        width: f32,
    ) -> egui::Response {
        let selected = *current == value;
        let mut response = ui.add(PanelButton {
            kind: ButtonKind::Choice(selected),
            ..Self::button(label).width(width)
        });
        if response.clicked() && !selected {
            *current = value;
            response.mark_changed();
        }
        response
    }

    pub fn lamp_button(
        ui: &mut Ui,
        label: RichText,
        color: Color32,
        active: bool,
        width: f32,
    ) -> egui::Response {
        ui.add(PanelButton {
            kind: ButtonKind::Lamp(color, active),
            ..Self::button(label).width(width)
        })
    }

    fn button_face(painter: &egui::Painter, rect: Rect, response: &egui::Response, pressed: bool) {
        painter.rect_filled(rect, 3.0, Self::DARK_EDGE);
        let face = rect.shrink(1.0);
        let fill = if pressed {
            Self::CARD_INNER
        } else if response.hovered() {
            Self::CARD_HOVER
        } else {
            Self::CARD_BG
        };
        painter.rect_filled(face, 2.0, fill);
        painter.hline(
            face.shrink(2.0).x_range(),
            face.top(),
            Stroke::new(
                1.0_f32,
                if pressed {
                    Self::DARK_EDGE
                } else {
                    Self::BORDER_LIGHT
                },
            ),
        );
        painter.hline(
            face.shrink(2.0).x_range(),
            face.bottom(),
            Stroke::new(
                1.0_f32,
                if pressed {
                    Self::BORDER_LIGHT
                } else {
                    Self::DARK_EDGE
                },
            ),
        );
        if response.has_focus() || (pressed && response.hovered()) {
            painter.hline(
                face.shrink(4.0).x_range(),
                face.bottom() - 1.5,
                Stroke::new(1.0_f32, Self::SOLO_AMBER),
            );
        }
    }

    fn draw_fader(ui: &mut Ui, gain_db: &mut f32, width: f32, label: &str) -> bool {
        let (id, rect) = ui.allocate_space(Vec2::new(width, 38.0));
        let readout = Self::readout_rect(rect, 60.0);
        let response = Self::adjuster(ui, id, rect, readout);
        let start = rect.min.x + 38.0;
        let end = readout.min.x - 12.0;
        let rail_y = rect.center().y + 3.0;
        let mut changed = false;
        if response.double_clicked() {
            *gain_db = 0.0;
            changed = true;
        } else if response.dragged_by(egui::PointerButton::Primary)
            || response.clicked_by(egui::PointerButton::Primary)
        {
            if let Some(pos) = response.interact_pointer_pos() {
                let position = ((pos.x - start) / (end - start).max(1.0)).clamp(0.0, 1.0);
                let value = -48.0 + position * 54.0;
                let value = if position == 0.0 {
                    f32::NEG_INFINITY
                } else if value.abs() < 0.3 {
                    0.0
                } else {
                    (value * 10.0).round() / 10.0
                };
                changed = *gain_db != value;
                *gain_db = value;
            }
        }
        changed |= Self::keyboard_adjust(ui, &response, gain_db, 0.1, -48.0, 6.0);
        let painter = ui.painter();
        painter.text(
            Pos2::new(rect.min.x, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(12.0),
            Self::TEXT_MUTED,
        );
        let track = Rect::from_center_size(
            Pos2::new((start + end) / 2.0, rail_y),
            Vec2::new(end - start + 10.0, 7.0),
        );
        painter.rect_filled(track, 3.0, Self::BORDER_LIGHT);
        painter.rect_filled(track.shrink(1.0), 2.0, Self::TRACK_TRENCH);
        let position = |db: f32| start + (end - start) * ((db + 48.0) / 54.0).clamp(0.0, 1.0);
        for db in [
            -48.0, -42.0, -36.0, -30.0, -24.0, -18.0, -12.0, -6.0, 0.0, 6.0,
        ] {
            let x = position(db);
            let unity = db == 0.0;
            let ink = if unity {
                Self::METER_YELLOW
            } else {
                Self::TEXT_MUTED
            };
            painter.line_segment(
                [
                    Pos2::new(x, rail_y + 7.0),
                    Pos2::new(x, rail_y + if unity { 13.0 } else { 11.0 }),
                ],
                Stroke::new(if unity { 2.0 } else { 1.0_f32 }, ink),
            );
            if width >= 170.0 && matches!(db, -36.0 | -18.0 | 0.0) {
                painter.text(
                    Pos2::new(x, rect.min.y),
                    Align2::CENTER_TOP,
                    format!("{db:.0}"),
                    FontId::monospace(9.0),
                    ink,
                );
            }
        }
        let cap =
            Rect::from_center_size(Pos2::new(position(*gain_db), rail_y), Vec2::new(19.0, 17.0));
        Self::metal_cap(painter, cap, response.hovered() || response.dragged());
        let response = response.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        response.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), *gain_db as f64, label));
        response.on_hover_text("拖动调节 · 双击回到 0 dB");
        changed | readout::show(ui, readout, Parameter::Gain, gain_db)
    }

    fn readout_rect(rect: Rect, width: f32) -> Rect {
        Rect::from_center_size(
            Pos2::new(rect.max.x - width * 0.5, rect.center().y),
            Vec2::new(width, 24.0),
        )
    }

    fn adjuster(ui: &Ui, id: egui::Id, rect: Rect, readout: Rect) -> egui::Response {
        let control = Rect::from_min_max(rect.min, Pos2::new(readout.min.x - 3.0, rect.max.y));
        ui.interact(control, id, Sense::click_and_drag())
    }

    fn metal_cap(painter: &egui::Painter, cap: Rect, active: bool) {
        painter.rect_filled(cap.translate(egui::vec2(0.0, 2.0)), 3.0, Self::DARK_EDGE);
        let face = if active {
            Self::TEXT_PRIMARY
        } else {
            Self::CAP
        };
        painter.rect_filled(cap, 3.0, face);
        let lip = cap.shrink2(egui::vec2(2.0, 2.0));
        painter.hline(
            lip.x_range(),
            lip.min.y,
            Stroke::new(1.0_f32, Self::TEXT_PRIMARY),
        );
        painter.hline(
            lip.x_range(),
            lip.max.y,
            Stroke::new(2.0_f32, Self::BORDER_LIGHT),
        );
        for offset in [-4.0, 0.0, 4.0] {
            let x = cap.center().x + offset;
            painter.vline(
                x,
                cap.min.y + 5.0..=cap.max.y - 5.0,
                Stroke::new(1.0_f32, Self::CARD_BG),
            );
        }
    }

    pub const PAN_WIDTH: f32 = 76.0;

    pub fn draw_hardware_pan(ui: &mut Ui, pan: &mut f32) -> bool {
        let (id, rect) = ui.allocate_space(Vec2::new(Self::PAN_WIDTH, 85.0));
        let readout = Rect::from_center_size(
            Pos2::new(rect.center().x, rect.max.y - 13.0),
            egui::vec2(50.0, 24.0),
        );
        let center = Pos2::new(rect.center().x, rect.min.y + 36.0);
        let control = Rect::from_center_size(center, egui::vec2(50.0, 44.0));
        let response = ui.interact(control, id, Sense::click_and_drag());
        let mut changed = false;
        if response.double_clicked() {
            changed = *pan != 0.0;
            *pan = 0.0;
        } else if response.dragged_by(egui::PointerButton::Primary) {
            let delta = response.drag_delta();
            let movement = if delta.x.abs() >= delta.y.abs() {
                delta.x
            } else {
                -delta.y
            };
            let next = (*pan + movement * 0.012).clamp(-1.0, 1.0);
            changed = *pan != next;
            *pan = next;
        } else if let Some(pos) = response
            .interact_pointer_pos()
            .filter(|_| response.clicked_by(egui::PointerButton::Primary))
        {
            let offset = pos - center;
            if (17.0..=24.0).contains(&offset.length()) {
                let next = (offset.x.atan2(-offset.y) / 2.25).clamp(-1.0, 1.0);
                let next = if next.abs() < 0.06 { 0.0 } else { next };
                changed = *pan != next;
                *pan = next;
            }
        }
        changed |= Self::keyboard_adjust(ui, &response, pan, 0.01, -1.0, 1.0);
        let painter = ui.painter();
        painter.vline(
            rect.min.x,
            rect.shrink(3.0).y_range(),
            Stroke::new(1.0_f32, Self::DARK_EDGE),
        );
        painter.vline(
            rect.min.x + 1.0,
            rect.shrink(3.0).y_range(),
            Stroke::new(1.0_f32, Self::BORDER_LIGHT),
        );
        painter.text(
            Pos2::new(rect.center().x, rect.min.y),
            Align2::CENTER_TOP,
            "声像",
            FontId::proportional(12.0),
            Self::TEXT_MUTED,
        );
        let direction = |value: f32| egui::vec2((value * 2.25).sin(), -(value * 2.25).cos());
        for tick in [-1.0, -0.5, 0.0, 0.5, 1.0] {
            let mark = direction(tick);
            let color = if tick == 0.0 {
                Self::METER_YELLOW
            } else {
                Self::TEXT_MUTED
            };
            painter.line_segment(
                [center + mark * 19.0, center + mark * 22.0],
                Stroke::new(1.0_f32, color),
            );
        }
        painter.circle_filled(center + egui::vec2(0.0, 2.0), 17.0, Self::DARK_EDGE);
        painter.circle_filled(center, 16.0, Self::BORDER_LIGHT);
        painter.circle_filled(center, 14.5, Self::TRACK_TRENCH);
        for tooth in 0..16 {
            let angle = tooth as f32 * std::f32::consts::TAU / 16.0;
            let rib = egui::vec2(angle.cos(), angle.sin());
            painter.line_segment(
                [center + rib * 12.0, center + rib * 15.0],
                Stroke::new(1.0_f32, Self::BORDER_LIGHT),
            );
        }
        painter.circle_filled(
            center - egui::vec2(0.0, 0.6),
            11.5,
            if response.hovered() || response.dragged() {
                Self::TEXT_SECONDARY
            } else {
                Self::CAP
            },
        );
        let pointer = direction(*pan);
        painter.line_segment(
            [center + pointer * 3.0, center + pointer * 10.0],
            Stroke::new(2.0_f32, Self::DARK_EDGE),
        );
        let response = response.on_hover_cursor(egui::CursorIcon::Grab);
        response.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), *pan as f64, "声像"));
        response.on_hover_text("拖动调节 · 双击居中");
        changed | readout::show(ui, readout, Parameter::Pan, pan)
    }

    pub fn draw_hardware_slider(ui: &mut Ui, value: &mut f32, width: f32, label: &str) -> bool {
        let (id, rect) = ui.allocate_space(Vec2::new(width, 34.0));
        let readout = Self::readout_rect(rect, 52.0);
        let response = Self::adjuster(ui, id, rect, readout);
        let start = rect.min.x + 38.0;
        let end = readout.min.x - 12.0;
        let mut changed = false;
        if response.double_clicked() {
            *value = 1.0;
            changed = true;
        } else if response.dragged_by(egui::PointerButton::Primary)
            || response.clicked_by(egui::PointerButton::Primary)
        {
            if let Some(pos) = response.interact_pointer_pos() {
                let next = ((pos.x - start) / (end - start).max(1.0)).clamp(0.0, 1.0);
                changed = (*value - next).abs() > 0.001;
                *value = next;
            }
        }
        let painter = ui.painter();
        painter.text(
            Pos2::new(rect.min.x, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(12.0),
            Self::TEXT_MUTED,
        );
        changed |= Self::keyboard_adjust(ui, &response, value, 0.01, 0.0, 1.0);
        let track = Rect::from_center_size(
            Pos2::new((start + end) / 2.0, rect.center().y),
            Vec2::new(end - start, 4.0),
        );
        painter.rect_filled(track, 2.0, Self::TRACK_TRENCH);
        painter.rect_filled(
            Rect::from_min_max(
                track.min,
                Pos2::new(start + (end - start) * *value, track.max.y),
            ),
            2.0,
            Self::SIGNAL_GREEN,
        );
        Self::metal_cap(
            painter,
            Rect::from_center_size(
                Pos2::new(start + (end - start) * *value, rect.center().y),
                Vec2::new(16.0, 16.0),
            ),
            response.hovered() || response.dragged(),
        );
        response.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), *value as f64, label));
        response.on_hover_text("拖动调节 · 双击设为 100%");
        changed | readout::show(ui, readout, Parameter::Mix, value)
    }

    pub fn draw_hardware_vu_meter(
        ui: &mut Ui,
        refresh: &MeterRefresh,
        meter: &Arc<LevelMeter>,
        width: f32,
        height: f32,
    ) {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height + 19.0), Sense::hover());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let channels = refresh.view(meter);
        let painter = ui.painter();
        painter.rect_filled(rect, 2.0, Self::BORDER_LIGHT);
        painter.rect_filled(rect.shrink(1.0), 1.0, Self::DISPLAY_GLASS);
        painter.hline(
            rect.min.x + 4.0..=rect.max.x - 4.0,
            rect.min.y + 1.5,
            Stroke::new(1.0_f32, Self::DARK_EDGE),
        );
        let start = rect.min.x + 20.0;
        let end = rect.max.x - 12.0;
        let pitch = (end - start) / SEGMENTS as f32;
        let led_width = (pitch - 1.1).max(0.5);
        let channel_height = (height - 3.0) / 2.0;
        let mut leds = egui::Mesh::default();
        leds.reserve_vertices(SEGMENTS * 2 * 4);
        leds.reserve_triangles(SEGMENTS * 2 * 2);
        for (index, (label, channel)) in ["L", "R"].into_iter().zip(channels).enumerate() {
            let top = rect.min.y + 4.0 + index as f32 * (channel_height + 3.0);
            painter.text(
                Pos2::new(rect.min.x + 10.0, top + channel_height / 2.0),
                Align2::CENTER_CENTER,
                label,
                FontId::monospace(9.0),
                if channel.clipping {
                    Self::CLIP_RED
                } else {
                    Self::TEXT_MUTED
                },
            );
            for segment in 0..SEGMENTS {
                let db = FLOOR_DB + (segment + 1) as f32 * STEP_DB;
                let color = if db > -9.0 {
                    Self::METER_YELLOW
                } else {
                    Self::SIGNAL_GREEN
                };
                let led = Rect::from_min_size(
                    Pos2::new(start + segment as f32 * pitch, top),
                    Vec2::new(led_width, channel_height),
                );
                let color = if channel.peak == Some(segment) {
                    Color32::WHITE
                } else if segment < channel.filled {
                    color
                } else {
                    color.gamma_multiply(0.17)
                };
                leds.add_colored_rect(led, color);
            }
        }
        painter.add(egui::Shape::mesh(leds));
        for (db, label) in [
            (-48.0, "-48"),
            (-36.0, "-36"),
            (-24.0, "-24"),
            (-12.0, "-12"),
            (-6.0, "-6"),
            (0.0, "0"),
        ] {
            let x = start + (end - start) * db_position(db);
            painter.text(
                Pos2::new(x, rect.max.y - 2.0),
                Align2::CENTER_BOTTOM,
                label,
                FontId::monospace(9.0),
                if db == 0.0 {
                    Self::METER_YELLOW
                } else {
                    Self::TEXT_MUTED
                },
            );
        }
        response.on_hover_text("dBFS · 彩条 RMS · 白格保持显示峰值");
    }

    fn keyboard_adjust(
        ui: &Ui,
        response: &egui::Response,
        value: &mut f32,
        step: f32,
        min: f32,
        max: f32,
    ) -> bool {
        if response.clicked() || response.drag_started() {
            response.request_focus();
        }
        if !response.has_focus() {
            return false;
        }
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    ..Default::default()
                },
            )
        });
        ui.painter().rect_stroke(
            response.rect.expand(1.0),
            4.0,
            Stroke::new(1.0_f32, Self::SIGNAL_GREEN),
        );
        let delta = ui.input_mut(|input| {
            let right = input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight);
            let left = input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft);
            i32::from(right) - i32::from(left)
        });
        if delta == 0 {
            return false;
        }
        let next = (value.max(min) + delta as f32 * step).clamp(min, max);
        let changed = *value != next;
        *value = next;
        changed
    }

    pub fn draw_channel_empty_placeholder(ui: &mut Ui, label: &str) -> egui::Response {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 76.0), Sense::click());
        let painter = ui.painter();
        let center = rect.center();
        let border = if response.hovered() || response.has_focus() {
            Self::SIGNAL_GREEN
        } else {
            Self::BORDER_LIGHT
        };
        painter.rect_filled(
            rect,
            2.0,
            if response.hovered() {
                Self::CARD_BG
            } else {
                Self::CARD_INNER
            },
        );
        painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, border));
        for offset in [-1.0, 1.0] {
            let screw = Pos2::new(center.x + (rect.width() * 0.5 - 10.0) * offset, center.y);
            painter.circle_filled(screw, 4.0, Self::DARK_EDGE);
            painter.circle_filled(screw, 3.0, Self::BORDER_LIGHT);
            painter.line_segment(
                [screw - egui::vec2(1.5, 1.5), screw + egui::vec2(1.5, 1.5)],
                Stroke::new(1.0_f32, Self::CARD_INNER),
            );
        }
        painter.text(
            center - Vec2::new(0.0, 11.0),
            Align2::CENTER_CENTER,
            "+",
            FontId::proportional(26.0),
            Self::TEXT_MUTED,
        );
        painter.text(
            center + Vec2::new(0.0, 14.0),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(12.0),
            Self::TEXT_SECONDARY,
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        });
        response
    }
}
