#![cfg(target_os = "windows")]

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{
    DuplicateTokenEx, SecurityIdentification, TokenPrimary, TOKEN_ALL_ACCESS,
};
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::RemoteDesktop::{WTSGetActiveConsoleSessionId, WTSQueryUserToken};
use windows::Win32::System::Services::{
    RegisterServiceCtrlHandlerW, SetServiceStatus, StartServiceCtrlDispatcherW,
    SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP,
    SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_HANDLE,
    SERVICE_STOPPED, SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
};
use windows::Win32::System::Threading::{
    CreateProcessAsUserW, WaitForSingleObject, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT,
    PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

pub const SERVICE_NAME: &str = "ProfilePulseService";
pub const SERVICE_DISPLAY_NAME: &str = "ProfilePulse 外设配置服务";
pub const SERVICE_DESCRIPTION: &str =
    "开机自动启动并在用户登录会话中拉起 ProfilePulse 外设自动切档托盘程序";

static SERVICE_STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
static SERVICE_STATUS_HANDLE_RAW: AtomicUsize = AtomicUsize::new(0);

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Query Windows service installation and runtime state (no admin privileges required).
pub fn query_service_status() -> String {
    let output = Command::new("sc.exe")
        .args(["query", SERVICE_NAME])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output();

    let Ok(out) = output else {
        return "unknown".to_string();
    };

    if !out.status.success() {
        return "notInstalled".to_string();
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    if stdout.contains("RUNNING") {
        "running".to_string()
    } else {
        "stopped".to_string()
    }
}

/// Request UAC elevation to install & start the Windows service via `--install-service`.
pub fn request_install_service_elevated() -> Result<(), String> {
    run_self_elevated("--install-service")
}

/// Request UAC elevation to stop & delete the Windows service via `--uninstall-service`.
pub fn request_uninstall_service_elevated() -> Result<(), String> {
    run_self_elevated("--uninstall-service")
}

fn run_self_elevated(arg: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {e}"))?;
    let exe_str = exe.to_string_lossy();
    let verb = to_wide("runas");
    let file = to_wide(&exe_str);
    let params = to_wide(arg);
    unsafe {
        let res = ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(params.as_ptr()),
            PCWSTR::null(),
            SW_HIDE,
        );
        if (res.0 as isize) <= 32 {
            return Err("请求管理员权限失败或已被用户取消".to_string());
        }
    }
    Ok(())
}

/// Executed when launched with `--install-service` (elevated).
pub fn install_and_start_service() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {e}"))?;
    let bin_path = format!("\"{}\" --service", exe.to_string_lossy());

    tracing::info!("Installing Windows service {SERVICE_NAME} -> {bin_path}");

    // Stop and delete any existing registration first so binPath is always up to date.
    let _ = Command::new("sc.exe")
        .args(["stop", SERVICE_NAME])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output();
    let _ = Command::new("sc.exe")
        .args(["delete", SERVICE_NAME])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output();
    std::thread::sleep(Duration::from_millis(300));

    let create_out = Command::new("sc.exe")
        .args([
            "create",
            SERVICE_NAME,
            "binPath=",
            &bin_path,
            "start=",
            "auto",
            "DisplayName=",
            SERVICE_DISPLAY_NAME,
        ])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .map_err(|e| format!("调用 sc.exe 失败: {e}"))?;

    if !create_out.status.success() {
        let err = String::from_utf8_lossy(&create_out.stdout);
        return Err(format!("注册 Windows 服务失败: {err}"));
    }

    let _ = Command::new("sc.exe")
        .args(["description", SERVICE_NAME, SERVICE_DESCRIPTION])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output();

    let start_out = Command::new("sc.exe")
        .args(["start", SERVICE_NAME])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .map_err(|e| format!("启动服务失败: {e}"))?;

    if !start_out.status.success() {
        let out_str = String::from_utf8_lossy(&start_out.stdout);
        tracing::warn!("sc start output: {out_str}");
    }

    tracing::info!("Windows service {SERVICE_NAME} installed and started.");
    Ok(())
}

/// Executed when launched with `--uninstall-service` (elevated).
pub fn uninstall_service() -> Result<(), String> {
    tracing::info!("Uninstalling Windows service {SERVICE_NAME}");
    let _ = Command::new("sc.exe")
        .args(["stop", SERVICE_NAME])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output();
    std::thread::sleep(Duration::from_millis(300));

    let del_out = Command::new("sc.exe")
        .args(["delete", SERVICE_NAME])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .map_err(|e| format!("调用 sc.exe 失败: {e}"))?;

    if !del_out.status.success() {
        let out_str = String::from_utf8_lossy(&del_out.stdout);
        return Err(format!("卸载 Windows 服务失败: {out_str}"));
    }

    tracing::info!("Windows service {SERVICE_NAME} uninstalled.");
    Ok(())
}

