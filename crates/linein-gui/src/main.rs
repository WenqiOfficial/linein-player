#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod theme;
mod tray;

use app::LineInApp;
use eframe::egui::ViewportBuilder;

fn main() -> eframe::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("LineIn Player - 极轻量音频路由与 VST 宿主")
            .with_inner_size([1080.0, 680.0])
            .with_min_inner_size([840.0, 520.0])
            .with_decorations(true)
            .with_transparent(false),
        ..Default::default()
    };

    eframe::run_native(
        "LineIn Player",
        options,
        Box::new(|cc| Ok(Box::new(LineInApp::new(cc)))),
    )
}
