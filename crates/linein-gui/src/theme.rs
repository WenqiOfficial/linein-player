use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Ui, Vec2};
use linein_core::meter::MeterLevels;

pub struct AudioTheme;

impl AudioTheme {
    pub const BG_DARK: Color32 = Color32::from_rgb(18, 20, 24);
    pub const PANEL_BG: Color32 = Color32::from_rgb(26, 30, 38);
    pub const CARD_BG: Color32 = Color32::from_rgb(32, 38, 48);
    pub const BORDER_COLOR: Color32 = Color32::from_rgb(45, 55, 70);

    pub const ACCENT_CYAN: Color32 = Color32::from_rgb(0, 210, 255);
    pub const SIGNAL_GREEN: Color32 = Color32::from_rgb(0, 230, 118);
    pub const METER_YELLOW: Color32 = Color32::from_rgb(255, 234, 0);
    pub const CLIP_RED: Color32 = Color32::from_rgb(255, 23, 68);
    pub const TEXT_MUTED: Color32 = Color32::from_rgb(140, 150, 165);

    /// Apply dark workstation theme and load Chinese system font
    pub fn apply(ctx: &egui::Context) {
        // Setup font definitions with Microsoft YaHei from Windows font directory
        let mut fonts = egui::FontDefinitions::default();
        if let Ok(font_bytes) = std::fs::read("C:\\Windows\\Fonts\\msyh.ttc")
            .or_else(|_| std::fs::read("C:\\Windows\\Fonts\\msyh.ttf"))
            .or_else(|_| std::fs::read("C:\\Windows\\Fonts\\simsun.ttc"))
        {
            fonts.font_data.insert(
                "chinese_font".to_owned(),
                egui::FontData::from_owned(font_bytes),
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

        let mut visuals = egui::Visuals::dark();
        visuals.override_text_color = Some(Color32::from_rgb(240, 243, 248));
        visuals.panel_fill = Self::BG_DARK;
        visuals.window_fill = Self::PANEL_BG;
        visuals.widgets.noninteractive.bg_fill = Self::PANEL_BG;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, Self::BORDER_COLOR);

        visuals.widgets.inactive.bg_fill = Self::CARD_BG;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Self::BORDER_COLOR);

        visuals.widgets.hovered.bg_fill = Color32::from_rgb(42, 50, 64);
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Self::ACCENT_CYAN);

        visuals.widgets.active.bg_fill = Color32::from_rgb(48, 58, 76);
        visuals.widgets.active.bg_stroke = Stroke::new(1.5_f32, Self::ACCENT_CYAN);

        ctx.set_visuals(visuals);
    }

    /// Draw a horizontal stereo VU meter with dB calibration ticks
    pub fn draw_stereo_vu_meter(ui: &mut Ui, levels: &MeterLevels, width: f32, height: f32) {
        let total_h = height + 10.0; // Space for dB scale ticks
        let (rect, _response) = ui.allocate_exact_size(Vec2::new(width, total_h), egui::Sense::hover());
        let painter = ui.painter();

        let bar_h = (height - 3.0) / 2.0;

        // Meter background container
        painter.rect_filled(
            Rect::from_min_size(rect.min, Vec2::new(width, height)),
            2.0,
            Color32::from_rgb(15, 18, 22),
        );

        // Draw Left channel
        let l_rect = Rect::from_min_size(rect.min, Vec2::new(width, bar_h));
        Self::draw_meter_bar(&painter, l_rect, levels.rms_l, levels.peak_l);

        // Draw Right channel
        let r_rect = Rect::from_min_size(
            Pos2::new(rect.min.x, rect.min.y + bar_h + 3.0),
            Vec2::new(width, bar_h),
        );
        Self::draw_meter_bar(&painter, r_rect, levels.rms_r, levels.peak_r);

        // Draw dB scale ticks (-36, -18, -6, 0 dB)
        let tick_y = rect.min.y + height + 2.0;
        let dbs = [(-36.0, "-36"), (-18.0, "-18"), (-6.0, "-6"), (0.0, "0")];
        for (db, label) in dbs {
            let norm = Self::db_to_normalized(db);
            let tick_x = rect.min.x + width * norm;
            painter.line_segment(
                [Pos2::new(tick_x, rect.min.y + height), Pos2::new(tick_x, rect.min.y + height + 3.0)],
                Stroke::new(1.0_f32, Color32::from_rgb(90, 100, 115)),
            );
            painter.text(
                Pos2::new(tick_x, tick_y + 1.0),
                egui::Align2::CENTER_TOP,
                label,
                egui::FontId::proportional(8.5),
                Color32::from_rgb(120, 130, 145),
            );
        }
    }

    fn draw_meter_bar(painter: &egui::Painter, rect: Rect, rms: f32, peak: f32) {
        painter.rect_filled(rect, 1.0, Color32::from_rgb(22, 26, 32));

        let norm_rms = Self::linear_to_normalized(rms);
        let norm_peak = Self::linear_to_normalized(peak);

        let rms_w = (rect.width() * norm_rms).clamp(0.0, rect.width());
        if rms_w > 0.0 {
            let fill_rect = Rect::from_min_size(rect.min, Vec2::new(rms_w, rect.height()));
            let color = if norm_rms > 0.95 {
                Self::CLIP_RED
            } else if norm_rms > 0.75 {
                Self::METER_YELLOW
            } else {
                Self::SIGNAL_GREEN
            };
            painter.rect_filled(fill_rect, 1.0, color);
        }

        let peak_x = (rect.min.x + rect.width() * norm_peak).clamp(rect.min.x, rect.max.x - 1.0);
        let peak_color = if norm_peak >= 0.98 { Self::CLIP_RED } else { Color32::WHITE };
        painter.line_segment(
            [Pos2::new(peak_x, rect.min.y), Pos2::new(peak_x, rect.max.y)],
            Stroke::new(1.5_f32, peak_color),
        );
    }

    pub fn db_to_normalized(db: f32) -> f32 {
        // Range: -48 dB (0.0) to +3 dB (1.0)
        let norm = (db + 48.0) / 51.0;
        norm.clamp(0.0, 1.0)
    }

    pub fn linear_to_normalized(lin: f32) -> f32 {
        if lin <= 0.0001 {
            return 0.0;
        }
        let db = 20.0 * lin.log10();
        Self::db_to_normalized(db)
    }
}
