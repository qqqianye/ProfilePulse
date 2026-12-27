#![cfg(target_os = "windows")]

use std::ffi::{c_void, OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_SERVICE_DOES_NOT_EXIST, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::{
    DuplicateTokenEx, GetTokenInformation, SecurityImpersonation, SetTokenInformation,
    TokenLinkedToken, TokenPrimary, TokenSessionId, TOKEN_ALL_ACCESS, TOKEN_LINKED_TOKEN,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTSGetActiveConsoleSessionId, WTSQueryUserToken,
};
use windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
    RegisterServiceCtrlHandlerW, SetServiceStatus, StartServiceCtrlDispatcherW, SC_MANAGER_CONNECT,
    SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW,
    SERVICE_WIN32_OWN_PROCESS,
};
use windows::Win32::System::Threading::{
    CreateProcessAsUserW, GetExitCodeProcess, OpenProcess, WaitForSingleObject, CREATE_NO_WINDOW,
    CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, STARTUPINFOW,
};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

pub const SERVICE_NAME: &str = "ProfilePulseService";
pub const SERVICE_DISPLAY_NAME: &str = "ProfilePulse 外设配置服务";
pub const SERVICE_DESCRIPTION: &str =
    "开机自动启动并在用户登录会话中拉起 ProfilePulse 外设自动切档托盘程序";

const ELEVATED_WAIT_TIMEOUT_MS: u32 = 15_000;
const MIN_POLL_INTERVAL_SECS: u64 = 3;
const CRASH_BACKOFF_SECS: u64 = 5;

static SERVICE_STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
static SERVICE_STATUS_HANDLE_RAW: AtomicUsize = AtomicUsize::new(0);

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn protected_service_dir() -> PathBuf {
    std::env::var_os("ProgramFiles")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"))
        .join("ProfilePulse")
}

fn protected_service_exe_path() -> PathBuf {
    protected_service_dir().join("ProfilePulse.exe")
}

fn protected_service_old_exe_path() -> PathBuf {
    protected_service_dir().join("ProfilePulse.exe.old")
}

fn same_windows_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        std::fs::canonicalize(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .to_string_lossy()
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

fn sleep_interruptible(total: Duration) {
    let step = Duration::from_millis(250);
    let mut elapsed = Duration::ZERO;
    while elapsed < total && !SERVICE_STOP_REQUESTED.load(Ordering::SeqCst) {
        let remain = total.saturating_sub(elapsed);
        let chunk = remain.min(step);
        std::thread::sleep(chunk);
        elapsed += chunk;
    }
}

/// Query Windows service installation and runtime state via Win32 SCM API (no admin privileges required).
pub fn query_service_status() -> String {
    let name_w = to_wide(SERVICE_NAME);
    unsafe {
        let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) else {
            return "unknown".to_string();
        };
        let svc = match OpenServiceW(scm, PCWSTR(name_w.as_ptr()), SERVICE_QUERY_STATUS) {
            Ok(h) => h,
            Err(err) => {
                let _ = CloseServiceHandle(scm);
                if err.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() {
                    return "notInstalled".to_string();
                }
                return "unknown".to_string();
            }
        };

        let mut status = SERVICE_STATUS::default();
        let query_res = QueryServiceStatus(svc, &mut status);
        let _ = CloseServiceHandle(svc);
        let _ = CloseServiceHandle(scm);

        match query_res {
            Ok(()) => {
                if status.dwCurrentState == SERVICE_RUNNING {
                    "running".to_string()
                } else {
                    "stopped".to_string()
                }
            }
            Err(_) => "unknown".to_string(),
        }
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

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };

    unsafe {
        if ShellExecuteExW(&mut sei).is_err() {
            return Err("请求管理员权限失败或已被用户取消".to_string());
        }
        if sei.hProcess.is_invalid() {
            return Err("无法跟踪提权进程执行状态".to_string());
        }

        let wait = WaitForSingleObject(sei.hProcess, ELEVATED_WAIT_TIMEOUT_MS);
        if wait == WAIT_TIMEOUT {
            let _ = CloseHandle(sei.hProcess);
            return Err("等待管理员权限操作超时（15 秒），请刷新服务状态确认结果".to_string());
        }
        if wait != WAIT_OBJECT_0 {
            let _ = CloseHandle(sei.hProcess);
            return Err("等待管理员权限进程结束失败".to_string());
        }

        let mut exit_code = 1u32;
        let got_code = GetExitCodeProcess(sei.hProcess, &mut exit_code).is_ok();
        let _ = CloseHandle(sei.hProcess);

        if !got_code || exit_code != 0 {
            return Err(format!(
                "管理员权限操作执行失败（退出码 {exit_code}），详情请查看运行日志"
            ));
        }
    }
    Ok(())
}

