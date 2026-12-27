#![cfg(target_os = "windows")]

use crate::engine::ForegroundApp;
use crate::platform::{
    match_conflicting_process, ConflictingDriverInfo, ForegroundWatcher, RunningAppInfo,
    SystemInspector, WakeMonitor, WakeSignal,
};
use crate::runtime::now_epoch_ms;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ffi::{c_void, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use windows::core::{s, w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, BOOL, ERROR_INSUFFICIENT_BUFFER, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::Storage::FileSystem::QueryDosDeviceW;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTSGetActiveConsoleSessionId, WTSRegisterSessionNotification,
    WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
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
    EnumWindows, GetClassNameW, GetForegroundWindow, GetMessageW, GetWindowLongW,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, KillTimer,
    PostThreadMessageW, RegisterClassW, SetTimer, TranslateMessage, CHILDID_SELF,
    DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE, DBT_DEVNODES_CHANGED, EVENT_OBJECT_NAMECHANGE,
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, GWL_EXSTYLE, MSG, OBJID_WINDOW,
    PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, WINDOW_EX_STYLE, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_DEVICECHANGE, WM_INPUT, WM_POWERBROADCAST, WM_QUIT, WM_TIMER,
    WM_WTSSESSION_CHANGE, WNDCLASSW, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
    WTS_CONSOLE_CONNECT, WTS_CONSOLE_DISCONNECT, WTS_SESSION_UNLOCK,
};

const DEVICE_CHANGE_TIMER_ID: usize = 1;
const DEVICE_CHANGE_COALESCE_MS: u32 = 250;
const MOUSE_WAKE_INTERVAL: Duration = Duration::from_millis(125);
const MAX_WIN32_PATH_CHARS: usize = 32_768;
const SYSTEM_PROCESS_ID_INFORMATION: u32 = 88;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;

static FOREGROUND_TX: OnceLock<Mutex<Option<mpsc::UnboundedSender<ForegroundApp>>>> =
    OnceLock::new();
static WAKE_TX: OnceLock<Mutex<Option<mpsc::UnboundedSender<WakeSignal>>>> = OnceLock::new();
static WAKE_ACTIVE_FLAG: AtomicBool = AtomicBool::new(false);
static CONSOLE_GENERATION: AtomicU32 = AtomicU32::new(0);

// 服务与手动启动的托盘都只允许本地控制台用户写设备。切走再切回也要作废上一轮的报文。
pub(crate) fn active_console_generation() -> Option<u32> {
    let generation = CONSOLE_GENERATION.load(Ordering::SeqCst);
    let mut session = 0;
    unsafe {
        ProcessIdToSessionId(std::process::id(), &mut session).ok()?;
        let console = WTSGetActiveConsoleSessionId();
        (console != u32::MAX && console == session).then_some(generation)
    }
}

thread_local! {
    static LAST_FOREGROUND_TITLE: RefCell<Option<(HWND, String)>> = const { RefCell::new(None) };
    static LAST_MOUSE_WAKE: Cell<Option<Instant>> = const { Cell::new(None) };
    static DEVICE_CHANGE_PENDING: Cell<bool> = const { Cell::new(false) };
}

type NtQuerySystemInformationFn = unsafe extern "system" fn(u32, *mut c_void, u32, *mut u32) -> i32;

static NT_QUERY_SYS_INFO: OnceLock<Option<NtQuerySystemInformationFn>> = OnceLock::new();

#[repr(C)]
struct NtUnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

#[repr(C)]
struct SystemProcessIdInformation {
    process_id: usize,
    image_name: NtUnicodeString,
}

fn get_nt_query_system_information() -> Option<NtQuerySystemInformationFn> {
    *NT_QUERY_SYS_INFO.get_or_init(|| unsafe {
        let hmod = GetModuleHandleW(w!("ntdll.dll")).ok()?;
        let proc = GetProcAddress(hmod, s!("NtQuerySystemInformation"))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            NtQuerySystemInformationFn,
        >(proc))
    })
}