fn report_service_status(state: u32, exit_code: u32) {
    let raw = SERVICE_STATUS_HANDLE_RAW.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    let handle = SERVICE_STATUS_HANDLE(raw as *mut std::ffi::c_void);
    let controls = if state == SERVICE_RUNNING.0 {
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
    } else {
        0
    };
    let mut status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: windows::Win32::System::Services::SERVICE_STATUS_CURRENT_STATE(state),
        dwControlsAccepted: controls,
        dwWin32ExitCode: exit_code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: 0,
    };
    unsafe {
        let _ = SetServiceStatus(handle, &mut status);
    }
}

unsafe extern "system" fn service_ctrl_handler(control: u32) {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            SERVICE_STOP_REQUESTED.store(true, Ordering::SeqCst);
            report_service_status(SERVICE_STOP_PENDING.0, 0);
        }
        _ => {}
    }
}

/// Launch `ProfilePulse.exe --autostart` into the active interactive user desktop session
/// so tray icons, `SetWinEventHook`, and WebView2 work despite Session 0 service isolation.
fn launch_in_active_user_session() -> Option<HANDLE> {
    let exe = std::env::current_exe().ok()?;
    let cmd_str = format!("\"{}\" --autostart", exe.to_string_lossy());
    let mut cmd_w = to_wide(&cmd_str);
    let mut desktop_w = to_wide("winsta0\\default");

    unsafe {
        let session_id = WTSGetActiveConsoleSessionId();
        if session_id == 0xFFFF_FFFF {
            return None;
        }
        let mut user_token = HANDLE::default();
        if WTSQueryUserToken(session_id, &mut user_token).is_err() {
            return None;
        }

        let mut primary_token = HANDLE::default();
        let dup_ok = DuplicateTokenEx(
            user_token,
            TOKEN_ALL_ACCESS,
            None,
            SecurityIdentification,
            TokenPrimary,
            &mut primary_token,
        )
        .is_ok();
        let _ = CloseHandle(user_token);
        if !dup_ok {
            return None;
        }

        let mut env_block: *mut std::ffi::c_void = std::ptr::null_mut();
        let has_env = CreateEnvironmentBlock(&mut env_block, primary_token, false).is_ok();

        let si = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop_w.as_mut_ptr()),
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();

        let created = CreateProcessAsUserW(
            primary_token,
            PCWSTR::null(),
            PWSTR(cmd_w.as_mut_ptr()),
            None,
            None,
            false,
            CREATE_UNICODE_ENVIRONMENT,
            if has_env { Some(env_block) } else { None },
            PCWSTR::null(),
            &si,
            &mut pi,
        )
        .is_ok();

        if has_env && !env_block.is_null() {
            let _ = DestroyEnvironmentBlock(env_block);
        }
        let _ = CloseHandle(primary_token);

        if created {
            let _ = CloseHandle(pi.hThread);
            tracing::info!(
                "Service launched interactive ProfilePulse instance (pid={}, session={})",
                pi.dwProcessId,
                session_id
            );
            Some(pi.hProcess)
        } else {
            None
        }
    }
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    let name_w = to_wide(SERVICE_NAME);
    let Ok(handle) = RegisterServiceCtrlHandlerW(PCWSTR(name_w.as_ptr()), Some(service_ctrl_handler))
    else {
        return;
    };
    SERVICE_STATUS_HANDLE_RAW.store(handle.0 as usize, Ordering::SeqCst);
    report_service_status(SERVICE_START_PENDING.0, 0);
    report_service_status(SERVICE_RUNNING.0, 0);

    let mut child_proc: Option<HANDLE> = None;

    while !SERVICE_STOP_REQUESTED.load(Ordering::SeqCst) {
        if let Some(h) = child_proc {
            let wait = WaitForSingleObject(h, 1000);
            // WAIT_OBJECT_0 == 0 means the interactive process exited
            if wait.0 == 0 {
                let _ = CloseHandle(h);
                child_proc = None;
            }
        } else {
            child_proc = launch_in_active_user_session();
            if child_proc.is_none() {
                std::thread::sleep(Duration::from_secs(3));
            }
        }
    }

    if let Some(h) = child_proc {
        let _ = CloseHandle(h);
    }
    report_service_status(SERVICE_STOPPED.0, 0);
}

/// Entry point when started by Windows Service Control Manager (`--service`).
pub fn run_windows_service_dispatcher() -> Result<(), String> {
    let mut name_w = to_wide(SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name_w.as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR::null(),
            lpServiceProc: None,
        },
    ];
    unsafe {
        StartServiceCtrlDispatcherW(table.as_ptr())
            .map_err(|e| format!("StartServiceCtrlDispatcherW 失败: {e}"))
    }
}
