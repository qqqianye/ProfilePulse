#![cfg(target_os = "windows")]

use std::ffi::{c_void, OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_CANNOT_ACCEPT_CTRL,
    ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_MARKED_FOR_DELETE, ERROR_SERVICE_NOT_ACTIVE,
    HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::{
    DuplicateTokenEx, GetTokenInformation, SecurityImpersonation, SetTokenInformation,
    TokenLinkedToken, TokenPrimary, TokenSessionId, TOKEN_ALL_ACCESS, TOKEN_LINKED_TOKEN,
};
use windows::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_DELETE_ON_CLOSE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTSGetActiveConsoleSessionId, WTSQueryUserToken,
};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceConfigW,
    QueryServiceStatus, RegisterServiceCtrlHandlerW, SetServiceStatus, StartServiceCtrlDispatcherW,
    StartServiceW, ENUM_SERVICE_TYPE, QUERY_SERVICE_CONFIGW, SC_HANDLE, SC_MANAGER_CONNECT,
    SC_MANAGER_CREATE_SERVICE, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_AUTO_START,
    SERVICE_CHANGE_CONFIG, SERVICE_CONFIG_DESCRIPTION, SERVICE_CONTINUE_PENDING,
    SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_DESCRIPTIONW, SERVICE_ERROR,
    SERVICE_ERROR_NORMAL, SERVICE_NO_CHANGE, SERVICE_PAUSED, SERVICE_PAUSE_PENDING,
    SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
    SERVICE_START_PENDING, SERVICE_START_TYPE, SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOP,
    SERVICE_STOPPED, SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
};
use windows::Win32::System::Threading::{
    CreateProcessAsUserW, GetExitCodeProcess, OpenProcess, WaitForSingleObject,
    CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, STARTUPINFOW,
};
use windows::Win32::UI::Shell::{
    ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
    SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

pub const SERVICE_NAME: &str = "ProfilePulseService";
pub const SERVICE_DISPLAY_NAME: &str = "ProfilePulse 外设配置服务";
pub const SERVICE_DESCRIPTION: &str =
    "开机自动启动并在用户登录会话中拉起 ProfilePulse 外设自动切档托盘程序";

const ELEVATED_WAIT_TIMEOUT_MS: u32 = 180_000;
const SERVICE_TRANSITION_TIMEOUT: Duration = Duration::from_secs(15);
const SERVICE_POLL_INTERVAL: Duration = Duration::from_millis(200);
const SERVICE_INSTALL_ACCESS: u32 = SERVICE_QUERY_STATUS
    | SERVICE_QUERY_CONFIG
    | SERVICE_CHANGE_CONFIG
    | SERVICE_START
    | SERVICE_STOP;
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

struct ServiceHandle(SC_HANDLE);

impl Drop for ServiceHandle {
    fn drop(&mut self) {
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

fn open_scm(access: u32) -> Result<ServiceHandle, String> {
    unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access) }
        .map(ServiceHandle)
        .map_err(|e| format!("无法打开 Windows 服务管理器: {e}"))
}

fn open_service(scm: &ServiceHandle, access: u32) -> windows::core::Result<ServiceHandle> {
    let name_w = to_wide(SERVICE_NAME);
    unsafe { OpenServiceW(scm.0, PCWSTR(name_w.as_ptr()), access) }.map(ServiceHandle)
}

fn read_service_status(service: &ServiceHandle) -> Result<SERVICE_STATUS, String> {
    let mut status = SERVICE_STATUS::default();
    unsafe { QueryServiceStatus(service.0, &mut status) }
        .map_err(|e| format!("无法查询 Windows 服务状态: {e}"))?;
    Ok(status)
}

/// Query Windows service installation and runtime state via Win32 SCM API (no admin privileges required).
pub fn query_service_status() -> String {
    let Ok(scm) = open_scm(SC_MANAGER_CONNECT) else {
        return "unknown".to_string();
    };
    match open_service(&scm, SERVICE_QUERY_STATUS) {
        Ok(service) => match read_service_status(&service) {
            Ok(status) if status.dwCurrentState == SERVICE_RUNNING => "running".to_string(),
            Ok(_) => "stopped".to_string(),
            Err(_) => "unknown".to_string(),
        },
        Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => {
            "notInstalled".to_string()
        }
        Err(_) => "unknown".to_string(),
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
    let verb = to_wide("runas");
    let file: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let params = to_wide(&format!("{arg} --silent-service-operation"));

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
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
            return Err(format!(
                "等待管理员操作超时（{} 秒），请刷新服务状态确认结果",
                ELEVATED_WAIT_TIMEOUT_MS / 1000
            ));
        }
        if wait != WAIT_OBJECT_0 {
            let _ = CloseHandle(sei.hProcess);
            return Err("等待管理员权限进程结束失败".to_string());
        }

        let mut exit_code = 0u32;
        let exit_result = GetExitCodeProcess(sei.hProcess, &mut exit_code);
        let _ = CloseHandle(sei.hProcess);
        exit_result.map_err(|e| format!("无法获取管理员操作的退出码: {e}"))?;

        if exit_code != 0 {
            return Err(format!(
                "管理员权限操作执行失败（退出码 {exit_code}），详情请查看运行日志"
            ));
        }
    }
    Ok(())
}

