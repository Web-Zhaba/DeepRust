//! Zero-dependency OS integration for `deeprust-gui`:
//! - Autostart (Windows Task Scheduler `/RL HIGHEST` when elevated or `HKCU\Run`, Linux XDG `.desktop`)
//! - Native Windows system tray (`Shell_NotifyIconW`) on a hidden top-level window for
//!   `WM_POWERBROADCAST`, `WM_WTSSESSION_CHANGE`, and global hotkeys (`Ctrl+Alt+D` / `Ctrl+Alt+M`)
//! - Clipboard UTF-16 copy and OS path opening
//! - Process priority mode (`ABOVE_NORMAL_PRIORITY_CLASS` on Windows, `nice(-5)` on Linux)
//! - Standard UAC relaunch (`ShellExecuteW("runas")`) on Windows

use deeprust_core::config::DisplayMode;

/// Actions sent from the system tray, global hotkeys, or OS power/session notifications.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    Show,
    TogglePower,
    SetMode(DisplayMode),
    CycleMode,
    ToggleAuto,
    SystemSleep,
    SystemWake,
    SessionLock,
    SessionUnlock,
    Quit,
}

/// Localized menu strings shown in the native system tray context menu.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Debug, Clone, Copy)]
pub struct TrayLabels {
    pub open: &'static str,
    pub mode_cpu: &'static str,
    pub mode_gpu: &'static str,
    pub mode_psu: &'static str,
    pub toggle_auto: &'static str,
    pub toggle_power: &'static str,
    pub quit: &'static str,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
impl Default for TrayLabels {
    fn default() -> Self {
        Self {
            open: "Open DeepRust",
            mode_cpu: "Mode: CPU",
            mode_gpu: "Mode: GPU",
            mode_psu: "Mode: PSU",
            toggle_auto: "Toggle AUTO Cycle",
            toggle_power: "Display ON / OFF",
            quit: "Quit",
        }
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{TrayEvent, TrayLabels};
    use deeprust_core::config::DisplayMode;
    use deeprust_core::logger;
    use std::ffi::{c_void, OsString};
    use std::mem;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
    use std::sync::Mutex;
    use std::thread::{self, JoinHandle};
    use winit::event_loop::EventLoopProxy;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const WM_APP: u32 = 0x8000;
    const WM_TRAY: u32 = WM_APP + 1;
    const WM_SET_HOTKEYS: u32 = WM_APP + 2;
    const WM_SHOW_EXISTING: u32 = WM_APP + 3;
    const WM_COMMAND: u32 = 0x0111;
    const WM_DESTROY: u32 = 0x0002;
    const WM_CLOSE: u32 = 0x0010;
    const WM_CANCELMODE: u32 = 0x001F;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_LBUTTONDBLCLK: u32 = 0x0203;
    const WM_RBUTTONUP: u32 = 0x0205;
    const WM_CONTEXTMENU: u32 = 0x007B;
    const WM_POWERBROADCAST: u32 = 0x0218;
    const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
    const WM_HOTKEY: u32 = 0x0312;

    const PBT_APMSUSPEND: usize = 0x0004;
    const PBT_APMRESUMESUSPEND: usize = 0x0007;
    const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;

    const WTS_SESSION_LOCK: usize = 0x7;
    const WTS_SESSION_UNLOCK: usize = 0x8;
    const NOTIFY_FOR_THIS_SESSION: u32 = 0;

    const HOTKEY_ID_POWER: i32 = 1;
    const HOTKEY_ID_MODE: i32 = 2;
    const MOD_ALT: u32 = 0x0001;
    const MOD_CONTROL: u32 = 0x0002;
    const MOD_NOREPEAT: u32 = 0x4000;
    const HOTKEY_MODS: u32 = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
    const VK_D: u32 = 0x44;
    const VK_M: u32 = 0x4D;

    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;
    const SW_SHOWNORMAL: i32 = 1;

    const NIM_ADD: u32 = 0x0000_0000;
    const NIM_DELETE: u32 = 0x0000_0002;
    const NIF_MESSAGE: u32 = 0x0000_0001;
    const NIF_ICON: u32 = 0x0000_0002;
    const NIF_TIP: u32 = 0x0000_0004;

    const MF_STRING: u32 = 0x0000;
    const MF_SEPARATOR: u32 = 0x0800;
    const TPM_RIGHTBUTTON: u32 = 0x0002;
    const TPM_BOTTOMALIGN: u32 = 0x0020;

    const ID_SHOW: usize = 1001;
    const ID_CPU: usize = 1002;
    const ID_GPU: usize = 1003;
    const ID_PSU: usize = 1004;
    const ID_AUTO: usize = 1005;
    const ID_POWER: usize = 1006;
    const ID_QUIT: usize = 1007;

    const WS_OVERLAPPED: u32 = 0;
    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as isize;
    const KEY_READ: u32 = 0x20019;
    const KEY_WRITE: u32 = 0x20006;
    const REG_SZ: u32 = 1;
    const REG_DWORD: u32 = 4;
    const ERROR_CLASS_ALREADY_EXISTS: u32 = 1410;
    const ERROR_ACCESS_DENIED: u32 = 5;
    const ERROR_ALREADY_EXISTS: u32 = 183;
    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_ABANDONED: u32 = 0x0000_0080;
    const MSGFLT_ALLOW: u32 = 1;
    const INSTANCE_MUTEX_NAME: &str = r"Local\DeepRustGuiSingleInstance";
    const TRAY_WND_CLASS: &str = "DeepRustTrayMsgWnd";
    const NORMAL_PRIORITY_CLASS: u32 = 0x0000_0020;
    const ABOVE_NORMAL_PRIORITY_CLASS: u32 = 0x0000_8000;
    const IDI_APPLICATION: usize = 32512;

    static TRAY_PROXY: Mutex<Option<EventLoopProxy<TrayEvent>>> = Mutex::new(None);
    static TRAY_LABELS: Mutex<TrayLabels> = Mutex::new(TrayLabels {
        open: "Open DeepRust",
        mode_cpu: "Mode: CPU",
        mode_gpu: "Mode: GPU",
        mode_psu: "Mode: PSU",
        toggle_auto: "Toggle AUTO Cycle",
        toggle_power: "Display ON / OFF",
        quit: "Quit",
    });
    static TRAY_ALIVE: AtomicBool = AtomicBool::new(false);
    static WM_TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
    static TRAY_ICON: AtomicIsize = AtomicIsize::new(0);

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: isize,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: Point,
    }

