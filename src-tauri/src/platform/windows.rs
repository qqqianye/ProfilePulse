#![cfg(target_os = "windows")]

use crate::engine::ForegroundApp;
use crate::platform::{
    match_conflicting_process, ConflictingDriverInfo, ForegroundWatcher, RunningAppInfo,
    SystemInspector, WakeMonitor, WakeSignal,
};
use std::collections::HashSet;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::{
    RegisterRawInputDevices, RAWINPUTDEVICE, RIDEV_INPUTSINK, RIDEV_REMOVE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumChildWindows,
    EnumWindows, GetClassNameW, GetMessageW, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible, PostMessageW, PostThreadMessageW, RegisterClassW, TranslateMessage,
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, MSG, OBJID_WINDOW, WINDOW_EX_STYLE,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_DEVICECHANGE, WM_INPUT, WM_QUIT,
    WNDCLASSW, WS_OVERLAPPED,
};

const WM_APP_SET_WAKE_ACTIVE: u32 = WM_APP + 101;

static FOREGROUND_TX: OnceLock<Mutex<Option<mpsc::UnboundedSender<ForegroundApp>>>> =
    OnceLock::new();
static WAKE_TX: OnceLock<Mutex<Option<mpsc::UnboundedSender<WakeSignal>>>> = OnceLock::new();
static WAKE_ACTIVE_FLAG: AtomicBool = AtomicBool::new(false);

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn query_process_image_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        // PROCESS_QUERY_LIMITED_INFORMATION works even when target game runs elevated (Admin).
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if ok && len > 0 {
            let os = OsString::from_wide(&buf[..len as usize]);
            Some(os.to_string_lossy().into_owned())
        } else {
            None
        }
    }
}

fn get_window_title(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(hwnd, &mut buf);
        if copied > 0 {
            OsString::from_wide(&buf[..copied as usize])
                .to_string_lossy()
                .into_owned()
        } else {
            String::new()
        }
    }
}


fn get_window_class_name(hwnd: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 256];
        let len = GetClassNameW(hwnd, &mut buf);
        if len > 0 {
            OsString::from_wide(&buf[..len as usize])
                .to_string_lossy()
                .into_owned()
        } else {
            String::new()
        }
    }
}

fn is_transient_shell_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "MultitaskingViewFrame"
            | "TaskSwitcherWnd"
            | "TaskSwitcherOverlayWnd"
            | "XamlExplorerHostIslandWindow"
            | "ForegroundStaging"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
    )
}

struct UwpSearchCtx {
    host_pid: u32,
    child_pid: u32,
}

unsafe extern "system" fn enum_uwp_child_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut UwpSearchCtx);
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid != 0 && pid != ctx.host_pid {
        ctx.child_pid = pid;
        return BOOL(0); // Found real UWP process, stop enumerating.
    }
    BOOL(1)
}