fn deploy_protected_binary(current_exe: &Path, target_exe: &Path, old_exe: &Path) -> Result<(), String> {
    let Err(copy_err) = std::fs::copy(current_exe, target_exe) else {
        return Ok(());
    };
    if !target_exe.exists() {
        return Err(format!(
            "无法复制程序到受保护目录 {}: {copy_err}",
            target_exe.display()
        ));
    }

    // Windows allows renaming an in-use executable out of the way so the new
    // binary can be copied into place without requiring the tray process to exit.
    let _ = std::fs::remove_file(old_exe);
    std::fs::rename(target_exe, old_exe).map_err(|rename_err| {
        format!(
            "无法覆盖受保护目录中的程序 {}（复制失败: {copy_err}；重命名旧文件失败: {rename_err}）",
            target_exe.display()
        )
    })?;
    if let Err(retry_err) = std::fs::copy(current_exe, target_exe) {
        let _ = std::fs::rename(old_exe, target_exe);
        return Err(format!(
            "无法复制程序到受保护目录 {}: {retry_err}",
            target_exe.display()
        ));
    }
    Ok(())
}

/// Executed when launched with `--install-service` (elevated).
/// Deploys the executable to `%ProgramFiles%\ProfilePulse\ProfilePulse.exe` (admin-ACL protected)
/// before registering the SYSTEM service to prevent CWE-732 local privilege escalation.
pub fn install_and_start_service() -> Result<(), String> {
    let current_exe = std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {e}"))?;
    let target_dir = protected_service_dir();
    let target_exe = protected_service_exe_path();
    let old_exe = protected_service_old_exe_path();

    // Stop and delete any existing registration first so the service process releases target_exe.
    let _ = Command::new("sc.exe")
        .args(["stop", SERVICE_NAME])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output();
    let _ = Command::new("sc.exe")
        .args(["delete", SERVICE_NAME])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output();
    std::thread::sleep(Duration::from_millis(500));

    std::fs::create_dir_all(&target_dir)
        .map_err(|e| format!("无法创建受保护服务目录 {}: {e}", target_dir.display()))?;

    // Clean up any stale backup binary from a previous hot-replace.
    let _ = std::fs::remove_file(&old_exe);

    if !same_windows_path(&current_exe, &target_exe) {
        deploy_protected_binary(&current_exe, &target_exe, &old_exe)?;
    }

    let bin_path = format!("\"{}\" --service", target_exe.to_string_lossy());
    tracing::info!("Installing Windows service {SERVICE_NAME} -> {bin_path}");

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
    std::thread::sleep(Duration::from_millis(500));

    let del_out = Command::new("sc.exe")
        .args(["delete", SERVICE_NAME])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .map_err(|e| format!("调用 sc.exe 失败: {e}"))?;

    if !del_out.status.success() {
        let out_str = String::from_utf8_lossy(&del_out.stdout);
        return Err(format!("卸载 Windows 服务失败: {out_str}"));
    }

    // Best-effort cleanup of deployed binaries and empty directory (ignore in-use errors).
    let target_exe = protected_service_exe_path();
    let old_exe = protected_service_old_exe_path();
    let target_dir = protected_service_dir();
    let _ = std::fs::remove_file(&target_exe);
    let _ = std::fs::remove_file(&old_exe);
    let _ = std::fs::remove_dir(&target_dir);

    tracing::info!("Windows service {SERVICE_NAME} uninstalled.");
    Ok(())
}

fn report_service_status(state: u32, exit_code: u32) {
    let raw = SERVICE_STATUS_HANDLE_RAW.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    let handle = SERVICE_STATUS_HANDLE(raw as *mut c_void);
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
    if control == SERVICE_CONTROL_STOP || control == SERVICE_CONTROL_SHUTDOWN {
        SERVICE_STOP_REQUESTED.store(true, Ordering::SeqCst);
        report_service_status(SERVICE_STOP_PENDING.0, 0);
    }
}

/// Find an already-running `profilepulse.exe` in `target_session_id` (excluding this service PID)
/// and return a handle with `SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION` so the service can
/// attach and wait instead of spawning duplicate instances.
fn find_running_profilepulse_in_session(target_session_id: u32) -> Option<HANDLE> {
    let self_pid = std::process::id();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return None;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut matched_handle = None;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let pid = entry.th32ProcessID;
                if pid != 0 && pid != self_pid {
                    let nul = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let name = OsString::from_wide(&entry.szExeFile[..nul])
                        .to_string_lossy()
                        .into_owned();
                    let mut proc_session = u32::MAX;
                    let in_target_session = name.eq_ignore_ascii_case("profilepulse.exe")
                        && ProcessIdToSessionId(pid, &mut proc_session).is_ok()
                        && proc_session == target_session_id;
                    let opened = if in_target_session {
                        OpenProcess(
                            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                            false,
                            pid,
                        )
                        .ok()
                    } else {
                        None
                    };
                    if let Some(h) = opened {
                        tracing::info!(
                            "Attached to existing ProfilePulse instance (pid={}, session={})",
                            pid,
                            target_session_id
                        );
                        matched_handle = Some(h);
                        break;
                    }
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        matched_handle
    }
}

