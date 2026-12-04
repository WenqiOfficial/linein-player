#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod inventory;
mod meter_display;
mod meter_refresh;
mod patchbay;
mod readout;
mod system_font;
mod theme;
mod tray;

use app::LineInApp;
use eframe::egui::ViewportBuilder;

fn main() -> eframe::Result<()> {
    std::panic::set_hook(Box::new(|info| {
        let msg = format!(
            "LineIn Player {}\nTimestamp: {:?}\n{info}\n{}",
            env!("CARGO_PKG_VERSION"),
            std::time::SystemTime::now(),
            std::backtrace::Backtrace::force_capture()
        );
        eprintln!("{}", msg);
        if let Some(mut path) = dirs::data_dir() {
            path.push("linein-player");
            let _ = std::fs::create_dir_all(&path);
            path.push("crash.log");
            let _ = std::fs::write(&path, &msg);
        }
        let _ = std::fs::write("linein-crash.log", &msg);
    }));

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("LineIn Player")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([420.0, 340.0])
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
