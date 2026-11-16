use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub struct SystemTray {
    _tray: Option<TrayIcon>,
    show_item_id: String,
    mute_item_id: String,
    quit_item_id: String,
    _should_show_window: Arc<AtomicBool>,
    _should_quit: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
}

impl SystemTray {
    pub fn new() -> Self {
        let should_show_window = Arc::new(AtomicBool::new(false));
        let should_quit = Arc::new(AtomicBool::new(false));
        let muted = Arc::new(AtomicBool::new(false));

        let show_item = MenuItem::new("显示主界面 (Show Window)", true, None);
        let mute_item = MenuItem::new("静音全部 (Mute)", true, None);
        let quit_item = MenuItem::new("退出程序 (Exit)", true, None);

        let show_item_id = show_item.id().0.clone();
        let mute_item_id = mute_item.id().0.clone();
        let quit_item_id = quit_item.id().0.clone();

        let menu = Menu::new();
        let _ = menu.append(&show_item);
        let _ = menu.append(&mute_item);
        let _ = menu.append(&quit_item);

        // Generate a 32x32 embedded RGBA icon (audio cyan dot/ring)
        let icon = Self::generate_embedded_icon();

        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("LineIn Player - 极轻量音频路由与 VST 宿主")
            .with_icon(icon)
            .build()
            .ok();

        Self {
            _tray: tray,
            show_item_id,
            mute_item_id,
            quit_item_id,
            _should_show_window: should_show_window,
            _should_quit: should_quit,
            muted,
        }
    }

    /// Check for tray events in the GUI frame update loop
    pub fn update(&self) -> TrayAction {
        if let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click { button: tray_icon::MouseButton::Left, .. } = event {
                return TrayAction::ShowWindow;
            }
        }

        if let Ok(event) = MenuEvent::receiver().try_recv() {
            let id = event.id.0.as_str();
            if id == self.show_item_id {
                return TrayAction::ShowWindow;
            } else if id == self.mute_item_id {
                let m = !self.muted.load(Ordering::Relaxed);
                self.muted.store(m, Ordering::Relaxed);
                return TrayAction::ToggleMute(m);
            } else if id == self.quit_item_id {
                return TrayAction::Quit;
            }
        }

        TrayAction::None
    }

    fn generate_embedded_icon() -> Icon {
        let width = 32;
        let height = 32;
        let mut rgba = vec![0u8; (width * height * 4) as usize];

        // Draw a clean cyan circle with dark center
        for y in 0..height {
            for x in 0..width {
                let dx = x as f32 - 15.5;
                let dy = y as f32 - 15.5;
                let dist = (dx * dx + dy * dy).sqrt();
                let idx = ((y * width + x) * 4) as usize;

                if dist < 14.0 && dist > 5.0 {
                    // Cyan ring
                    rgba[idx] = 0;
                    rgba[idx + 1] = 210;
                    rgba[idx + 2] = 255;
                    rgba[idx + 3] = 255;
                } else if dist <= 5.0 {
                    // Green core
                    rgba[idx] = 0;
                    rgba[idx + 1] = 230;
                    rgba[idx + 2] = 118;
                    rgba[idx + 3] = 255;
                } else {
                    rgba[idx + 3] = 0; // transparent
                }
            }
        }

        Icon::from_rgba(rgba, width, height).unwrap()
    }
}

pub enum TrayAction {
    None,
    ShowWindow,
    ToggleMute(bool),
    Quit,
}