/// Convert NT device path (e.g. `\Device\HarddiskVolume3\Games\app.exe`) to Win32 path (`C:\Games\app.exe`).
fn nt_device_path_to_win32(nt_path: &str) -> String {
    let nt_lower = nt_path.to_ascii_lowercase();
    for letter in b'A'..=b'Z' {
        let drive_wide = [letter as u16, b':' as u16, 0u16];
        let mut target_buf = [0u16; 512];
        let copied = unsafe { QueryDosDeviceW(PCWSTR(drive_wide.as_ptr()), Some(&mut target_buf)) };
        if copied == 0 {
            continue;
        }
        let nul = target_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(copied as usize);
        let device_prefix = OsString::from_wide(&target_buf[..nul])
            .to_string_lossy()
            .into_owned();
        if device_prefix.is_empty() {
            continue;
        }
        let prefix_lower = device_prefix.to_ascii_lowercase();
        if nt_lower.starts_with(&prefix_lower) {
            let rest = &nt_path[device_prefix.len()..];
            if rest.is_empty() || rest.starts_with('\\') {
                return format!("{}:{}", letter as char, rest);
            }
        }
    }
    nt_path.to_string()
}

/// Zero-handle fallback for PPL / anti-cheat protected processes via NtQuerySystemInformation(88).
fn query_process_image_path_nt_fallback(pid: u32) -> Option<String> {
    let nt_query = get_nt_query_system_information()?;
    let mut cap_u16: usize = 512;

    for _ in 0..4 {
        let mut buf = vec![0u16; cap_u16];
        let max_bytes = (buf.len() * 2).min(u16::MAX as usize) as u16;
        let mut info = SystemProcessIdInformation {
            process_id: pid as usize,
            image_name: NtUnicodeString {
                length: 0,
                maximum_length: max_bytes,
                buffer: buf.as_mut_ptr(),
            },
        };
        let status = unsafe {
            nt_query(
                SYSTEM_PROCESS_ID_INFORMATION,
                &mut info as *mut SystemProcessIdInformation as *mut c_void,
                std::mem::size_of::<SystemProcessIdInformation>() as u32,
                std::ptr::null_mut(),
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH {
            let needed_u16 = (info.image_name.maximum_length as usize / 2)
                .saturating_add(16)
                .max(cap_u16 * 2);
            if needed_u16 > MAX_WIN32_PATH_CHARS || needed_u16 <= cap_u16 {
                break;
            }
            cap_u16 = needed_u16;
            continue;
        }
        if status >= 0 && info.image_name.length > 0 {
            let chars = (info.image_name.length as usize / 2).min(buf.len());
            let nt_path = OsString::from_wide(&buf[..chars])
                .to_string_lossy()
                .into_owned();
            if !nt_path.is_empty() {
                return Some(nt_device_path_to_win32(&nt_path));
            }
        }
        break;
    }
    None
}

fn query_process_image_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        // PROCESS_QUERY_LIMITED_INFORMATION works even when target game runs elevated (Admin).
        if let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let mut buf_len = 1024usize;
            let mut resolved = None;
            loop {
                let mut buf = vec![0u16; buf_len];
                let mut len = buf.len() as u32;
                match QueryFullProcessImageNameW(
                    handle,
                    PROCESS_NAME_WIN32,
                    PWSTR(buf.as_mut_ptr()),
                    &mut len,
                ) {
                    Ok(()) if len > 0 => {
                        let os = OsString::from_wide(&buf[..len as usize]);
                        resolved = Some(os.to_string_lossy().into_owned());
                        break;
                    }
                    Err(err)
                        if err.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult()
                            && buf_len < MAX_WIN32_PATH_CHARS =>
                    {
                        buf_len = (buf_len * 2).min(MAX_WIN32_PATH_CHARS);
                    }
                    _ => break,
                }
            }
            let _ = CloseHandle(handle);
            if resolved.is_some() {
                return resolved;
            }
        }
    }

    // Fallback for PPL / kernel anti-cheat protected processes where OpenProcess is denied.
    query_process_image_path_nt_fallback(pid)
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

fn is_tool_window(hwnd: HWND) -> bool {
    unsafe {
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        (ex_style & WS_EX_TOOLWINDOW.0) != 0 && (ex_style & WS_EX_APPWINDOW.0) == 0
    }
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

fn resolve_window_process(hwnd: HWND) -> Option<(u32, String, String)> {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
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
            if let Some(real_path) = (ctx.child_pid != 0)
                .then(|| query_process_image_path(ctx.child_pid))
                .flatten()
            {
                pid = ctx.child_pid;
                exe_path = real_path;
                process_name = Path::new(&exe_path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string();
            }
        }

        Some((pid, process_name, exe_path))
    }
}

fn build_foreground_app(hwnd: HWND, title: Option<String>) -> Option<ForegroundApp> {
    if hwnd.0.is_null() {
        return None;
    }
    let class_name = get_window_class_name(hwnd);
    let transient = is_transient_shell_class(&class_name) || is_tool_window(hwnd);
    let (pid, process_name, exe_path) = resolve_window_process(hwnd)?;
    let title = title.unwrap_or_else(|| get_window_title(hwnd));
    Some(ForegroundApp {
        pid,
        process_name,
        exe_path,
        window_title: if title.is_empty() { None } else { Some(title) },
        timestamp_ms: now_epoch_ms(),
        is_transient: transient,
    })
}

