//! Resident tray icon + one global keyboard shortcut.
//!
//! A small Win32 message-only UI thread owns:
//!   * Ctrl + Alt + Shift + C (registered with RegisterHotKey, works from any app)
//!   * the Swatchlight notification-area icon and its right-click menu
//!
//! It sends lightweight commands back to the egui thread and wakes it with
//! `Context::request_repaint`, so the app can otherwise sleep while hidden.

use eframe::egui::Context;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, LoadIconW, LoadImageW,
    PostMessageW, PostQuitMessage, RegisterClassExW, SetForegroundWindow, TrackPopupMenu,
    TranslateMessage, HICON, HMENU, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, MF_SEPARATOR,
    MF_STRING, MSG, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_CLOSE, WM_HOTKEY,
    WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSEXW, WS_OVERLAPPED,
};

pub const HOTKEY_LABEL: &str = "Ctrl+Alt+Shift+C";
const HOTKEY_ID: i32 = 0x5A57;
const TRAY_ID: u32 = 1;
const WM_TRAY: u32 = WM_APP + 7;
pub const SHOW_EXISTING_MSG: u32 = WM_APP + 9;
const CMD_OPEN: usize = 101;
const CMD_MEASURE: usize = 102;
const CMD_QUIT: usize = 103;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResidentCommand {
    Open,
    Measure,
    Quit,
}

#[derive(Clone, Debug)]
pub struct HotkeyInfo {
    pub registered: bool,
    pub tray_added: bool,
    pub detail: String,
}

