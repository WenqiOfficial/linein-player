use eframe::{egui, glow};
use env_logger::{fmt::WriteStyle, Env, Target};
use std::{
    env,
    fs::OpenOptions,
    io,
    time::{Duration, Instant},
};

pub fn init(enabled: bool) -> io::Result<()> {
    let default_filter = if enabled { "info,eframe=debug" } else { "info" };
    let mut logger =
        env_logger::Builder::from_env(Env::default().default_filter_or(default_filter));
    if !enabled {
        logger.init();
        return Ok(());
    }

    let path = env::current_exe()?.with_file_name("linein-debug.log");
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("无法打开日志文件 {}：{error}", path.display()),
            )
        })?;

    logger
        .target(Target::Pipe(Box::new(file)))
        .write_style(WriteStyle::Never)
        .format_timestamp_millis()
        .filter_module(module_path!(), log::LevelFilter::Debug)
        .init();
    log::info!(
        "LineIn Player {} started, pid={}, platform={}/{}",
        env!("CARGO_PKG_VERSION"),
        std::process::id(),
        env::consts::OS,
        env::consts::ARCH,
    );
    Ok(())
}

pub fn report_open_error(error: &io::Error) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

    let caption: Vec<u16> = "LineIn Player".encode_utf16().chain([0]).collect();
    let message: Vec<u16> = format!("无法启用调试日志。\n{error}")
        .encode_utf16()
        .chain([0])
        .collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            caption.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct WindowState {
    focused: bool,
    minimized: bool,
    drawing: bool,
    listening_requested: bool,
    size_points: egui::Vec2,
    native_scale: Option<f32>,
}

pub struct FrameLog {
    window: Option<WindowState>,
    last_update: Option<Instant>,
    report_started: Instant,
    updates: usize,
    longest_gap: Duration,
    max_cpu_seconds: f32,
}

impl FrameLog {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        use glow::HasContext;

        if let Some(gl) = &cc.gl {
            let (renderer, version) = unsafe {
                (
                    gl.get_parameter_string(glow::RENDERER),
                    gl.get_parameter_string(glow::VERSION),
                )
            };
            log::debug!("OpenGL renderer={renderer:?}, version={version:?}");
        }
        if let Some(state) = &cc.wgpu_render_state {
            let adapter = state.adapter.get_info();
            log::debug!(
                "WGPU backend={:?}, renderer={:?}",
                adapter.backend,
                adapter.name
            );
        }
        Self {
            window: None,
            last_update: None,
            report_started: Instant::now(),
            updates: 0,
            longest_gap: Duration::ZERO,
            max_cpu_seconds: 0.0,
        }
    }

    pub fn update(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        minimized: bool,
        drawing: bool,
        listening_requested: bool,
    ) {
        let (window, focus_events) = ctx.input(|input| {
            let focus_events: Vec<_> = input
                .events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::WindowFocused(focused) => Some(*focused),
                    _ => None,
                })
                .collect();
            let window = WindowState {
                focused: input.viewport().focused.unwrap_or(input.focused),
                minimized,
                drawing,
                listening_requested,
                size_points: input.screen_rect().size(),
                native_scale: input.viewport().native_pixels_per_point,
            };
            (window, focus_events)
        });
        for focused in focus_events {
            log::debug!("Window focus event: focused={focused}");
        }
        if self.window != Some(window) {
            log::debug!("Window state: {window:?}");
            self.window = Some(window);
        }

        let now = Instant::now();
        if let Some(previous) = self.last_update.replace(now) {
            self.longest_gap = self.longest_gap.max(now - previous);
        }
        self.updates += 1;
        if let Some(cpu_seconds) = frame.info().cpu_usage {
            self.max_cpu_seconds = self.max_cpu_seconds.max(cpu_seconds);
        }
        let interval = now - self.report_started;
        if interval >= Duration::from_secs(1) {
            log::debug!(
                "UI updates={}, interval_ms={}, longest_gap_ms={}, max_cpu_ms={:.2}",
                self.updates,
                interval.as_millis(),
                self.longest_gap.as_millis(),
                self.max_cpu_seconds * 1000.0,
            );
            self.report_started = now;
            self.updates = 0;
            self.longest_gap = Duration::ZERO;
            self.max_cpu_seconds = 0.0;
        }
    }
}
