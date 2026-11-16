use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use parking_lot::Mutex;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageW, PostQuitMessage, RegisterClassExW, ShowWindow, TranslateMessage,
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, MSG, SW_SHOW,
    WNDCLASSEXW, WS_CLIPCHILDREN, WS_OVERLAPPEDWINDOW,
};

use crate::plugin::PluginInstance;

pub struct NativeEditorWindow {
    open: Arc<AtomicBool>,
    thread_handle: Option<JoinHandle<()>>,
}

impl NativeEditorWindow {
    /// Open the plugin editor in a native Win32 window in a dedicated message pump thread
    pub fn open(plugin: Arc<Mutex<Box<dyn PluginInstance>>>) -> Self {
        let (title, width, height) = {
            let p = plugin.lock();
            let name = p.name();
            let rect = p.get_editor_rect();
            let (w, h) = if let Some(r) = rect {
                (r.width().max(320) as i32, r.height().max(240) as i32)
            } else {
                (640, 480)
            };
            (name, w, h)
        };

        let open = Arc::new(AtomicBool::new(true));
        let open_clone = open.clone();
        let title_clone = title.clone();

        let thread_handle = thread::spawn(move || {
            unsafe {
                let h_instance = GetModuleHandleW(std::ptr::null());
                let class_name = to_wide_chars("LineIn_VST_Host_Class");
                let window_title = to_wide_chars(&format!("LineIn Player - {}", title_clone));

                let wnd_class = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(wnd_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: h_instance,
                    hIcon: std::ptr::null_mut(),
                    hCursor: std::ptr::null_mut(),
                    hbrBackground: GetStockObject(BLACK_BRUSH as i32) as _,
                    lpszMenuName: std::ptr::null(),
                    lpszClassName: class_name.as_ptr(),
                    hIconSm: std::ptr::null_mut(),
                };

                RegisterClassExW(&wnd_class);

                let mut rect = RECT {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: height,
                };

                let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
                AdjustWindowRectEx(&mut rect, style, 0, 0);

                let win_w = rect.right - rect.left;
                let win_h = rect.bottom - rect.top;

                let hwnd = CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    window_title.as_ptr(),
                    style,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    win_w,
                    win_h,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    h_instance,
                    std::ptr::null_mut(),
                );

                if hwnd.is_null() {
                    open_clone.store(false, Ordering::SeqCst);
                    return;
                }

                // Attach VST Editor to this HWND
                {
                    let mut p = plugin.lock();
                    p.open_editor(hwnd as isize);
                }

                ShowWindow(hwnd, SW_SHOW);

                // Run message pump
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                // Window closed
                {
                    let mut p = plugin.lock();
                    p.close_editor();
                }

                open_clone.store(false, Ordering::SeqCst);
            }
        });

        Self {
            open,
            thread_handle: Some(thread_handle),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::Relaxed)
    }
}

impl Drop for NativeEditorWindow {
    fn drop(&mut self) {
        // Let background window message thread finish cleanly without blocking UI
        self.thread_handle.take();
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        windows_sys::Win32::UI::WindowsAndMessaging::WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        windows_sys::Win32::UI::WindowsAndMessaging::WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn to_wide_chars(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}