fn lock_service_operation() -> Result<std::fs::File, String> {
    let dir = protected_service_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("无法创建受保护服务目录 {}: {e}", dir.display()))?;

    // 同一时间只允许一个提权进程更新服务和程序文件，关闭文件句柄时自动清除锁文件。
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
        .open(dir.join(".service-operation"))
        .map_err(|e| format!("无法取得 Windows 服务操作锁: {e}"))
}

fn stop_service(service: &ServiceHandle) -> Result<(), String> {
    let deadline = Instant::now() + SERVICE_TRANSITION_TIMEOUT;
    let mut stop_sent = false;
    loop {
        let mut status = read_service_status(service)?;
        if status.dwCurrentState == SERVICE_STOPPED {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("等待 Windows 服务停止超时".to_string());
        }
        if !stop_sent && matches!(status.dwCurrentState, SERVICE_RUNNING | SERVICE_PAUSED) {
            match unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) } {
                Ok(()) => stop_sent = true,
                Err(e)
                    if e.code() == ERROR_SERVICE_NOT_ACTIVE.to_hresult()
                        || e.code() == ERROR_SERVICE_CANNOT_ACCEPT_CTRL.to_hresult() => {}
                Err(e) => return Err(format!("停止 Windows 服务失败: {e}")),
            }
        }
        std::thread::sleep(SERVICE_POLL_INTERVAL);
    }
}

fn start_service(service: &ServiceHandle) -> Result<(), String> {
    match unsafe { StartServiceW(service.0, None) } {
        Ok(()) => {}
        Err(e) if e.code() == ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => {}
        Err(e) => return Err(format!("启动 Windows 服务失败: {e}")),
    }

    let deadline = Instant::now() + SERVICE_TRANSITION_TIMEOUT;
    loop {
        let status = read_service_status(service)?;
        match status.dwCurrentState {
            SERVICE_RUNNING => return Ok(()),
            SERVICE_START_PENDING if Instant::now() < deadline => {
                std::thread::sleep(SERVICE_POLL_INTERVAL);
            }
            SERVICE_START_PENDING => return Err("等待 Windows 服务启动超时".to_string()),
            _ => {
                return Err(format!(
                    "Windows 服务启动失败（状态 {}，系统退出码 {}，服务退出码 {}）",
                    status.dwCurrentState.0,
                    status.dwWin32ExitCode,
                    status.dwServiceSpecificExitCode,
                ));
            }
        }
    }
}

fn wait_for_service_removal(scm: &ServiceHandle) -> Result<(), String> {
    let deadline = Instant::now() + SERVICE_TRANSITION_TIMEOUT;
    loop {
        match open_service(scm, SERVICE_QUERY_STATUS) {
            Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => return Ok(()),
            Err(e) if e.code() != ERROR_SERVICE_MARKED_FOR_DELETE.to_hresult() => {
                return Err(format!("无法确认 Windows 服务卸载结果: {e}"));
            }
            _ => {}
        }
        if Instant::now() >= deadline {
            return Err("等待 Windows 服务删除超时，请关闭打开服务属性的窗口后重试".to_string());
        }
        std::thread::sleep(SERVICE_POLL_INTERVAL);
    }
}

fn delete_service(scm: &ServiceHandle, service: ServiceHandle) -> Result<(), String> {
    stop_service(&service)?;
    match unsafe { DeleteService(service.0) } {
        Ok(()) => {}
        Err(e) if e.code() == ERROR_SERVICE_MARKED_FOR_DELETE.to_hresult() => {}
        Err(e) => return Err(format!("删除 Windows 服务失败: {e}")),
    }
    // SCM 在所有服务句柄关闭后才移除服务注册。
    drop(service);
    wait_for_service_removal(scm)
}

