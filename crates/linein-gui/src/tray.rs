use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::mpsc::{self, Receiver};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindowVisible, PostMessageW, WM_PAINT};

pub struct SystemTray {
    _tray: Option<TrayIcon>,
    events: Receiver<TrayAction>,
    mute_item: CheckMenuItem,
    main_window: isize,
    #[cfg(test)]
    pub(crate) commands: [usize; 3],
}

impl SystemTray {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let main_window = cc
            .window_handle()
            .ok()
            .and_then(|handle| match handle.as_raw() {
                RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
                _ => None,
            })
            .unwrap_or(0);
        let show_item = MenuItem::new("显示主窗口", true, None);
        let mute_item = CheckMenuItem::new("总静音", true, false, None);
        let quit_item = MenuItem::new("退出", true, None);

        let show_item_id = show_item.id().0.clone();
        let mute_item_id = mute_item.id().0.clone();
        let quit_item_id = quit_item.id().0.clone();
        #[cfg(test)]
        let commands = [&show_item_id, &mute_item_id, &quit_item_id].map(|id| id.parse().unwrap());

        let menu = Menu::new();
        let _ = menu.append(&show_item);
        let _ = menu.append(&mute_item);
        let _ = menu.append(&quit_item);

        // Generate a 32x32 embedded RGBA icon (audio cyan dot/ring)
        let icon = Self::generate_embedded_icon();

        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("LineIn Player")
            .with_icon(icon)
            .build()
            .ok();

        let (send, events) = mpsc::channel();
        let menu_send = send.clone();
        let wake = cc.egui_ctx.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let action = if event.id.0 == show_item_id {
                TrayAction::ShowWindow
            } else if event.id.0 == mute_item_id {
                TrayAction::ToggleMute
            } else if event.id.0 == quit_item_id {
                TrayAction::Quit
            } else {
                return;
            };
            if menu_send.send(action).is_ok() {
                wake.request_repaint();
                wake_hidden(main_window);
            }
        }));
        let wake = cc.egui_ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: tray_icon::MouseButton::Left,
                    button_state: tray_icon::MouseButtonState::Up,
                    ..
                }
            ) && send.send(TrayAction::ShowWindow).is_ok()
            {
                wake.request_repaint();
                wake_hidden(main_window);
            }
        }));
        Self {
            _tray: tray,
            events,
            mute_item,
            main_window,
            #[cfg(test)]
            commands,
        }
    }

    /// Check for tray events in the GUI frame update loop
    pub fn available(&self) -> bool {
        self._tray.is_some()
    }
    pub fn set_muted(&self, muted: bool) {
        self.mute_item.set_checked(muted);
    }
    pub fn next_action(&self) -> Option<TrayAction> {
        self.events.try_recv().ok()
    }
    pub fn wake_hidden(&self) {
        wake_hidden(self.main_window);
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

fn wake_hidden(main_window: isize) {
    let hwnd = main_window as _;
    if main_window != 0 && unsafe { IsWindowVisible(hwnd) == 0 } {
        unsafe {
            PostMessageW(hwnd, WM_PAINT, 0, 0);
        }
    }
}

pub enum TrayAction {
    ShowWindow,
    ToggleMute,
    Quit,
}