fn resolve_window_process(hwnd: HWND) -> Option<(u32, String, String, String)> {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }

        let mut exe_path = query_process_image_path(pid)?;
        let mut process_name = Path::new(&exe_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();

        // UWP / Microsoft Store apps are hosted inside ApplicationFrameHost.exe;
        // enumerate child windows to extract the real underlying app process.
        if process_name.eq_ignore_ascii_case("ApplicationFrameHost.exe") {
            let mut ctx = UwpSearchCtx {
                host_pid: pid,
                child_pid: 0,
            };
            let _ = EnumChildWindows(
                hwnd,
                Some(enum_uwp_child_proc),
                LPARAM(&mut ctx as *mut UwpSearchCtx as isize),
            );
            if ctx.child_pid != 0 {
                if let Some(real_path) = query_process_image_path(ctx.child_pid) {
                    pid = ctx.child_pid;
                    exe_path = real_path;
                    process_name = Path::new(&exe_path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_string();
                }
            }
        }

        let title = get_window_title(hwnd);
        Some((pid, process_name, exe_path, title))
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if hwnd.0.is_null() || id_object != OBJID_WINDOW.0 {
        return;
    }
    let class_name = get_window_class_name(hwnd);
    let transient = is_transient_shell_class(&class_name);
    if let Some((pid, process_name, exe_path, title)) = resolve_window_process(hwnd) {
        let app = ForegroundApp {
            pid,
            process_name,
            exe_path,
            window_title: if title.is_empty() { None } else { Some(title) },
            timestamp_ms: now_epoch_ms(),
            is_transient: transient,
        };
        if let Some(lock) = FOREGROUND_TX.get() {
            if let Ok(guard) = lock.lock() {
                if let Some(tx) = guard.as_ref() {
                    let _ = tx.send(app);
                }
            }
        }
    }
}

/// Native Win32 `SetWinEventHook` foreground watcher (out-of-context, zero DLL injection).
pub struct WindowsForegroundWatcher {
    thread_id: AtomicU32,
}

impl WindowsForegroundWatcher {
    pub fn new() -> Self {
        Self {
            thread_id: AtomicU32::new(0),
        }
    }
}

impl Default for WindowsForegroundWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl ForegroundWatcher for WindowsForegroundWatcher {
    fn start(&self, tx: mpsc::UnboundedSender<ForegroundApp>) -> Result<(), String> {
        let lock = FOREGROUND_TX.get_or_init(|| Mutex::new(None));
        *lock.lock().unwrap() = Some(tx);

        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<u32, String>>();

        thread::Builder::new()
            .name("pp-win-foreground".into())
            .spawn(move || unsafe {
                let tid = GetCurrentThreadId();
                let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
                let hook_fg = SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_FOREGROUND,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                );
                let hook_min_end = SetWinEventHook(
                    EVENT_SYSTEM_MINIMIZEEND,
                    EVENT_SYSTEM_MINIMIZEEND,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                );

                if hook_fg.is_invalid() {
                    let _ = ready_tx.send(Err("SetWinEventHook(EVENT_SYSTEM_FOREGROUND) failed".into()));
                    return;
                }
                let _ = ready_tx.send(Ok(tid));

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                let _ = UnhookWinEvent(hook_fg);
                if !hook_min_end.is_invalid() {
                    let _ = UnhookWinEvent(hook_min_end);
                }
            })
            .map_err(|e| format!("Failed to spawn foreground thread: {e}"))?;

        match ready_rx.recv() {
            Ok(Ok(tid)) => {
                self.thread_id.store(tid, Ordering::SeqCst);
                Ok(())
            }
            Ok(Err(e)) => Err(e),
            Err(e) => Err(format!("Foreground watcher startup channel error: {e}")),
        }
    }

    fn stop(&self) {
        let tid = self.thread_id.swap(0, Ordering::SeqCst);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }
}