/// Obtain a primary token for `user_token`, preferring its linked elevated token (`TokenLinkedToken`)
/// when the logged-in user is an administrator so the desktop tray process runs at High Integrity
/// and can receive `WM_INPUT` even when elevated games are in the foreground.
unsafe fn duplicate_best_primary_token(user_token: HANDLE, session_id: u32) -> Option<HANDLE> {
    let mut linked = TOKEN_LINKED_TOKEN::default();
    let mut ret_len = 0u32;
    let has_linked = GetTokenInformation(
        user_token,
        TokenLinkedToken,
        Some(&mut linked as *mut TOKEN_LINKED_TOKEN as *mut c_void),
        std::mem::size_of::<TOKEN_LINKED_TOKEN>() as u32,
        &mut ret_len,
    )
    .is_ok()
        && !linked.LinkedToken.is_invalid();

    let mut primary_token = HANDLE::default();
    let mut got_primary = false;

    if has_linked {
        got_primary = DuplicateTokenEx(
            linked.LinkedToken,
            TOKEN_ALL_ACCESS,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut primary_token,
        )
        .is_ok();
        let _ = CloseHandle(linked.LinkedToken);
    }

    if !got_primary {
        got_primary = DuplicateTokenEx(
            user_token,
            TOKEN_ALL_ACCESS,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut primary_token,
        )
        .is_ok();
    }

    if !got_primary {
        return None;
    }

    let _ = SetTokenInformation(
        primary_token,
        TokenSessionId,
        &session_id as *const u32 as *const c_void,
        std::mem::size_of::<u32>() as u32,
    );
    Some(primary_token)
}

/// Launch `ProfilePulse.exe --autostart` into the active interactive user desktop session
/// so tray icons, `SetWinEventHook`, and WebView2 work despite Session 0 service isolation.
fn launch_in_active_user_session(session_id: u32) -> Option<HANDLE> {
    let exe = std::env::current_exe().ok()?;
    let cmd_str = format!("\"{}\" --autostart", exe.to_string_lossy());
    let mut cmd_w = to_wide(&cmd_str);
    let mut desktop_w = to_wide("winsta0\\default");

    unsafe {
        let mut user_token = HANDLE::default();
        if WTSQueryUserToken(session_id, &mut user_token).is_err() {
            return None;
        }

        let primary_token = duplicate_best_primary_token(user_token, session_id);
        let _ = CloseHandle(user_token);
        let primary_token = primary_token?;

        let mut env_block: *mut c_void = std::ptr::null_mut();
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
    let Ok(handle) =
        RegisterServiceCtrlHandlerW(PCWSTR(name_w.as_ptr()), Some(service_ctrl_handler))
    else {
        return;
    };
    SERVICE_STATUS_HANDLE_RAW.store(handle.0 as usize, Ordering::SeqCst);
    report_service_status(SERVICE_START_PENDING.0, 0);
    report_service_status(SERVICE_RUNNING.0, 0);

    let mut child_proc: Option<(HANDLE, u32)> = None;
    let mut stopped_session_id: Option<u32> = None;

    while !SERVICE_STOP_REQUESTED.load(Ordering::SeqCst) {
        if let Some((h, proc_session)) = child_proc {
            let wait = WaitForSingleObject(h, 1000);
            if wait == WAIT_OBJECT_0 {
                let mut exit_code = 1u32;
                let got_code = GetExitCodeProcess(h, &mut exit_code).is_ok();
                let _ = CloseHandle(h);
                child_proc = None;

                if got_code && exit_code == 0 {
                    tracing::info!(
                        "Interactive ProfilePulse exited cleanly (session={}); pausing respawn for this session.",
                        proc_session
                    );
                    stopped_session_id = Some(proc_session);
                    sleep_interruptible(Duration::from_secs(MIN_POLL_INTERVAL_SECS));
                } else {
                    tracing::warn!(
                        "Interactive ProfilePulse exited unexpectedly (code={:?}, session={}); backing off {}s.",
                        if got_code { Some(exit_code) } else { None },
                        proc_session,
                        CRASH_BACKOFF_SECS
                    );
                    sleep_interruptible(Duration::from_secs(CRASH_BACKOFF_SECS));
                }
            } else if wait != WAIT_TIMEOUT {
                let _ = CloseHandle(h);
                child_proc = None;
                sleep_interruptible(Duration::from_secs(CRASH_BACKOFF_SECS));
            }
        } else {
            let session_id = WTSGetActiveConsoleSessionId();
            if session_id == 0xFFFF_FFFF {
                sleep_interruptible(Duration::from_secs(MIN_POLL_INTERVAL_SECS));
                continue;
            }

            if stopped_session_id == Some(session_id) {
                sleep_interruptible(Duration::from_secs(MIN_POLL_INTERVAL_SECS));
                continue;
            }
            if stopped_session_id.is_some() {
                stopped_session_id = None;
            }

            if let Some(existing) = find_running_profilepulse_in_session(session_id) {
                child_proc = Some((existing, session_id));
            } else if let Some(launched) = launch_in_active_user_session(session_id) {
                child_proc = Some((launched, session_id));
            } else {
                sleep_interruptible(Duration::from_secs(MIN_POLL_INTERVAL_SECS));
            }
        }
    }

    if let Some((h, _)) = child_proc {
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
