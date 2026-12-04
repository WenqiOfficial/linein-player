use crate::rack::SharedPlugin;
use std::{ptr, sync::Once};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{GetStockObject, BLACK_BRUSH},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow},
        WindowsAndMessaging::*,
    },
};

struct WindowState {
    plugin: SharedPlugin,
    hwnd: HWND,
}
pub struct NativeEditorWindow {
    state: Box<WindowState>,
}

impl NativeEditorWindow {
    pub fn open(plugin: SharedPlugin) -> Self {
        let mut state = Box::new(WindowState {
            plugin,
            hwnd: ptr::null_mut(),
        });
        let (name, rect) = {
            let instance = state.plugin.lock();
            (instance.name(), instance.get_editor_rect())
        };
        let title: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let class: Vec<u16> = "LineInEffectEditor".encode_utf16().chain([0]).collect();
        unsafe {
            let module = GetModuleHandleW(ptr::null());
            static REGISTER: Once = Once::new();
            REGISTER.call_once(|| {
                let mut descriptor: WNDCLASSW = std::mem::zeroed();
                descriptor.hInstance = module;
                descriptor.lpszClassName = class.as_ptr();
                descriptor.lpfnWndProc = Some(window_proc);
                descriptor.hbrBackground = GetStockObject(BLACK_BRUSH) as _;
                descriptor.hCursor = LoadCursorW(ptr::null_mut(), IDC_ARROW);
                RegisterClassW(&descriptor);
            });
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                640,
                480,
                ptr::null_mut(),
                ptr::null_mut(),
                module,
                ptr::null(),
            );
            if !hwnd.is_null() {
                state.hwnd = hwnd;
                SetWindowLongPtrW(
                    hwnd,
                    GWLP_USERDATA,
                    (&mut *state as *mut WindowState) as isize,
                );
                let dpi = GetDpiForWindow(hwnd).max(96);
                let mut instance = state.plugin.lock();
                let opened = instance.open_editor(hwnd as isize);
                if opened {
                    instance.editor_scale(dpi as f32 / 96.0);
                }
                let size = instance.get_editor_rect().or(rect);
                drop(instance);
                if opened {
                    if let Some(size) = size {
                        resize_client(hwnd, size.width(), size.height());
                    }
                    SetTimer(hwnd, 1, 40, None);
                    ShowWindow(hwnd, SW_SHOW);
                } else {
                    DestroyWindow(hwnd);
                }
            }
        }
        Self { state }
    }
    pub fn is_open(&self) -> bool {
        !self.state.hwnd.is_null()
    }
    pub fn close_and_wait(&mut self) {
        if self.is_open() {
            unsafe {
                SendMessageW(self.state.hwnd, WM_CLOSE, 0, 0);
            }
        }
    }
}

pub(crate) unsafe fn resize_client(hwnd: HWND, width: i32, height: i32) {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: width.clamp(1, 16384),
        bottom: height.clamp(1, 16384),
    };
    AdjustWindowRectExForDpi(
        &mut rect,
        GetWindowLongPtrW(hwnd, GWL_STYLE) as u32,
        0,
        0,
        GetDpiForWindow(hwnd).max(96),
    );
    SetWindowPos(
        hwnd,
        ptr::null_mut(),
        0,
        0,
        rect.right - rect.left,
        rect.bottom - rect.top,
        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
    );
}

impl Drop for NativeEditorWindow {
    fn drop(&mut self) {
        self.close_and_wait();
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowState;
    if !state.is_null() {
        match message {
            WM_CLOSE => {
                KillTimer(hwnd, 1);
                (*state).plugin.lock().close_editor();
                DestroyWindow(hwnd);
                return 0;
            }
            WM_NCDESTROY => {
                (*state).hwnd = ptr::null_mut();
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            WM_TIMER if wparam == 1 => {
                if let Some(mut plugin) = (*state).plugin.try_lock() {
                    plugin.editor_idle();
                }
                return 0;
            }
            WM_DPICHANGED if lparam != 0 => {
                let rect = &*(lparam as *const RECT);
                SetWindowPos(
                    hwnd,
                    ptr::null_mut(),
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                PostMessageW(hwnd, WM_APP + 1, wparam, 0);
                return 0;
            }
            value if value == WM_APP + 1 => {
                (*state)
                    .plugin
                    .lock()
                    .editor_scale((wparam & 0xffff) as f32 / 96.0);
                return 0;
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}
