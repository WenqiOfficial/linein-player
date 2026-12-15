#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod debug_log;
mod inventory;
mod meter_display;
mod meter_refresh;
mod patchbay;
mod readout;
mod system_font;
mod theme;
mod tray;

use app::LineInApp;
use eframe::{egui::ViewportBuilder, Renderer};

#[cfg(windows)]
fn unregister_winit_raw_mouse() {
    use windows_sys::Win32::{
        Devices::HumanInterfaceDevice::{HID_USAGE_GENERIC_MOUSE, HID_USAGE_PAGE_GENERIC},
        UI::Input::{RegisterRawInputDevices, RAWINPUTDEVICE, RIDEV_REMOVE},
    };

    let mouse = RAWINPUTDEVICE {
        usUsagePage: HID_USAGE_PAGE_GENERIC,
        usUsage: HID_USAGE_GENERIC_MOUSE,
        dwFlags: RIDEV_REMOVE,
        hwndTarget: std::ptr::null_mut(),
    };
    let size = std::mem::size_of::<RAWINPUTDEVICE>() as u32;
    if unsafe { RegisterRawInputDevices(&mouse, 1, size) } == 0 {
        let error = std::io::Error::last_os_error();
        log::warn!("取消原始鼠标输入注册失败：{error}");
    }
}

fn main() -> eframe::Result<()> {
    let mut debug = false;
    let mut opengl = false;
    for arg in std::env::args_os().skip(1) {
        debug |= arg == "--debug";
        opengl |= arg == "--opengl";
    }
    if let Err(error) = debug_log::init(debug) {
        debug_log::report_open_error(&error);
        return Err(eframe::Error::AppCreation(error.into()));
    }

    std::panic::set_hook(Box::new(move |info| {
        let msg = format!(
            "LineIn Player {}\nTimestamp: {:?}\n{info}\n{}",
            env!("CARGO_PKG_VERSION"),
            std::time::SystemTime::now(),
            std::backtrace::Backtrace::force_capture()
        );
        eprintln!("{}", msg);
        if debug {
            log::error!("{msg}");
        }
        if let Some(mut path) = dirs::data_dir() {
            path.push("linein-player");
            let _ = std::fs::create_dir_all(&path);
            path.push("crash.log");
            let _ = std::fs::write(&path, &msg);
        }
        let _ = std::fs::write("linein-crash.log", &msg);
    }));

    let result = if opengl {
        run(Renderer::Glow, debug)
    } else {
        run(Renderer::Wgpu, debug)
    };
    if debug {
        match &result {
            Ok(()) => log::info!("LineIn Player exited"),
            Err(error) => log::error!("LineIn Player exited with an error: {error}"),
        }
    }
    result
}

fn dx12_options() -> eframe::egui_wgpu::WgpuConfiguration {
    let defaults = eframe::egui_wgpu::WgpuConfiguration::default();
    let descriptor = defaults.device_descriptor;
    eframe::egui_wgpu::WgpuConfiguration {
        supported_backends: wgpu::Backends::DX12,
        present_mode: wgpu::PresentMode::Fifo,
        device_descriptor: std::sync::Arc::new(move |adapter| wgpu::DeviceDescriptor {
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..descriptor(adapter)
        }),
        ..defaults
    }
}

fn run(renderer: Renderer, debug: bool) -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        renderer,
        wgpu_options: dx12_options(),
        viewport: ViewportBuilder::default()
            .with_title("LineIn Player")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([420.0, 340.0])
            .with_decorations(true)
            .with_transparent(false),
        ..Default::default()
    };

    let mut started = false;
    let result = eframe::run_native(
        "LineIn Player",
        options,
        Box::new(|cc| {
            started = true;
            #[cfg(windows)]
            unregister_winit_raw_mouse();
            Ok(Box::new(LineInApp::new(cc, debug)))
        }),
    );
    match result {
        Err(eframe::Error::Wgpu(error)) if renderer == Renderer::Wgpu && !started => {
            log::warn!("Direct3D 12 初始化失败，改用 OpenGL：{error}");
            run(Renderer::Glow, debug)
        }
        other => other,
    }
}