    #[repr(C)]
    struct WndClassW {
        style: u32,
        lpfn_wnd_proc: Option<unsafe extern "system" fn(isize, u32, usize, isize) -> isize>,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: isize,
        h_icon: isize,
        h_cursor: isize,
        hbr_background: isize,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
    }

    #[repr(C)]
    struct NotifyIconDataW {
        cb_size: u32,
        h_wnd: isize,
        u_id: u32,
        u_flags: u32,
        u_callback_message: u32,
        h_icon: isize,
        sz_tip: [u16; 128],
        dw_state: u32,
        dw_state_mask: u32,
        sz_info: [u16; 256],
        u_timeout_or_version: u32,
        sz_info_title: [u16; 64],
        dw_info_flags: u32,
        guid_item: [u32; 4],
        h_balloon_icon: isize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> isize;
        fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
        fn GetLastError() -> u32;
        fn GetCurrentProcess() -> isize;
        fn SetPriorityClass(process: isize, class: u32) -> i32;
        fn CloseHandle(handle: isize) -> i32;
        fn CreateMutexW(mutex_attrs: *const c_void, initial_owner: i32, name: *const u16) -> isize;
        fn ReleaseMutex(handle: isize) -> i32;
        fn WaitForSingleObject(handle: isize, milliseconds: u32) -> u32;
        fn GlobalAlloc(flags: u32, bytes: usize) -> isize;
        fn GlobalFree(mem: isize) -> isize;
        fn GlobalLock(mem: isize) -> *mut c_void;
        fn GlobalUnlock(mem: isize) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassW(wc: *const WndClassW) -> u16;
        fn CreateWindowExW(
            ex_style: u32,
            class_name: *const u16,
            window_name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            parent: isize,
            menu: isize,
            instance: isize,
            param: *mut c_void,
        ) -> isize;
        fn DestroyWindow(hwnd: isize) -> i32;
        fn FindWindowW(class_name: *const u16, window_name: *const u16) -> isize;
        fn ChangeWindowMessageFilterEx(
            hwnd: isize,
            message: u32,
            action: u32,
            change_filter_struct: *mut c_void,
        ) -> i32;
        fn DefWindowProcW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn GetMessageW(msg: *mut Msg, hwnd: isize, min: u32, max: u32) -> i32;
        fn TranslateMessage(msg: *const Msg) -> i32;
        fn DispatchMessageW(msg: *const Msg) -> isize;
        fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
        fn PostQuitMessage(code: i32);
        fn RegisterWindowMessageW(string: *const u16) -> u32;
        fn LoadIconW(instance: isize, name: *const u16) -> isize;
        fn CreatePopupMenu() -> isize;
        fn AppendMenuW(menu: isize, flags: u32, id: usize, text: *const u16) -> i32;
        fn DestroyMenu(menu: isize) -> i32;
        fn GetCursorPos(pt: *mut Point) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn TrackPopupMenu(
            menu: isize,
            flags: u32,
            x: i32,
            y: i32,
            reserved: i32,
            hwnd: isize,
            rect: *const c_void,
        ) -> i32;
        fn RegisterHotKey(hwnd: isize, id: i32, fs_modifiers: u32, vk: u32) -> i32;
        fn UnregisterHotKey(hwnd: isize, id: i32) -> i32;
        fn OpenClipboard(hwnd: isize) -> i32;
        fn CloseClipboard() -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(format: u32, mem: isize) -> isize;
    }

    #[link(name = "wtsapi32")]
    extern "system" {
        fn WTSRegisterSessionNotification(hwnd: isize, dw_flags: u32) -> i32;
        fn WTSUnRegisterSessionNotification(hwnd: isize) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(msg: u32, data: *const NotifyIconDataW) -> i32;
        fn ShellExecuteW(
            hwnd: isize,
            op: *const u16,
            file: *const u16,
            params: *const u16,
            dir: *const u16,
            show_cmd: i32,
        ) -> isize;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(process: isize, access: u32, token: *mut isize) -> i32;
        fn GetTokenInformation(
            token: isize,
            class: u32,
            info: *mut c_void,
            len: u32,
            ret_len: *mut u32,
        ) -> i32;
        fn RegOpenKeyExW(
            hkey: isize,
            subkey: *const u16,
            options: u32,
            sam: u32,
            result: *mut isize,
        ) -> i32;
        fn RegQueryValueExW(
            hkey: isize,
            name: *const u16,
            reserved: *mut u32,
            val_type: *mut u32,
            data: *mut u8,
            cb_data: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            hkey: isize,
            name: *const u16,
            reserved: u32,
            val_type: u32,
            data: *const u8,
            cb_data: u32,
        ) -> i32;
        fn RegDeleteValueW(hkey: isize, name: *const u16) -> i32;
        fn RegCloseKey(hkey: isize) -> i32;
    }

    fn wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn send_tray(ev: TrayEvent) {
        if let Ok(guard) = TRAY_PROXY.lock() {
            if let Some(ref proxy) = *guard {
                let _ = proxy.send_event(ev);
            }
        }
    }

    pub fn update_tray_labels(labels: TrayLabels) {
        if let Ok(mut guard) = TRAY_LABELS.lock() {
            *guard = labels;
        }
    }

    unsafe fn register_hotkeys(hwnd: isize) {
        if RegisterHotKey(hwnd, HOTKEY_ID_POWER, HOTKEY_MODS, VK_D) == 0 {
            logger::log_warn(&format!(
                "RegisterHotKey(Ctrl+Alt+D) failed (err={})",
                GetLastError()
            ));
        }
        if RegisterHotKey(hwnd, HOTKEY_ID_MODE, HOTKEY_MODS, VK_M) == 0 {
            logger::log_warn(&format!(
                "RegisterHotKey(Ctrl+Alt+M) failed (err={})",
                GetLastError()
            ));
        }
    }

    unsafe fn build_notify_icon_data(hwnd: isize, hicon: isize) -> NotifyIconDataW {
        let mut nid = mem::zeroed::<NotifyIconDataW>();
        nid.cb_size = mem::size_of::<NotifyIconDataW>() as u32;
        nid.h_wnd = hwnd;
        nid.u_id = 1;
        nid.u_flags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.u_callback_message = WM_TRAY;
        nid.h_icon = hicon;
        let tip = "DeepRust — Digital Display Controller";
        for (dst, ch) in nid.sz_tip.iter_mut().zip(tip.encode_utf16()) {
            *dst = ch;
        }
        nid
    }