unsafe fn set_raw_input_mouse_registration(hwnd: HWND, enable: bool) {
    let rid = RAWINPUTDEVICE {
        usUsagePage: 0x01, // Generic Desktop Controls
        usUsage: 0x02,     // Mouse
        dwFlags: if enable { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
        hwndTarget: if enable { hwnd } else { HWND(std::ptr::null_mut()) },
    };
    let _ = RegisterRawInputDevices(&[rid], std::mem::size_of::<RAWINPUTDEVICE>() as u32);
}

unsafe extern "system" fn wake_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_APP_SET_WAKE_ACTIVE => {
            let enable = wparam.0 != 0;
            WAKE_ACTIVE_FLAG.store(enable, Ordering::SeqCst);
            set_raw_input_mouse_registration(hwnd, enable);
            LRESULT(0)
        }
        WM_INPUT => {
            if WAKE_ACTIVE_FLAG.load(Ordering::SeqCst) {
                if let Some(lock) = WAKE_TX.get() {
                    if let Ok(guard) = lock.lock() {
                        if let Some(tx) = guard.as_ref() {
                            let _ = tx.send(WakeSignal::MouseInput);
                        }
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_DEVICECHANGE => {
            if WAKE_ACTIVE_FLAG.load(Ordering::SeqCst) {
                if let Some(lock) = WAKE_TX.get() {
                    if let Ok(guard) = lock.lock() {
                        if let Some(tx) = guard.as_ref() {
                            let _ = tx.send(WakeSignal::DeviceChange);
                        }
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// On-demand wireless wake monitor using WM_INPUT (RIDEV_INPUTSINK) + WM_DEVICECHANGE.
/// Zero hooks registered when idle (no pending_action).
pub struct WindowsWakeMonitor {
    hwnd_raw: Mutex<Option<isize>>,
    thread_id: AtomicU32,
}

impl WindowsWakeMonitor {
    pub fn new() -> Self {
        Self {
            hwnd_raw: Mutex::new(None),
            thread_id: AtomicU32::new(0),
        }
    }
}

impl Default for WindowsWakeMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl WakeMonitor for WindowsWakeMonitor {
    fn start(&self, tx: mpsc::UnboundedSender<WakeSignal>) -> Result<(), String> {
        let lock = WAKE_TX.get_or_init(|| Mutex::new(None));
        *lock.lock().unwrap() = Some(tx);

        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(u32, isize), String>>();

        thread::Builder::new()
            .name("pp-win-wake".into())
            .spawn(move || unsafe {
                let tid = GetCurrentThreadId();
                let hmod = GetModuleHandleW(PCWSTR::null()).unwrap_or_default();
                let hinst: HINSTANCE = hmod.into();
                let class_name = w!("ProfilePulseWakeWindow");

                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wake_wnd_proc),
                    hInstance: hinst,
                    lpszClassName: class_name,
                    ..Default::default()
                };
                RegisterClassW(&wc);

                let hwnd = match CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class_name,
                    w!("ProfilePulseWakeSink"),
                    WS_OVERLAPPED,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    hinst,
                    None,
                ) {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("CreateWindowExW failed: {e}")));
                        return;
                    }
                };

                let _ = ready_tx.send(Ok((tid, hwnd.0 as isize)));

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                set_raw_input_mouse_registration(hwnd, false);
                let _ = DestroyWindow(hwnd);
            })
            .map_err(|e| format!("Failed to spawn wake monitor thread: {e}"))?;

        match ready_rx.recv() {
            Ok(Ok((tid, hwnd_val))) => {
                self.thread_id.store(tid, Ordering::SeqCst);
                *self.hwnd_raw.lock().unwrap() = Some(hwnd_val);
                Ok(())
            }
            Ok(Err(e)) => Err(e),
            Err(e) => Err(format!("Wake monitor startup error: {e}")),
        }
    }

    fn set_active(&self, active: bool) {
        if WAKE_ACTIVE_FLAG.load(Ordering::SeqCst) == active {
            return;
        }
        if let Some(raw) = *self.hwnd_raw.lock().unwrap() {
            let hwnd = HWND(raw as *mut std::ffi::c_void);
            unsafe {
                let _ = PostMessageW(
                    hwnd,
                    WM_APP_SET_WAKE_ACTIVE,
                    WPARAM(if active { 1 } else { 0 }),
                    LPARAM(0),
                );
            }
        }
    }

    fn is_active(&self) -> bool {
        WAKE_ACTIVE_FLAG.load(Ordering::SeqCst)
    }

    fn stop(&self) {
        self.set_active(false);
        let tid = self.thread_id.swap(0, Ordering::SeqCst);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }
}

pub struct WindowsSystemInspector;

impl WindowsSystemInspector {
    pub fn new() -> Self {
        Self
    }
}

impl Default for WindowsSystemInspector {
    fn default() -> Self {
        Self::new()
    }
}

unsafe extern "system" fn enum_visible_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    let list = &mut *(lparam.0 as *mut Vec<RunningAppInfo>);
    if let Some((pid, process_name, exe_path, title)) = resolve_window_process(hwnd) {
        if !process_name.is_empty() && !title.is_empty() {
            list.push(RunningAppInfo {
                pid,
                process_name,
                exe_path,
                window_title: title,
            });
        }
    }
    BOOL(1)
}

impl SystemInspector for WindowsSystemInspector {
    fn list_running_apps(&self) -> Vec<RunningAppInfo> {
        let mut raw_list = Vec::<RunningAppInfo>::new();
        unsafe {
            let _ = EnumWindows(
                Some(enum_visible_windows_proc),
                LPARAM(&mut raw_list as *mut Vec<RunningAppInfo> as isize),
            );
        }
        let mut seen = HashSet::new();
        let mut deduped = Vec::new();
        for item in raw_list {
            let key = item.process_name.to_ascii_lowercase();
            if seen.insert(key) {
                deduped.push(item);
            }
        }
        deduped.sort_by(|a, b| {
            a.process_name
                .to_ascii_lowercase()
                .cmp(&b.process_name.to_ascii_lowercase())
        });
        deduped
    }

    fn detect_conflicting_drivers(&self, watch_list: &[String]) -> Vec<ConflictingDriverInfo> {
        let mut found = Vec::new();
        if watch_list.is_empty() {
            return found;
        }
        let mut seen = HashSet::new();
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return found;
            };
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut entry).is_ok() {
                loop {
                    let nul = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let name = OsString::from_wide(&entry.szExeFile[..nul])
                        .to_string_lossy()
                        .into_owned();
                    let key = name.to_ascii_lowercase();
                    if !seen.contains(&key) {
                        if let Some(info) = match_conflicting_process(&name, watch_list) {
                            seen.insert(key);
                            found.push(info);
                        }
                    }
                    if Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        found
    }

    fn open_directory(&self, path: &Path) -> Result<(), String> {
        let _ = std::fs::create_dir_all(path);
        std::process::Command::new("explorer.exe")
            .arg(path)
            .spawn()
            .map_err(|e| format!("Failed to open Explorer: {e}"))?;
        Ok(())
    }
}
