//! Small Win32 helpers: DPI awareness, clipboard, monitor capture, and sound.

use eframe::egui::IconData;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::thread::sleep;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    GetLastError, GlobalFree, ERROR_ALREADY_EXISTS, HANDLE, HGLOBAL, HWND,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    GetMonitorInfoW, MonitorFromWindow, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HDC, HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    SRCCOPY,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetCursorPos, SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOW,
};

pub fn become_dpi_aware() {
    // Per-monitor v2 keeps GDI captures in physical pixels on scaled displays.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn load_icon() -> IconData {
    match image::load_from_memory(include_bytes!("../assets/icon.png")) {
        Ok(img) => {
            let rgba = img.to_rgba8();
            let (width, height) = rgba.dimensions();
            IconData {
                rgba: rgba.into_raw(),
                width,
                height,
            }
        }
        Err(_) => IconData {
            rgba: vec![0; 4],
            width: 1,
            height: 1,
        },
    }
}

/// Put Unicode text on the Windows clipboard. Returns a readable error so the
/// UI can tell the user when another process is holding the clipboard open.
pub fn set_clipboard_text(text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * size_of::<u16>();

    for _attempt in 0..6 {
        let opened = unsafe { OpenClipboard(None) };
        if opened.is_err() {
            sleep(Duration::from_millis(18));
            continue;
        }

        let result = (|| -> Result<(), String> {
            unsafe {
                EmptyClipboard().map_err(|e| format!("clipboard is busy ({e})"))?;
                let handle: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes)
                    .map_err(|e| format!("clipboard memory ({e})"))?;
                let ptr = GlobalLock(handle);
                if ptr.is_null() {
                    let _ = GlobalFree(Some(handle));
                    return Err("clipboard memory could not be locked".to_string());
                }
                std::ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, ptr as *mut u8, bytes);
                let _ = GlobalUnlock(handle);
                match SetClipboardData(13, Some(HANDLE(handle.0))) {
                    Ok(_) => Ok(()),
                    Err(e) => {
                        let _ = GlobalFree(Some(handle));
                        Err(format!("clipboard rejected the text ({e})"))
                    }
                }
            }
        })();
        unsafe {
            let _ = CloseClipboard();
        }
        return result;
    }
    Err("clipboard is busy — try copying again".to_string())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn find_main_window() -> Option<HWND> {
    let title = wide("Swatchlight");
    unsafe {
        let hwnd = FindWindowW(PCWSTR::null(), PCWSTR(title.as_ptr())).ok()?;
        if hwnd.0.is_null() {
            None
        } else {
            Some(hwnd)
        }
    }
}

/// Bring Swatchlight back from the tray. A registered global hotkey gives
/// Windows permission to hand us the foreground.
pub fn show_main_window() -> bool {
    let Some(hwnd) = find_main_window() else {
        return false;
    };
    unsafe {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
    true
}

pub fn show_window_handle(raw: isize) -> bool {
    if raw == 0 {
        return false;
    }
    unsafe {
        let hwnd = HWND(raw as *mut c_void);
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
    true
}

/// winit needs to process Minimized(true) first; only then is it safe to hide
/// the native window without its event loop spinning. If a hotkey restored the
/// window during the short delay, IsIconic is false and we leave it visible.
pub fn hide_after_minimize_later(raw: isize, delay_ms: u64) {
    if raw == 0 {
        return;
    }
    std::thread::spawn(move || {
        sleep(Duration::from_millis(delay_ms));
        unsafe {
            let hwnd = HWND(raw as *mut c_void);
            if windows::Win32::UI::WindowsAndMessaging::IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    });
}

pub enum SingleInstance {
    Owner(HANDLE),
    AlreadyRunning,
}

/// A per-session named mutex prevents a second Swatchlight from opening a
/// second camera, competing for the global hotkey, or showing the wrong window.
pub fn acquire_single_instance() -> SingleInstance {
    let name = wide("Local\\Swatchlight.SingleInstance.v1");
    unsafe {
        match CreateMutexW(None, false, PCWSTR(name.as_ptr())) {
            Ok(handle) => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    SingleInstance::AlreadyRunning
                } else {
                    SingleInstance::Owner(handle)
                }
            }
            Err(_) => SingleInstance::Owner(HANDLE::default()),
        }
    }
}

/// Ask whichever instance owns the mutex to reveal itself. The resident helper
/// handles SHOW_EXISTING_MSG; retry briefly in case it is still starting.
pub fn signal_existing_instance() {
    let class = wide("SwatchlightResidentWindow");
    for _ in 0..32 {
        unsafe {
            if let Ok(hwnd) = FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) {
                if !hwnd.0.is_null() {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                        Some(hwnd),
                        crate::hotkey::SHOW_EXISTING_MSG,
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(0),
                    );
                    return;
                }
            }
        }
        sleep(Duration::from_millis(40));
    }
}