struct Shared {
    commands: Mutex<VecDeque<ResidentCommand>>,
    ctx: Context,
    info: Mutex<HotkeyInfo>,
    main_hwnd: Mutex<Option<isize>>,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

pub struct Resident {
    shared: Arc<Shared>,
    hwnd_slot: Arc<Mutex<Option<isize>>>,
    thread: Option<JoinHandle<()>>,
}

impl Resident {
    pub fn start(ctx: &Context) -> Self {
        let shared = Arc::new(Shared {
            commands: Mutex::new(VecDeque::new()),
            ctx: ctx.clone(),
            info: Mutex::new(HotkeyInfo {
                registered: false,
                tray_added: false,
                detail: "starting the global shortcut…".into(),
            }),
            main_hwnd: Mutex::new(None),
        });
        let _ = SHARED.set(Arc::clone(&shared));
        let hwnd_slot = Arc::new(Mutex::new(None));
        let shared_t = Arc::clone(&shared);
        let hwnd_t = Arc::clone(&hwnd_slot);
        let thread = thread::Builder::new()
            .name("swatchlight-resident".into())
            .spawn(move || resident_thread(shared_t, hwnd_t))
            .ok();

        // Let the worker register the hotkey and create the tray icon before the
        // first frame, so the UI can report the true shortcut status immediately.
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(1200) {
            if hwnd_slot.lock().ok().is_some_and(|s| s.is_some()) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        Self {
            shared,
            hwnd_slot,
            thread,
        }
    }

    pub fn drain(&self) -> Vec<ResidentCommand> {
        let mut out = Vec::new();
        if let Ok(mut q) = self.shared.commands.lock() {
            while let Some(cmd) = q.pop_front() {
                out.push(cmd);
            }
        }
        out
    }

    pub fn info(&self) -> HotkeyInfo {
        self.shared
            .info
            .lock()
            .map(|i| i.clone())
            .unwrap_or(HotkeyInfo {
                registered: false,
                tray_added: false,
                detail: "global shortcut state unavailable".into(),
            })
    }

    /// Give the helper the exact top-level window it belongs to. This avoids
    /// guessing with FindWindow and makes a hotkey reveal the right instance.
    pub fn set_main_window(&self, raw: isize) {
        if let Ok(mut slot) = self.shared.main_hwnd.lock() {
            *slot = Some(raw);
        }
    }
}

impl Drop for Resident {
    fn drop(&mut self) {
        if let Some(raw) = self.hwnd_slot.lock().ok().and_then(|s| *s) {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut c_void)),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn send(cmd: ResidentCommand) {
    // A hidden winit window may not be scheduled for redraw until it is shown
    // again, so let the helper reveal it directly before waking egui.
    let Some(shared) = SHARED.get() else {
        return;
    };
    if matches!(cmd, ResidentCommand::Open | ResidentCommand::Measure) {
        let raw = shared.main_hwnd.lock().ok().and_then(|v| *v);
        match raw {
            Some(raw) => {
                crate::platform::show_window_handle(raw);
            }
            None => {
                crate::platform::show_main_window();
            }
        }
    }
    if let Ok(mut q) = shared.commands.lock() {
        q.push_back(cmd);
    }
    shared.ctx.request_repaint();
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn set_info(shared: &Shared, registered: bool, tray_added: bool, detail: String) {
    if let Ok(mut info) = shared.info.lock() {
        *info = HotkeyInfo {
            registered,
            tray_added,
            detail,
        };
    }
}

fn resident_thread(shared: Arc<Shared>, hwnd_slot: Arc<Mutex<Option<isize>>>) {
    unsafe {
        let _com = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
        let hinstance =
            HINSTANCE(GetModuleHandleW(None).map(|m| m.0 as isize).unwrap_or(0) as *mut c_void);
        let class_name = wide("SwatchlightResidentWindow");
        let window_name = wide("Swatchlight resident helper");
        let mut wc: WNDCLASSEXW = zeroed();
        wc.cbSize = size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(resident_wndproc);
        wc.hInstance = hinstance;
        wc.lpszClassName = PCWSTR(class_name.as_ptr());
        RegisterClassExW(&wc);

        let hwnd = match CreateWindowExW(
            windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(window_name.as_ptr()),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                set_info(
                    &shared,
                    false,
                    false,
                    format!("could not create the resident window: {e}"),
                );
                return;
            }
        };

        let mods: HOT_KEY_MODIFIERS = MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT;
        let hotkey = RegisterHotKey(Some(hwnd), HOTKEY_ID, mods, b'C' as u32);
        let (registered, detail) = match &hotkey {
            Ok(()) => (true, format!("{HOTKEY_LABEL} is registered")),
            Err(e) => (false, format!("{HOTKEY_LABEL} is already in use ({e})")),
        };

        // The app icon is resource #1 in our embedded .ico; fall back to the
        // stock application icon on a build that had no resource compiler.
        let size = GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_CXSMICON);
        let loaded = LoadImageW(
            None,
            PCWSTR(1 as *const u16),
            IMAGE_ICON,
            if size > 0 { size } else { 16 },
            if size > 0 { size } else { 16 },
            LR_DEFAULTCOLOR,
        )
        .ok()
        .map(|h| HICON(h.0 as *mut c_void));
        let icon = loaded
            .or_else(|| LoadIconW(None, IDI_APPLICATION).ok())
            .unwrap_or_default();

        let mut nid: NOTIFYICONDATAW = zeroed();
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_ID;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = icon;
        let tip = wide("Swatchlight  ·  Ctrl+Alt+Shift+C to measure");
        for (dst, src) in nid.szTip.iter_mut().zip(tip.iter()) {
            *dst = *src;
        }
        let tray_added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
        set_info(
            &shared,
            registered,
            tray_added,
            if registered {
                format!("{HOTKEY_LABEL} is ready from any app")
            } else {
                detail
            },
        );
        if let Ok(mut slot) = hwnd_slot.lock() {
            *slot = Some(hwnd.0 as isize);
        }

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
        let _ = DestroyWindow(hwnd);
        let _ = _com;
    }
}

fn show_tray_menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let open = wide("Open Swatchlight");
        let measure = wide("Measure now\tCtrl+Alt+Shift+C");
        let quit = wide("Quit Swatchlight");
        let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN, PCWSTR(open.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, CMD_MEASURE, PCWSTR(measure.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, PCWSTR(quit.as_ptr()));
        let mut pt = windows::Win32::Foundation::POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        )
        .0 as usize;
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        match chosen {
            CMD_OPEN => send(ResidentCommand::Open),
            CMD_MEASURE => send(ResidentCommand::Measure),
            CMD_QUIT => send(ResidentCommand::Quit),
            _ => {}
        }
    }
}

unsafe extern "system" fn resident_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_HOTKEY if wparam.0 == HOTKEY_ID as usize => {
            send(ResidentCommand::Measure);
            LRESULT(0)
        }
        SHOW_EXISTING_MSG => {
            send(ResidentCommand::Open);
            LRESULT(0)
        }
        WM_TRAY => {
            let event = (lparam.0 as u32) & 0xFFFF;
            if event == WM_LBUTTONUP || event == WM_LBUTTONDBLCLK {
                send(ResidentCommand::Open);
            } else if event == WM_RBUTTONUP {
                show_tray_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[allow(dead_code)]
fn _assert_types(_: Option<HMENU>, _: *mut c_void, _: *mut u8, _: *mut Vec<u8>) {
    let _ = null_mut::<c_void>();
}