    unsafe fn add_tray_icon(hwnd: isize, hicon: isize) -> NotifyIconDataW {
        let nid = build_notify_icon_data(hwnd, hicon);
        if Shell_NotifyIconW(NIM_ADD, &nid) == 0 {
            logger::log_warn(&format!(
                "Shell_NotifyIconW(NIM_ADD) failed (err={})",
                GetLastError()
            ));
        }
        nid
    }

    unsafe fn unregister_hotkeys(hwnd: isize) {
        let _ = UnregisterHotKey(hwnd, HOTKEY_ID_POWER);
        let _ = UnregisterHotKey(hwnd, HOTKEY_ID_MODE);
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: isize,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        match msg {
            WM_TRAY => {
                let ev = (lparam as u32) & 0xFFFF;
                if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK {
                    send_tray(TrayEvent::Show);
                } else if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU {
                    show_context_menu(hwnd);
                }
                0
            }
            WM_COMMAND => {
                match wparam & 0xFFFF {
                    ID_SHOW => send_tray(TrayEvent::Show),
                    ID_CPU => send_tray(TrayEvent::SetMode(DisplayMode::Cpu)),
                    ID_GPU => send_tray(TrayEvent::SetMode(DisplayMode::Gpu)),
                    ID_PSU => send_tray(TrayEvent::SetMode(DisplayMode::Psu)),
                    ID_AUTO => send_tray(TrayEvent::ToggleAuto),
                    ID_POWER => send_tray(TrayEvent::TogglePower),
                    ID_QUIT => send_tray(TrayEvent::Quit),
                    _ => {}
                }
                0
            }
            WM_SET_HOTKEYS => {
                if wparam != 0 {
                    register_hotkeys(hwnd);
                } else {
                    unregister_hotkeys(hwnd);
                }
                0
            }
            WM_SHOW_EXISTING => {
                send_tray(TrayEvent::Show);
                0
            }
            WM_HOTKEY => {
                if wparam == HOTKEY_ID_POWER as usize {
                    send_tray(TrayEvent::TogglePower);
                } else if wparam == HOTKEY_ID_MODE as usize {
                    send_tray(TrayEvent::CycleMode);
                }
                0
            }
            WM_POWERBROADCAST => {
                match wparam {
                    PBT_APMSUSPEND => send_tray(TrayEvent::SystemSleep),
                    PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                        send_tray(TrayEvent::SystemWake)
                    }
                    _ => {}
                }
                1
            }
            WM_WTSSESSION_CHANGE => {
                match wparam {
                    WTS_SESSION_LOCK => send_tray(TrayEvent::SessionLock),
                    WTS_SESSION_UNLOCK => send_tray(TrayEvent::SessionUnlock),
                    _ => {}
                }
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                unregister_hotkeys(hwnd);
                let _ = WTSUnRegisterSessionNotification(hwnd);
                PostQuitMessage(0);
                0
            }
            _ => {
                let taskbar_created = WM_TASKBAR_CREATED.load(Ordering::Relaxed);
                if taskbar_created != 0 && msg == taskbar_created {
                    let hicon = TRAY_ICON.load(Ordering::Relaxed);
                    let _ = add_tray_icon(hwnd, hicon);
                    return 0;
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
    }

    unsafe fn show_context_menu(hwnd: isize) {
        let menu = CreatePopupMenu();
        if menu == 0 {
            return;
        }
        let labels = TRAY_LABELS
            .lock()
            .map(|g| *g)
            .unwrap_or_else(|_| TrayLabels::default());
        let add = |id: usize, label: &str| {
            let w = wide_z(label);
            AppendMenuW(menu, MF_STRING, id, w.as_ptr());
        };
        add(ID_SHOW, labels.open);
        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
        add(ID_CPU, labels.mode_cpu);
        add(ID_GPU, labels.mode_gpu);
        add(ID_PSU, labels.mode_psu);
        add(ID_AUTO, labels.toggle_auto);
        add(ID_POWER, labels.toggle_power);
        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
        add(ID_QUIT, labels.quit);

        let mut pt = Point { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            0,
            hwnd,
            ptr::null(),
        );
        PostMessageW(hwnd, 0, 0, 0);
        DestroyMenu(menu);
    }

    pub struct TrayHandle {
        hwnd: isize,
        join: Option<JoinHandle<()>>,
    }

    impl TrayHandle {
        pub fn start(proxy: EventLoopProxy<TrayEvent>, hotkeys_enabled: bool) -> Option<Self> {
            if TRAY_ALIVE.swap(true, Ordering::SeqCst) {
                return None;
            }
            if let Ok(mut g) = TRAY_PROXY.lock() {
                *g = Some(proxy);
            }
            let (tx, rx) = std::sync::mpsc::channel::<isize>();
            let join = thread::spawn(move || unsafe {
                let hinst = GetModuleHandleW(ptr::null());
                let cls_name = wide_z(TRAY_WND_CLASS);
                let wc = WndClassW {
                    style: 0,
                    lpfn_wnd_proc: Some(tray_wnd_proc),
                    cb_cls_extra: 0,
                    cb_wnd_extra: 0,
                    h_instance: hinst,
                    h_icon: 0,
                    h_cursor: 0,
                    hbr_background: 0,
                    lpsz_menu_name: ptr::null(),
                    lpsz_class_name: cls_name.as_ptr(),
                };
                if RegisterClassW(&wc) == 0 {
                    let err = GetLastError();
                    if err != ERROR_CLASS_ALREADY_EXISTS {
                        logger::log_warn(&format!(
                            "RegisterClassW(DeepRustTrayMsgWnd) failed (err={err})"
                        ));
                    }
                }
                let taskbar_msg = wide_z("TaskbarCreated");
                WM_TASKBAR_CREATED.store(
                    RegisterWindowMessageW(taskbar_msg.as_ptr()),
                    Ordering::Relaxed,
                );
                let title = wide_z("DeepRustTray");
                // Hidden top-level window (parent 0, WS_OVERLAPPED, not WS_VISIBLE) so Windows
                // reliably delivers WM_POWERBROADCAST and WM_WTSSESSION_CHANGE.
                let hwnd = CreateWindowExW(
                    0,
                    cls_name.as_ptr(),
                    title.as_ptr(),
                    WS_OVERLAPPED,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    hinst,
                    ptr::null_mut(),
                );
                if hwnd == 0 {
                    logger::log_warn(&format!(
                        "CreateWindowExW(DeepRustTrayMsgWnd) failed (err={})",
                        GetLastError()
                    ));
                    if let Ok(mut g) = TRAY_PROXY.lock() {
                        *g = None;
                    }
                    let _ = tx.send(0);
                    TRAY_ALIVE.store(false, Ordering::SeqCst);
                    return;
                }

                let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
                let _ = ChangeWindowMessageFilterEx(
                    hwnd,
                    WM_SHOW_EXISTING,
                    MSGFLT_ALLOW,
                    ptr::null_mut(),
                );
                if hotkeys_enabled {
                    register_hotkeys(hwnd);
                }

                // Prefer embedded icon resource #1, fall back to default app icon.
                let mut hicon = LoadIconW(hinst, ptr::without_provenance::<u16>(1));
                if hicon == 0 {
                    hicon = LoadIconW(0, IDI_APPLICATION as *const u16);
                }
                TRAY_ICON.store(hicon, Ordering::Relaxed);

                let nid = add_tray_icon(hwnd, hicon);
                let _ = tx.send(hwnd);

                let mut msg = mem::zeroed::<Msg>();
                while GetMessageW(&mut msg, 0, 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                TRAY_ICON.store(0, Ordering::Relaxed);
                if let Ok(mut g) = TRAY_PROXY.lock() {
                    *g = None;
                }
                TRAY_ALIVE.store(false, Ordering::SeqCst);
            });

            let hwnd = rx.recv().ok().unwrap_or(0);
            if hwnd == 0 {
                let _ = join.join();
                return None;
            }
            Some(Self {
                hwnd,
                join: Some(join),
            })
        }

        pub fn set_hotkeys_enabled(&self, enabled: bool) {
            if self.hwnd != 0 {
                unsafe {
                    PostMessageW(self.hwnd, WM_SET_HOTKEYS, usize::from(enabled), 0);
                }
            }
        }
    }

    impl Drop for TrayHandle {
        fn drop(&mut self) {
            if self.hwnd != 0 {
                unsafe {
                    PostMessageW(self.hwnd, WM_CANCELMODE, 0, 0);
                    PostMessageW(self.hwnd, WM_CLOSE, 0, 0);
                }
            }
            if let Some(j) = self.join.take() {
                let _ = j.join();
            }
        }
    }

    pub fn copy_to_clipboard(text: &str) -> bool {
        let wide = wide_z(text);
        let byte_len = wide.len().saturating_mul(mem::size_of::<u16>());
        unsafe {
            if OpenClipboard(0) == 0 {
                return false;
            }
            if EmptyClipboard() == 0 {
                CloseClipboard();
                return false;
            }
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
            if hmem == 0 {
                CloseClipboard();
                return false;
            }
            let locked = GlobalLock(hmem);
            if locked.is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return false;
            }
            ptr::copy_nonoverlapping(wide.as_ptr(), locked.cast::<u16>(), wide.len());
            GlobalUnlock(hmem);
            if SetClipboardData(CF_UNICODETEXT, hmem) == 0 {
                GlobalFree(hmem);
                CloseClipboard();
                return false;
            }
            // Ownership of `hmem` transfers to Windows on success.
            CloseClipboard();
            true
        }
    }

    pub fn open_path_in_os(path: &Path) -> bool {
        let op = wide_z("open");
        let target = wide_z(&path.to_string_lossy());
        let rc = unsafe {
            ShellExecuteW(
                0,
                op.as_ptr(),
                target.as_ptr(),
                ptr::null(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        rc > 32
    }

    pub fn is_elevated() -> bool {
        unsafe {
            let mut token: isize = 0;
            if OpenProcessToken(GetCurrentProcess(), 0x0008, &mut token) == 0 {
                return false;
            }
            let mut elev = 0u32;
            let mut ret = 0u32;
            let ok = GetTokenInformation(
                token,
                20, // TokenElevation
                (&mut elev as *mut u32).cast(),
                mem::size_of::<u32>() as u32,
                &mut ret,
            );
            CloseHandle(token);
            ok != 0 && elev != 0
        }
    }

    pub struct SingleInstanceGuard(isize);

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    let _ = ReleaseMutex(self.0);
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    pub enum SingleInstance {
        Acquired(SingleInstanceGuard),
        AlreadyRunning,
    }

    fn acquire_named_instance(name: &str, wait_ms: u32) -> SingleInstance {
        let wide = wide_z(name);
        unsafe {
            let handle = CreateMutexW(ptr::null(), 1, wide.as_ptr());
            let err = GetLastError();
            if handle == 0 {
                if err == ERROR_ACCESS_DENIED {
                    return SingleInstance::AlreadyRunning;
                }
                logger::log_warn(&format!(
                    "CreateMutexW({name}) failed (err={err}); continuing without single-instance lock"
                ));
                return SingleInstance::Acquired(SingleInstanceGuard(0));
            }
            if err == ERROR_ALREADY_EXISTS {
                if wait_ms > 0 {
                    let rc = WaitForSingleObject(handle, wait_ms);
                    if rc == WAIT_OBJECT_0 || rc == WAIT_ABANDONED {
                        return SingleInstance::Acquired(SingleInstanceGuard(handle));
                    }
                }
                let _ = CloseHandle(handle);
                return SingleInstance::AlreadyRunning;
            }
            SingleInstance::Acquired(SingleInstanceGuard(handle))
        }
    }

    pub fn acquire_single_instance(wait_ms: u32) -> SingleInstance {
        acquire_named_instance(INSTANCE_MUTEX_NAME, wait_ms)
    }

    pub fn notify_existing_instance() {
        let cls = wide_z(TRAY_WND_CLASS);
        unsafe {
            let hwnd = FindWindowW(cls.as_ptr(), ptr::null());
            if hwnd != 0 {
                let _ = PostMessageW(hwnd, WM_SHOW_EXISTING, 0, 0);
            }
        }
    }

    pub fn start_instance_listener(_proxy: EventLoopProxy<TrayEvent>) {}

    pub fn refresh_autostart_entry() {}

    pub fn apply_priority(fast: bool) {
        unsafe {
            let cls = if fast {
                ABOVE_NORMAL_PRIORITY_CLASS
            } else {
                NORMAL_PRIORITY_CLASS
            };
            let _ = SetPriorityClass(GetCurrentProcess(), cls);
        }
    }

    pub fn relaunch_elevated(args: &str) -> bool {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let op = wide_z("runas");
        let file = wide_z(&exe.to_string_lossy());
        let params = wide_z(args);
        let p_ptr = if args.is_empty() {
            ptr::null()
        } else {
            params.as_ptr()
        };
        let rc = unsafe {
            ShellExecuteW(
                0,
                op.as_ptr(),
                file.as_ptr(),
                p_ptr,
                ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        rc > 32
    }

    pub fn launch_migrate_pawnio_elevated() -> bool {
        relaunch_elevated("--migrate-pawnio")
    }

    fn powershell_path() -> Option<PathBuf> {
        let mut buf = [0u16; 260];
        let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
        if len == 0 {
            return None;
        }
        let dir = if (len as usize) < buf.len() {
            PathBuf::from(OsString::from_wide(&buf[..len as usize]))
        } else {
            let mut dyn_buf = vec![0u16; len as usize];
            let len2 = unsafe { GetSystemDirectoryW(dyn_buf.as_mut_ptr(), dyn_buf.len() as u32) };
            if len2 == 0 || (len2 as usize) >= dyn_buf.len() {
                return None;
            }
            PathBuf::from(OsString::from_wide(&dyn_buf[..len2 as usize]))
        };
        if !dir.is_absolute() {
            return None;
        }
        let ps = dir
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        ps.is_file().then_some(ps)
    }

    /// Launch an elevated PowerShell window to install PawnIO (via `winget`) and/or download
    /// official signed modules (`AMDFamily17.bin`, `IntelMSR.bin`, `LpcIO.bin`) into
    /// `%ProgramFiles%\PawnIO\modules`. Uses a static script with zero interpolated input.
    pub fn install_pawnio_elevated(install_driver: bool) -> bool {
        let Some(ps_exe) = powershell_path() else {
            return open_path_in_os(Path::new("https://pawnio.eu"));
        };
        let driver_step = if install_driver {
            "if(!(Test-Path (Join-Path $pd 'PawnIOLib.dll'))){$w=Get-Command winget -ErrorAction SilentlyContinue;if($w){Write-Host 'Installing PawnIO via winget...';winget install --id namazso.PawnIO --exact --source winget --accept-package-agreements --accept-source-agreements}else{Start-Process 'https://pawnio.eu';Write-Host 'winget not found. Opened https://pawnio.eu';Read-Host 'Press Enter to close';exit 0}};"
        } else {
            ""
        };
        let script = format!(
            "try{{$ErrorActionPreference='Stop';$pd=Join-Path $env:ProgramFiles 'PawnIO';$md=Join-Path $pd 'modules';{driver_step}if(!(Test-Path (Join-Path $pd 'PawnIOLib.dll'))){{Write-Host 'PawnIO driver is not installed yet.';Start-Process 'https://pawnio.eu';Read-Host 'Press Enter to close';exit 1}};Write-Host 'Downloading signed PawnIO modules...';[Net.ServicePointManager]::SecurityProtocol=[Net.SecurityProtocolType]::Tls12;$rel=Invoke-RestMethod -Uri 'https://api.github.com/repos/namazso/PawnIO.Modules/releases/latest' -Headers @{{'User-Agent'='DeepRust'}};$asset=$rel.assets|Where-Object{{$_.name -like '*.zip'}}|Select-Object -First 1;if(!$asset -or $asset.browser_download_url -notmatch '^https://github\\.com/namazso/PawnIO\\.Modules/releases/download/'){{throw 'Unexpected release URL'}};$tmp=Join-Path $env:TEMP 'deeprust-pawnio-modules.zip';try{{Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $tmp -UseBasicParsing;New-Item -ItemType Directory -Force -Path $md|Out-Null;Add-Type -AssemblyName System.IO.Compression.FileSystem;$zip=[IO.Compression.ZipFile]::OpenRead($tmp);try{{$allow=@('AMDFamily17.bin','IntelMSR.bin','LpcIO.bin');foreach($e in $zip.Entries){{if($allow -contains $e.Name -and $e.Length -gt 0 -and $e.Length -le 1048576){{$dst=Join-Path $md $e.Name;$s=$e.Open();try{{$fs=[IO.File]::Create($dst);try{{$s.CopyTo($fs)}}finally{{$fs.Dispose()}}}}finally{{$s.Dispose()}};Write-Host ('Installed ' + $e.Name)}}}}}}finally{{$zip.Dispose()}}}}finally{{Remove-Item $tmp -Force -ErrorAction SilentlyContinue}};Write-Host 'Done!';Start-Sleep -Seconds 2}}catch{{Write-Host $_ -ForegroundColor Red;Read-Host 'Press Enter to close';exit 1}}"
        );
        let args = format!("-NoProfile -ExecutionPolicy Bypass -Command \"{script}\"");
        let op = wide_z("runas");
        let file = wide_z(&ps_exe.to_string_lossy());
        let params = wide_z(&args);
        let rc = unsafe {
            ShellExecuteW(
                0,
                op.as_ptr(),
                file.as_ptr(),
                params.as_ptr(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        rc > 32
    }

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const RUN_VAL: &str = "DeepRust";
    const TASK_NAME: &str = "DeepRust";

    fn has_hkcu_run() -> bool {
        unsafe {
            let sub = wide_z(RUN_KEY);
            let name = wide_z(RUN_VAL);
            let mut hkey: isize = 0;
            if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
                return false;
            }
            let mut cb = 0u32;
            let rc = RegQueryValueExW(
                hkey,
                name.as_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut cb,
            );
            RegCloseKey(hkey);
            rc == 0 && cb > 0
        }
    }

    fn schtasks_path() -> Option<PathBuf> {
        let mut buf = [0u16; 260];
        let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
        if len == 0 {
            return None;
        }
        let dir = if (len as usize) < buf.len() {
            PathBuf::from(OsString::from_wide(&buf[..len as usize]))
        } else {
            let mut dyn_buf = vec![0u16; len as usize];
            let len2 = unsafe { GetSystemDirectoryW(dyn_buf.as_mut_ptr(), dyn_buf.len() as u32) };
            if len2 == 0 || (len2 as usize) >= dyn_buf.len() {
                return None;
            }
            PathBuf::from(OsString::from_wide(&dyn_buf[..len2 as usize]))
        };
        if !dir.is_absolute() {
            return None;
        }
        Some(dir.join("schtasks.exe"))
    }

    fn has_schtask() -> bool {
        let Some(exe) = schtasks_path() else {
            return false;
        };
        Command::new(exe)
            .args(["/Query", "/TN", TASK_NAME])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .is_ok_and(|o| o.status.success())
    }

    fn set_hkcu_run(enabled: bool) -> bool {
        unsafe {
            let sub = wide_z(RUN_KEY);
            let name = wide_z(RUN_VAL);
            let mut hkey: isize = 0;
            if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_WRITE, &mut hkey) != 0 {
                return false;
            }
            let ok = if enabled {
                let Ok(exe) = std::env::current_exe() else {
                    RegCloseKey(hkey);
                    return false;
                };
                let cmd = format!("\"{}\" --minimized", exe.to_string_lossy());
                let wcmd = wide_z(&cmd);
                let byte_len = (wcmd.len() * 2) as u32;
                RegSetValueExW(
                    hkey,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    wcmd.as_ptr() as *const u8,
                    byte_len,
                ) == 0
            } else {
                let rc = RegDeleteValueW(hkey, name.as_ptr());
                rc == 0 || rc == 2 // ERROR_FILE_NOT_FOUND
            };
            RegCloseKey(hkey);
            ok
        }
    }

    pub fn is_autostart_enabled() -> bool {
        has_hkcu_run() || has_schtask()
    }

    pub fn set_autostart(enabled: bool) -> bool {
        if !enabled {
            if let Some(schtasks) = schtasks_path() {
                let _ = Command::new(schtasks)
                    .args(["/Delete", "/TN", TASK_NAME, "/F"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();
            }
            let _ = set_hkcu_run(false);
            return !is_autostart_enabled();
        }
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        if is_elevated() {
            if let Some(schtasks) = schtasks_path() {
                let tr = format!("\"{}\" --minimized", exe.to_string_lossy());
                let ok = Command::new(schtasks)
                    .args([
                        "/Create", "/TN", TASK_NAME, "/SC", "ONLOGON", "/RL", "HIGHEST", "/TR",
                        &tr, "/F",
                    ])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()
                    .is_ok_and(|o| o.status.success());
                if ok {
                    let _ = set_hkcu_run(false);
                    return true;
                }
            }
        }
        set_hkcu_run(true)
    }

    pub fn system_prefers_dark() -> bool {
        const PERSONALIZE_KEY: &str =
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
        unsafe {
            let sub = wide_z(PERSONALIZE_KEY);
            let name = wide_z("AppsUseLightTheme");
            let mut hkey: isize = 0;
            if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
                return true;
            }
            let mut val: u32 = 0;
            let mut cb: u32 = mem::size_of::<u32>() as u32;
            let mut val_type: u32 = 0;
            let rc = RegQueryValueExW(
                hkey,
                name.as_ptr(),
                ptr::null_mut(),
                &mut val_type,
                (&mut val as *mut u32).cast::<u8>(),
                &mut cb,
            );
            RegCloseKey(hkey);
            if rc == 0 && val_type == REG_DWORD && cb == 4 {
                val == 0
            } else {
                true
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn notify_icon_data_w_matches_win32_size() {
            #[cfg(target_pointer_width = "64")]
            assert_eq!(mem::size_of::<NotifyIconDataW>(), 976);
            #[cfg(target_pointer_width = "32")]
            assert_eq!(mem::size_of::<NotifyIconDataW>(), 956);
        }

        #[test]
        fn schtasks_path_resolves_absolute_system32_binary() {
            let p = schtasks_path().expect("GetSystemDirectoryW should resolve System32");
            assert!(p.is_absolute());
            assert_eq!(p.file_name().and_then(|s| s.to_str()), Some("schtasks.exe"));
        }

        #[test]
        fn single_instance_mutex_blocks_duplicate_and_waits_for_release() {
            let name = format!(
                r"Local\DeepRustGuiSingleInstanceTest_{}",
                std::process::id()
            );
            let first = match acquire_named_instance(&name, 0) {
                SingleInstance::Acquired(g) => g,
                SingleInstance::AlreadyRunning => panic!("first acquisition must succeed"),
            };

            // Verify duplicate acquisition fails from another thread (same thread re-enters mutexes).
            let name_dup = name.clone();
            let dup_blocked = std::thread::spawn(move || {
                matches!(
                    acquire_named_instance(&name_dup, 0),
                    SingleInstance::AlreadyRunning
                )
            })
            .join()
            .expect("thread join");
            assert!(dup_blocked);

            // Verify waiting acquisition succeeds once the first guard is dropped.
            let name_wait = name.clone();
            let waiter = std::thread::spawn(move || {
                matches!(
                    acquire_named_instance(&name_wait, 2_000),
                    SingleInstance::Acquired(_)
                )
            });
            std::thread::sleep(std::time::Duration::from_millis(60));
            drop(first);
            assert!(waiter.join().expect("waiter join"));
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::{TrayEvent, TrayLabels};
    use std::fs;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use winit::event_loop::EventLoopProxy;

    #[cfg(target_os = "linux")]
    use std::io::{BufRead, BufReader};
    #[cfg(target_os = "linux")]
    use std::os::linux::net::SocketAddrExt;
    #[cfg(target_os = "linux")]
    use std::os::unix::net::{UnixListener, UnixStream};
    #[cfg(target_os = "linux")]
    use std::sync::Mutex;

    pub struct TrayHandle;

    impl TrayHandle {
        pub fn start(proxy: EventLoopProxy<TrayEvent>, _hotkeys_enabled: bool) -> Option<Self> {
            #[cfg(target_os = "linux")]
            {
                if linux_tray::start(proxy) {
                    Some(Self)
                } else {
                    None
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = proxy;
                None
            }
        }

        pub fn set_hotkeys_enabled(&self, _enabled: bool) {}
    }

    #[cfg(target_os = "linux")]
    impl Drop for TrayHandle {
        fn drop(&mut self) {
            linux_tray::shutdown();
        }
    }

    pub fn update_tray_labels(labels: TrayLabels) {
        #[cfg(target_os = "linux")]
        linux_tray::update_labels(labels);
        #[cfg(not(target_os = "linux"))]
        let _ = labels;
    }

    #[cfg(target_os = "linux")]
    mod linux_tray {
        //! Native StatusNotifierItem tray (KDE/GNOME AppIndicator, Waybar, Quickshell…).
        use super::{TrayEvent, TrayLabels};
        use deeprust_core::config::DisplayMode;
        use ksni::blocking::{Handle, TrayMethods};
        use ksni::menu::{MenuItem, StandardItem};
        use std::sync::{Mutex, OnceLock};
        use std::time::Duration;
        use winit::event_loop::EventLoopProxy;

        const ICON_RGBA: &[u8] = include_bytes!("../../../assets/deeprust_64.rgba");
        const TRAY_TITLE: &str = "DeepRust — Digital Display Controller";

        static TRAY_HANDLE: Mutex<Option<Handle<DeepRustTray>>> = Mutex::new(None);
        static TRAY_LABELS: OnceLock<Mutex<TrayLabels>> = OnceLock::new();

        struct DeepRustTray {
            proxy: EventLoopProxy<TrayEvent>,
            labels: TrayLabels,
        }

        impl DeepRustTray {
            fn send(&self, event: TrayEvent) {
                let _ = self.proxy.send_event(event);
            }
        }

        fn tray_icon() -> ksni::Icon {
            static ICON: OnceLock<ksni::Icon> = OnceLock::new();
            ICON.get_or_init(|| {
                let mut data = Vec::with_capacity(ICON_RGBA.len());
                for px in ICON_RGBA.as_chunks::<4>().0 {
                    // RGBA -> ARGB32, network byte order.
                    data.extend_from_slice(&[px[3], px[0], px[1], px[2]]);
                }
                ksni::Icon {
                    width: 64,
                    height: 64,
                    data,
                }
            })
            .clone()
        }

        fn labels() -> &'static Mutex<TrayLabels> {
            TRAY_LABELS.get_or_init(|| Mutex::new(TrayLabels::default()))
        }

        impl ksni::Tray for DeepRustTray {
            fn id(&self) -> String {
                "deeprust".to_string()
            }

            fn title(&self) -> String {
                "DeepRust".to_string()
            }

            fn icon_pixmap(&self) -> Vec<ksni::Icon> {
                vec![tray_icon()]
            }

            fn tool_tip(&self) -> ksni::ToolTip {
                ksni::ToolTip {
                    icon_name: "deeprust".to_string(),
                    icon_pixmap: vec![tray_icon()],
                    title: TRAY_TITLE.to_string(),
                    description: "DeepCool Digital display controller".to_string(),
                }
            }

            fn activate(&mut self, _x: i32, _y: i32) {
                self.send(TrayEvent::Show);
            }

            fn menu(&self) -> Vec<MenuItem<Self>> {
                let item = |label: &str, event: TrayEvent| {
                    StandardItem {
                        label: label.to_string(),
                        activate: Box::new(move |tray: &mut Self| tray.send(event)),
                        ..Default::default()
                    }
                    .into()
                };
                vec![
                    item(self.labels.open, TrayEvent::Show),
                    MenuItem::Separator,
                    item(self.labels.mode_cpu, TrayEvent::SetMode(DisplayMode::Cpu)),
                    item(self.labels.mode_gpu, TrayEvent::SetMode(DisplayMode::Gpu)),
                    item(self.labels.mode_psu, TrayEvent::SetMode(DisplayMode::Psu)),
                    MenuItem::Separator,
                    item(self.labels.toggle_auto, TrayEvent::ToggleAuto),
                    item(self.labels.toggle_power, TrayEvent::TogglePower),
                    MenuItem::Separator,
                    item(self.labels.quit, TrayEvent::Quit),
                ]
            }
        }

        pub fn start(proxy: EventLoopProxy<TrayEvent>) -> bool {
            if std::env::var_os("DEEPRUST_DISABLE_TRAY").is_some() {
                return false;
            }
            let tray = DeepRustTray {
                proxy,
                labels: *labels().lock().unwrap_or_else(|e| e.into_inner()),
            };
            // The desktop session may still be bringing up its StatusNotifierWatcher
            // when autostart runs, so retry briefly before giving up on the tray.
            let mut last_err = None;
            for attempt in 0..6 {
                match tray_spawn(&tray) {
                    Ok(handle) => {
                        if let Ok(mut guard) = TRAY_HANDLE.lock() {
                            *guard = Some(handle);
                        }
                        return true;
                    }
                    Err(err) => last_err = Some(err),
                }
                if attempt < 5 {
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
            if let Some(err) = last_err {
                deeprust_core::logger::log_warn(&format!(
                    "system tray unavailable ({err}); running without StatusNotifierItem"
                ));
            }
            false
        }

        fn tray_spawn(tray: &DeepRustTray) -> Result<Handle<DeepRustTray>, ksni::Error> {
            DeepRustTray {
                proxy: tray.proxy.clone(),
                labels: tray.labels,
            }
            .spawn()
        }

        pub fn update_labels(new_labels: TrayLabels) {
            if let Ok(mut guard) = labels().lock() {
                *guard = new_labels;
            }
            if let Ok(guard) = TRAY_HANDLE.lock() {
                if let Some(handle) = guard.as_ref() {
                    handle.update(|tray| tray.labels = new_labels);
                }
            }
        }

        pub fn shutdown() {
            if let Ok(mut guard) = TRAY_HANDLE.lock() {
                if let Some(handle) = guard.take() {
                    handle.shutdown().wait();
                }
            }
        }
    }

    fn try_clipboard_cmd(program: &str, args: &[&str], text: &str) -> bool {
        let Ok(mut child) = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        if let Some(mut stdin) = child.stdin.take() {
            if stdin.write_all(text.as_bytes()).is_err() {
                let _ = child.wait();
                return false;
            }
        }
        child.wait().is_ok_and(|s| s.success())
    }

    pub fn copy_to_clipboard(text: &str) -> bool {
        try_clipboard_cmd("wl-copy", &[], text)
            || try_clipboard_cmd("xclip", &["-selection", "clipboard"], text)
            || try_clipboard_cmd("xsel", &["--clipboard", "--input"], text)
    }

    pub fn open_path_in_os(path: &Path) -> bool {
        let Ok(mut child) = Command::new("xdg-open")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        true
    }

    pub struct SingleInstanceGuard;

    pub enum SingleInstance {
        Acquired(SingleInstanceGuard),
        #[allow(dead_code)]
        AlreadyRunning,
    }

    /// Listener bound during single-instance acquisition and handed to
    /// [`start_instance_listener`] once the winit event loop exists.
    #[cfg(target_os = "linux")]
    static INSTANCE_LISTENER: Mutex<Option<UnixListener>> = Mutex::new(None);

    #[cfg(target_os = "linux")]
    fn instance_addr() -> Option<std::os::unix::net::SocketAddr> {
        extern "C" {
            fn getuid() -> u32;
        }
        let uid = unsafe { getuid() };
        std::os::unix::net::SocketAddr::from_abstract_name(format!("deeprust-gui-{uid}").as_bytes())
            .ok()
    }

    pub fn acquire_single_instance(wait_ms: u32) -> SingleInstance {
        #[cfg(target_os = "linux")]
        {
            let Some(addr) = instance_addr() else {
                return SingleInstance::Acquired(SingleInstanceGuard);
            };
            let deadline =
                std::time::Instant::now() + std::time::Duration::from_millis(u64::from(wait_ms));
            loop {
                match UnixListener::bind_addr(&addr) {
                    Ok(listener) => {
                        if let Ok(mut guard) = INSTANCE_LISTENER.lock() {
                            *guard = Some(listener);
                        }
                        return SingleInstance::Acquired(SingleInstanceGuard);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
                        if wait_ms > 0 && std::time::Instant::now() < deadline {
                            std::thread::sleep(std::time::Duration::from_millis(50));
                            continue;
                        }
                        return SingleInstance::AlreadyRunning;
                    }
                    Err(err) => {
                        deeprust_core::logger::log_warn(&format!(
                            "single-instance socket bind failed ({err}); continuing without the guard"
                        ));
                        return SingleInstance::Acquired(SingleInstanceGuard);
                    }
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = wait_ms;
            SingleInstance::Acquired(SingleInstanceGuard)
        }
    }

    pub fn notify_existing_instance() {
        #[cfg(target_os = "linux")]
        if let Some(addr) = instance_addr() {
            if let Ok(mut stream) = UnixStream::connect_addr(&addr) {
                let _ = stream.write_all(b"SHOW\n");
            }
        }
    }

    /// Accept `SHOW` requests from later launches so they bring the hidden
    /// window back instead of starting a second copy.
    pub fn start_instance_listener(proxy: EventLoopProxy<TrayEvent>) {
        #[cfg(target_os = "linux")]
        {
            let listener = INSTANCE_LISTENER
                .lock()
                .ok()
                .and_then(|mut guard| guard.take());
            let Some(listener) = listener else {
                return;
            };
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else {
                        continue;
                    };
                    let mut line = String::new();
                    if BufReader::new(stream).read_line(&mut line).is_ok() && line.trim() == "SHOW"
                    {
                        let _ = proxy.send_event(TrayEvent::Show);
                    }
                }
            });
        }
        #[cfg(not(target_os = "linux"))]
        let _ = proxy;
    }

    pub fn apply_priority(fast: bool) {
        #[cfg(target_os = "linux")]
        {
            extern "C" {
                fn setpriority(which: i32, who: u32, prio: i32) -> i32;
            }
            let prio = if fast { -5 } else { 0 };
            let rc = unsafe { setpriority(0, 0, prio) };
            if rc != 0 && fast {
                deeprust_core::logger::log_warn(
                    "high_priority: setpriority(-5) was denied by RLIMIT_NICE/CAP_SYS_NICE; running at normal priority",
                );
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = fast;
    }

    fn desktop_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|h| PathBuf::from(h).join(".config"))
            })?;
        Some(base.join("autostart").join("deeprust.desktop"))
    }

    fn escape_desktop_exec_arg(s: &str) -> Option<String> {
        if s.contains(['\r', '\n', '\0']) {
            return None;
        }
        let mut out = String::with_capacity(s.len());
        for ch in s.chars() {
            match ch {
                '\\' | '"' | '`' | '$' => {
                    out.push('\\');
                    out.push(ch);
                }
                '%' => out.push_str("%%"),
                other => out.push(other),
            }
        }
        Some(out)
    }

    pub fn is_autostart_enabled() -> bool {
        desktop_path().is_some_and(|p| p.is_file())
    }

    fn autostart_contents(exe: &str) -> Option<String> {
        let exec_escaped = escape_desktop_exec_arg(exe)?;
        Some(format!(
            "[Desktop Entry]\n\
             Name=DeepRust\n\
             Comment=Universal controller for DeepCool Digital displays\n\
             Exec=\"{exec_escaped}\" --minimized\n\
             Icon=deeprust\n\
             Terminal=false\n\
             Type=Application\n\
             X-GNOME-Autostart-enabled=true\n"
        ))
    }

    fn write_autostart_entry(path: &Path) -> bool {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let Some(contents) = autostart_contents(&exe.to_string_lossy()) else {
            return false;
        };
        if let Some(parent) = path.parent() {
            if fs::create_dir_all(parent).is_err() {
                return false;
            }
        }
        fs::write(path, contents).is_ok()
    }

    pub fn set_autostart(enabled: bool) -> bool {
        let Some(path) = desktop_path() else {
            return false;
        };
        if !enabled {
            let _ = fs::remove_file(&path);
            return !path.is_file();
        }
        write_autostart_entry(&path)
    }

    /// Upgrade autostart entries written by older versions (visible window)
    /// so login starts hidden in the tray like on Windows.
    pub fn refresh_autostart_entry() {
        let Some(path) = desktop_path() else {
            return;
        };
        let Ok(existing) = fs::read_to_string(&path) else {
            return;
        };
        if existing.contains("--minimized") {
            return;
        }
        if write_autostart_entry(&path) {
            deeprust_core::logger::log_info(
                "autostart entry updated to start hidden in the system tray",
            );
        }
    }

    pub fn system_prefers_dark() -> bool {
        if let Ok(gtk) = std::env::var("GTK_THEME") {
            let low = gtk.to_ascii_lowercase();
            if low.contains("light") {
                return false;
            }
            if low.contains("dark") {
                return true;
            }
        }
        if let Ok(fgbg) = std::env::var("COLORFGBG") {
            if let Some(bg) = fgbg.rsplit(';').next() {
                if let Ok(n) = bg.parse::<u8>() {
                    if n >= 7 {
                        return false;
                    }
                }
            }
        }
        true
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn desktop_exec_escape_rejects_controls_and_escapes_specials() {
            assert_eq!(escape_desktop_exec_arg("/opt/a\nb"), None);
            assert_eq!(escape_desktop_exec_arg("/opt/a\rb"), None);
            assert_eq!(escape_desktop_exec_arg("/opt/a\0b"), None);
            assert_eq!(
                escape_desktop_exec_arg(r#"/opt/d"r`$`100%\bin"#),
                Some(r#"/opt/d\"r\`\$\`100%%\\bin"#.to_string())
            );
        }

        #[test]
        fn autostart_entry_starts_minimized_in_tray() {
            let contents = autostart_contents("/opt/d\"r`$`100%\\bin").unwrap();
            assert!(contents.contains("\nExec=\"/opt/d\\\"r\\`\\$\\`100%%\\\\bin\" --minimized\n"));
            assert!(contents.contains("Type=Application\n"));
        }
    }
}

pub use imp::{
    acquire_single_instance, apply_priority, copy_to_clipboard, is_autostart_enabled,
    notify_existing_instance, open_path_in_os, refresh_autostart_entry, set_autostart,
    start_instance_listener, system_prefers_dark, update_tray_labels, SingleInstance,
    SingleInstanceGuard, TrayHandle,
};
#[cfg(target_os = "windows")]
pub use imp::{
    install_pawnio_elevated, is_elevated, launch_migrate_pawnio_elevated, relaunch_elevated,
};