pub fn cursor_xy() -> Option<(i32, i32)> {
    let mut p = windows::Win32::Foundation::POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p).ok()? };
    Some((p.x, p.y))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

/// The monitor currently holding the Swatchlight window, in physical pixels.
pub fn monitor_for_window(hwnd: HWND) -> Option<ScreenRect> {
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if monitor.0.is_null() {
            return None;
        }
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let r = info.rcMonitor;
        Some(ScreenRect {
            left: r.left,
            top: r.top,
            width: r.right - r.left,
            height: r.bottom - r.top,
        })
    }
}

pub struct CapturedScreen {
    pub width: usize,
    pub height: usize,
    /// Unmultiplied RGBA, row-major from the top-left.
    pub rgba: Vec<u8>,
}

/// GDI screen capture of one physical-pixel rectangle.
pub fn capture_rect(rect: ScreenRect) -> Result<CapturedScreen, String> {
    let (w, h) = (rect.width, rect.height);
    if w <= 0 || h <= 0 || w > 16_384 || h > 16_384 {
        return Err("the display has an unsupported size".to_string());
    }
    unsafe {
        let screen = GetDC(None);
        if screen.0.is_null() {
            return Err("Windows did not return a display context".to_string());
        }
        let mem = CreateCompatibleDC(Some(screen));
        if mem.0.is_null() {
            ReleaseDC(None, screen);
            return Err("could not prepare the screen capture".to_string());
        }
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        if bitmap.0.is_null() {
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            return Err("could not allocate a screen capture".to_string());
        }

        let old = SelectObject(mem, HGDIOBJ(bitmap.0));
        let copied = BitBlt(
            mem,
            0,
            0,
            w,
            h,
            Some(screen),
            rect.left,
            rect.top,
            SRCCOPY | CAPTUREBLT,
        );

        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut buf = vec![0u8; w as usize * h as usize * 4];
        let lines = if copied.is_ok() {
            GetDIBits(
                mem,
                bitmap,
                0,
                h as u32,
                Some(buf.as_mut_ptr().cast::<c_void>()),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };

        let _ = SelectObject(mem, old);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);

        if !copied.is_ok() || lines == 0 {
            return Err("Windows would not let Swatchlight copy the display".to_string());
        }

        // GDI hands back BGRA with an unused alpha byte. Make it plain RGBA.
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        Ok(CapturedScreen {
            width: w as usize,
            height: h as usize,
            rgba: buf,
        })
    }
}

/// Hide Swatchlight, let the desktop repaint underneath it, capture the monitor,
/// then bring Swatchlight back. Used only by the screen eyedropper, so its
/// frozen picture contains whatever was behind the full-screen app.
pub fn hide_capture_show(hwnd: HWND, rect: ScreenRect) -> Result<CapturedScreen, String> {
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    sleep(Duration::from_millis(170));
    let shot = capture_rect(rect);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
    sleep(Duration::from_millis(40));
    shot
}

#[allow(dead_code)]
fn _keep_types(_: Option<HDC>) {}