fn read_service_config(service: &ServiceHandle) -> Result<(Vec<u16>, SERVICE_START_TYPE), String> {
    // QueryServiceConfigW 的配置缓冲区上限为 8 KiB，用 usize 数组满足结构体对齐要求。
    let mut buffer = [0usize; 8192 / std::mem::size_of::<usize>()];
    let config = buffer.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
    let mut needed = 0;
    unsafe {
        QueryServiceConfigW(service.0, Some(config), 8192, &mut needed)
            .map_err(|e| format!("无法读取 Windows 服务配置: {e}"))?;
        let command = (*config).lpBinaryPathName.as_wide();
        let command = command.iter().copied().chain([0]).collect();
        Ok((command, (*config).dwStartType))
    }
}

fn update_service_config(
    service: &ServiceHandle,
    command: &[u16],
    start_type: SERVICE_START_TYPE,
) -> Result<(), String> {
    let none = PCWSTR::null();
    unsafe {
        ChangeServiceConfigW(
            service.0,
            ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
            start_type,
            SERVICE_ERROR(SERVICE_NO_CHANGE),
            PCWSTR(command.as_ptr()),
            none,
            None,
            none,
            none,
            none,
            none,
        )
    }
    .map_err(|e| format!("更新 Windows 服务配置失败: {e}"))
}

fn create_service(scm: &ServiceHandle, command: &[u16]) -> Result<ServiceHandle, String> {
    let name = to_wide(SERVICE_NAME);
    let display_name = to_wide(SERVICE_DISPLAY_NAME);
    let none = PCWSTR::null();
    unsafe {
        CreateServiceW(
            scm.0,
            PCWSTR(name.as_ptr()),
            PCWSTR(display_name.as_ptr()),
            SERVICE_INSTALL_ACCESS | DELETE.0,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            PCWSTR(command.as_ptr()),
            none,
            None,
            none,
            none,
            none,
        )
    }
    .map(ServiceHandle)
    .map_err(|e| format!("注册 Windows 服务失败: {e}"))
}