fn capture_current_foreground() -> Option<ForegroundApp> {
    let hwnd = unsafe { GetForegroundWindow() };
    build_foreground_app(hwnd, None)
}

fn emit_foreground_app(hwnd: HWND, app: ForegroundApp) {
    let Some(lock) = FOREGROUND_TX.get() else {
        return;
    };
    let Ok(guard) = lock.lock() else {
        return;
    };
    if let Some(tx) = guard.as_ref() {
        LAST_FOREGROUND_TITLE.with(|last| {
            *last.borrow_mut() = Some((hwnd, app.window_title.clone().unwrap_or_default()));
        });
        let _ = tx.send(app);
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 {
        return;
    }
    // Always re-query GetForegroundWindow() so out-of-context callbacks reflect the real active window
    // during rapid focus transitions (e.g. game splash -> main window).
    let actual_hwnd = GetForegroundWindow();
    let is_title_event = event == EVENT_OBJECT_NAMECHANGE;
    if is_title_event && (hwnd.0.is_null() || hwnd != actual_hwnd) {
        return;
    }
    let target_hwnd = if !actual_hwnd.0.is_null() {
        actual_hwnd
    } else {
        hwnd
    };
    let title = if is_title_event {
        let title = get_window_title(hwnd);
        // Windows 可能对同一标题反复发通知，先过滤重复再查询进程路径。
        let duplicate = LAST_FOREGROUND_TITLE.with(|last| {
            last.borrow()
                .as_ref()
                .is_some_and(|(last_hwnd, last_title)| *last_hwnd == hwnd && *last_title == title)
        });
        if duplicate {
            return;
        }
        Some(title)
    } else {
        None
    };
    if let Some(app) = build_foreground_app(target_hwnd, title) {
        if !is_title_event || GetForegroundWindow() == target_hwnd {
            emit_foreground_app(target_hwnd, app);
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
                if hook_fg.is_invalid() {
                    let _ = ready_tx
                        .send(Err("SetWinEventHook(EVENT_SYSTEM_FOREGROUND) failed".into()));
                    return;
                }
                let hook_min_end = SetWinEventHook(
                    EVENT_SYSTEM_MINIMIZEEND,
                    EVENT_SYSTEM_MINIMIZEEND,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                );
                let hook_title = SetWinEventHook(
                    EVENT_OBJECT_NAMECHANGE,
                    EVENT_OBJECT_NAMECHANGE,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                );
                if hook_title.is_invalid() {
                    tracing::warn!("SetWinEventHook(EVENT_OBJECT_NAMECHANGE) failed");
                }
                let _ = ready_tx.send(Ok(tid));

                // Immediately capture and emit the initial foreground window at startup.
                let hwnd = GetForegroundWindow();
                if let Some(initial_app) = build_foreground_app(hwnd, None) {
                    emit_foreground_app(hwnd, initial_app);
                }

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                for hook in [hook_fg, hook_min_end, hook_title] {
                    if !hook.is_invalid() {
                        let _ = UnhookWinEvent(hook);
                    }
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

    fn query_current_foreground(&self) -> Option<ForegroundApp> {
        capture_current_foreground()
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

unsafe fn set_raw_input_mouse_registration(hwnd: HWND, enable: bool) -> windows::core::Result<()> {
    let rid = RAWINPUTDEVICE {
        usUsagePage: 0x01, // Generic Desktop Controls
        usUsage: 0x02,     // Mouse
        dwFlags: if enable {
            RIDEV_INPUTSINK
        } else {
            RIDEV_REMOVE
        },
        hwndTarget: if enable {
            hwnd
        } else {
            HWND(std::ptr::null_mut())
        },
    };
    RegisterRawInputDevices(&[rid], std::mem::size_of::<RAWINPUTDEVICE>() as u32)
}

fn emit_wake_signal(sig: WakeSignal) {
    let Some(lock) = WAKE_TX.get() else {
        return;
    };
    let Ok(guard) = lock.lock() else {
        return;
    };
    if let Some(tx) = guard.as_ref() {
        let _ = tx.send(sig);
    }
}

unsafe extern "system" fn wake_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_INPUT => {
            if WAKE_ACTIVE_FLAG.load(Ordering::SeqCst) {
                LAST_MOUSE_WAKE.with(|last| {
                    let now = Instant::now();
                    if last
                        .get()
                        .is_some_and(|previous| now - previous < MOUSE_WAKE_INTERVAL)
                    {
                        return;
                    }
                    last.set(Some(now));
                    emit_wake_signal(WakeSignal::MouseInput);
                });
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_DEVICECHANGE
            if matches!(
                wparam.0 as u32,
                DBT_DEVNODES_CHANGED | DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE
            ) =>
        {
            // 普通重连也要刷新设备状态。同一轮插拔的多条通知合成一次补发信号。
            DEVICE_CHANGE_PENDING.with(|pending| {
                if pending.get() {
                    return;
                }
                if SetTimer(
                    hwnd,
                    DEVICE_CHANGE_TIMER_ID,
                    DEVICE_CHANGE_COALESCE_MS,
                    None,
                ) != 0
                {
                    pending.set(true);
                } else {
                    emit_wake_signal(WakeSignal::DeviceChange);
                }
            });
            LRESULT(1)
        }
        WM_TIMER if wparam.0 == DEVICE_CHANGE_TIMER_ID => {
            if DEVICE_CHANGE_PENDING.with(|pending| pending.replace(false)) {
                let _ = KillTimer(hwnd, DEVICE_CHANGE_TIMER_ID);
                emit_wake_signal(WakeSignal::DeviceChange);
            }
            LRESULT(0)
        }
        WM_WTSSESSION_CHANGE => {
            let event = wparam.0 as u32;
            if event == WTS_CONSOLE_DISCONNECT {
                CONSOLE_GENERATION.fetch_add(1, Ordering::SeqCst);
                emit_wake_signal(WakeSignal::ConsoleDisconnected);
            } else if event == WTS_SESSION_UNLOCK || event == WTS_CONSOLE_CONNECT {
                emit_wake_signal(WakeSignal::SessionResumed);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_POWERBROADCAST => {
            let event = wparam.0 as u32;
            if event == PBT_APMRESUMEAUTOMATIC || event == PBT_APMRESUMESUSPEND {
                emit_wake_signal(WakeSignal::SessionResumed);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// On-demand mouse wake plus always-on device changes, session unlock and system resume.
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

                if let Err(err) = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) {
                    tracing::warn!("注册会话通知失败，切回时可能需要手动同步：{err}");
                }
                let _ = ready_tx.send(Ok((tid, hwnd.0 as isize)));

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                if WAKE_ACTIVE_FLAG.swap(false, Ordering::SeqCst) {
                    let _ = set_raw_input_mouse_registration(hwnd, false);
                }
                let _ = WTSUnRegisterSessionNotification(hwnd);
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
        let hwnd_raw = self.hwnd_raw.lock().unwrap();
        if let Some(raw) = *hwnd_raw {
            if WAKE_ACTIVE_FLAG.load(Ordering::SeqCst) != active {
                // Raw Input 按进程注册。同步执行注册后再更新监听状态。
                let hwnd = HWND(raw as *mut c_void);
                match unsafe { set_raw_input_mouse_registration(hwnd, active) } {
                    Ok(()) => WAKE_ACTIVE_FLAG.store(active, Ordering::SeqCst),
                    Err(error) => tracing::warn!(
                        active,
                        %error,
                        "Failed to change raw mouse input registration"
                    ),
                }
            }
        }
    }

    fn is_active(&self) -> bool {
        WAKE_ACTIVE_FLAG.load(Ordering::SeqCst)
    }

    fn stop(&self) {
        *self.hwnd_raw.lock().unwrap() = None;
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
    let Some((pid, process_name, exe_path)) = resolve_window_process(hwnd) else {
        return BOOL(1);
    };
    let title = get_window_title(hwnd);
    if !process_name.is_empty() && !title.is_empty() {
        list.push(RunningAppInfo {
            pid,
            process_name,
            exe_path,
            window_title: title,
        });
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
            let key = (
                item.exe_path.to_ascii_lowercase(),
                item.window_title.clone(),
            );
            if seen.insert(key) {
                deduped.push(item);
            }
        }
        deduped.sort_by(|a, b| {
            a.process_name
                .to_ascii_lowercase()
                .cmp(&b.process_name.to_ascii_lowercase())
                .then_with(|| {
                    a.window_title
                        .to_ascii_lowercase()
                        .cmp(&b.window_title.to_ascii_lowercase())
                })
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
                    if let Some(info) = (!seen.contains(&key))
                        .then(|| match_conflicting_process(&name, watch_list))
                        .flatten()
                    {
                        seen.insert(key);
                        found.push(info);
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