/// Executed when launched with `--install-service` (elevated).
pub fn install_and_start_service() -> Result<(), String> {
    let current_exe = std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {e}"))?;
    let target_exe = protected_service_exe_path();
    let old_exe = protected_service_old_exe_path();
    let staged_exe = protected_service_dir().join("ProfilePulse.exe.new");
    let _operation = lock_service_operation()?;
    let scm = open_scm(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
    let previous_installation = match open_service(&scm, SERVICE_INSTALL_ACCESS) {
        Ok(service) => {
            let config = read_service_config(&service)?;
            Some((service, config))
        }
        Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => None,
        Err(e) => return Err(format!("无法打开已有 Windows 服务: {e}")),
    };
    let command: Vec<u16> = std::iter::once(b'"' as u16)
        .chain(target_exe.as_os_str().encode_wide())
        .chain(to_wide("\" --service"))
        .collect();

    let mut created_service = None;
    let mut restart_previous = false;
    let mut saved_binary = false;
    let mut replaced_binary = false;
    let mut updated_config = false;
    let mut attempted_start = false;

    let result = (|| {
        let deploy_binary = !same_windows_path(&current_exe, &target_exe);
        if deploy_binary {
            // 先准备完整的新文件，复制失败时继续使用运行中的旧版本。
            std::fs::copy(&current_exe, &staged_exe)
                .map_err(|e| format!("无法将新版程序复制到受保护目录: {e}"))?;
        }

        if let Some((service, _)) = &previous_installation {
            let state = read_service_status(service)?.dwCurrentState;
            stop_service(service)?;
            restart_previous = matches!(
                state,
                SERVICE_RUNNING
                    | SERVICE_START_PENDING
                    | SERVICE_PAUSED
                    | SERVICE_PAUSE_PENDING
                    | SERVICE_CONTINUE_PENDING
            );
        }

        if deploy_binary {
            if target_exe
                .try_exists()
                .map_err(|e| format!("检查旧版程序失败: {e}"))?
            {
                if let Err(e) = std::fs::remove_file(&old_exe) {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        return Err(format!("清理上次升级的备份失败: {e}"));
                    }
                }
                std::fs::rename(&target_exe, &old_exe)
                    .map_err(|e| format!("备份旧版服务程序失败: {e}"))?;
                saved_binary = true;
            } else {
                saved_binary = old_exe
                    .try_exists()
                    .map_err(|e| format!("检查旧版备份失败: {e}"))?;
            }
            std::fs::rename(&staged_exe, &target_exe)
                .map_err(|e| format!("部署新版服务程序失败: {e}"))?;
            replaced_binary = true;
        }

        let service = if let Some((service, (previous_command, previous_start_type))) =
            &previous_installation
        {
            if *previous_command != command || *previous_start_type != SERVICE_AUTO_START {
                update_service_config(service, &command, SERVICE_AUTO_START)?;
                updated_config = true;
            }
            service
        } else {
            let service = created_service.insert(create_service(&scm, &command)?);
            let mut description = to_wide(SERVICE_DESCRIPTION);
            let description = SERVICE_DESCRIPTIONW {
                lpDescription: PWSTR(description.as_mut_ptr()),
            };
            unsafe {
                ChangeServiceConfig2W(
                    service.0,
                    SERVICE_CONFIG_DESCRIPTION,
                    Some((&description as *const SERVICE_DESCRIPTIONW).cast()),
                )
            }
            .map_err(|e| format!("设置 Windows 服务说明失败: {e}"))?;
            service
        };
        attempted_start = true;
        start_service(service)
    })();

    if let Err(error) = result {
        // 升级失败时先停下新版进程，再恢复服务配置、程序文件和原来的运行状态。
        let recovery = (|| {
            if let Some((service, (previous_command, previous_start_type))) = &previous_installation
            {
                if attempted_start {
                    stop_service(service)?;
                }
                if updated_config {
                    update_service_config(service, previous_command, *previous_start_type)?;
                }
            } else if let Some(service) = created_service.take() {
                delete_service(&scm, service)?;
            }
            if replaced_binary {
                std::fs::rename(&target_exe, &staged_exe)
                    .map_err(|e| format!("移出新版服务程序失败: {e}"))?;
            }
            if saved_binary {
                std::fs::rename(&old_exe, &target_exe)
                    .map_err(|e| format!("恢复旧版服务程序失败: {e}"))?;
            }
            if let Some((service, _)) = &previous_installation {
                if restart_previous {
                    start_service(service)?;
                }
            }
            Ok::<(), String>(())
        })();
        if recovery.is_ok() || !replaced_binary {
            let _ = std::fs::remove_file(&staged_exe);
        }
        return Err(match recovery {
            Ok(()) => error,
            Err(recovery_error) => format!("{error}；回滚失败: {recovery_error}"),
        });
    }

    tracing::info!(
        "Windows service {SERVICE_NAME} is running from {}",
        target_exe.display()
    );
    Ok(())
}

/// Executed when launched with `--uninstall-service` (elevated).
pub fn uninstall_service() -> Result<(), String> {
    let operation = lock_service_operation()?;
    let scm = open_scm(SC_MANAGER_CONNECT)?;
    match open_service(&scm, SERVICE_QUERY_STATUS | SERVICE_STOP | DELETE.0) {
        Ok(service) => delete_service(&scm, service)?,
        Err(e) if e.code() == ERROR_SERVICE_MARKED_FOR_DELETE.to_hresult() => {
            wait_for_service_removal(&scm)?;
        }
        Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => {}
        Err(e) => return Err(format!("无法打开待卸载的 Windows 服务: {e}")),
    }

    // 已退出的服务程序仍可能由托盘实例占用，注册删除后再尽量清理程序文件。
    let _ = std::fs::remove_file(protected_service_exe_path());
    let _ = std::fs::remove_file(protected_service_old_exe_path());
    let _ = std::fs::remove_file(protected_service_dir().join("ProfilePulse.exe.new"));
    drop(operation);
    let _ = std::fs::remove_dir(protected_service_dir());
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
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: windows::Win32::System::Services::SERVICE_STATUS_CURRENT_STATE(state),
        dwControlsAccepted: controls,
        dwWin32ExitCode: exit_code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: 0,
    };
    unsafe {
        let _ = SetServiceStatus(handle, &status);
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
            } else if wait == WAIT_TIMEOUT && WTSGetActiveConsoleSessionId() != proc_session {
                // 快速切换用户后不再等待原会话的托盘（保留其运行），转而为当前会话启动或接管实例。
                let _ = CloseHandle(h);
                child_proc = None;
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
