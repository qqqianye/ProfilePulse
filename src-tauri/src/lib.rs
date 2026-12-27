pub mod commands;
pub mod config;
pub mod engine;
pub mod hid;
pub mod logger;
pub mod platform;
pub mod runtime;
pub mod sniffer;
pub mod webview_sniffer;

use crate::hid::HidApiExecutor;
use crate::platform::create_default_platform;
use crate::runtime::CoreRuntime;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_autostart::MacosLauncher;

const MAIN_WINDOW_LABEL: &str = "main";
const APP_ICON: Image<'static> = tauri::include_image!("icons/32x32.png");
static ALLOW_EXIT: AtomicBool = AtomicBool::new(false);

pub struct TrayPauseMenuState(pub Mutex<MenuItem<tauri::Wry>>);

pub fn sync_tray_pause_menu_text(app: &AppHandle, paused: bool) {
    let Some(state) = app.try_state::<TrayPauseMenuState>() else {
        return;
    };
    if let Ok(item) = state.0.lock() {
        let _ = item.set_text(if paused {
            "恢复自动切换"
        } else {
            "暂停自动切换"
        });
    };
}

pub fn request_app_exit(app: &AppHandle, runtime: &CoreRuntime) {
    ALLOW_EXIT.store(true, Ordering::SeqCst);
    runtime.foreground_watcher.stop();
    runtime.wake_monitor.stop();
    app.exit(0);
}

#[cfg(target_os = "windows")]
fn show_dialog(title: &str, message: &str, is_error: bool) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION, MB_OK,
    };

    let title_w: Vec<u16> = OsStr::new(title)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let msg_w: Vec<u16> = OsStr::new(message)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let icon = if is_error {
        MB_ICONERROR
    } else {
        MB_ICONINFORMATION
    };
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(msg_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            MB_OK | icon,
        );
    }
}

#[cfg(not(target_os = "windows"))]
fn show_dialog(title: &str, message: &str, _is_error: bool) {
    eprintln!("[{title}] {message}");
}

/// Dynamically construct (or focus) the main settings WebView window on demand.
/// When closed by the user, the window is genuinely destroyed to keep background overhead minimal.
pub fn open_or_focus_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
        tracing::info!("Focused existing main window.");
        return;
    }

    tracing::info!("Building main window...");
    let builder =
        WebviewWindowBuilder::new(app, MAIN_WINDOW_LABEL, WebviewUrl::App("index.html".into()))
            .title("ProfilePulse")
            .inner_size(1080.0, 720.0)
            .min_inner_size(920.0, 620.0)
            .maximizable(false)
            .visible(true)
            .focused(true)
            .center();

    match builder.icon(APP_ICON).and_then(|b| b.build()) {
        Ok(win) => {
            let win_for_events = win.clone();
            win.on_window_event(move |event| {
                if matches!(event, WindowEvent::Resized(_))
                    && win_for_events.is_minimized().unwrap_or(false)
                {
                    tracing::info!("Main window minimized; destroying window to tray.");
                    let w = win_for_events.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = w.destroy();
                    });
                }
            });
            let _ = win.show();
            let _ = win.set_focus();
            tracing::info!("Main window opened.");
        }
        Err(e) => {
            let err_msg = format!(
                "无法创建主窗口：{e}\n\n请确认系统已安装 Microsoft Edge WebView2 Runtime。"
            );
            tracing::error!("Failed to build main window: {e}");
            show_dialog("ProfilePulse 启动失败", &err_msg, true);
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    logger::init_logging();

    let args: Vec<String> = std::env::args().collect();

    // Handle Windows Service modes before initializing Tauri UI/tray.
    #[cfg(target_os = "windows")]
    {
        // 从设置页提权启动的子进程直接返回退出码，提示由主窗口统一显示。
        let silent = args.iter().any(|a| a == "--silent-service-operation");
        if args.iter().any(|a| a == "--service") {
            tracing::info!("Starting in Windows Service mode...");
            if let Err(e) = platform::windows_service::run_windows_service_dispatcher() {
                tracing::error!("Windows service dispatcher failed: {e}");
                std::process::exit(1);
            }
            return;
        }
        if args.iter().any(|a| a == "--install-service") {
            match platform::windows_service::install_and_start_service() {
                Ok(()) if silent => {}
                Ok(()) => show_dialog(
                    "ProfilePulse",
                    "Windows 服务已注册并启动，后续将在开机登录时自动运行。",
                    false,
                ),
                Err(e) => {
                    tracing::error!("Install service failed: {e}");
                    if !silent {
                        show_dialog("ProfilePulse 服务注册失败", &e, true);
                    }
                    std::process::exit(1);
                }
            }
            return;
        }
        if args.iter().any(|a| a == "--uninstall-service") {
            match platform::windows_service::uninstall_service() {
                Ok(()) if silent => {}
                Ok(()) => show_dialog("ProfilePulse", "Windows 服务已停止并卸载。", false),
                Err(e) => {
                    tracing::error!("Uninstall service failed: {e}");
                    if !silent {
                        show_dialog("ProfilePulse 服务卸载失败", &e, true);
                    }
                    std::process::exit(1);
                }
            }
            return;
        }
    }

    std::panic::set_hook(Box::new(|info| {
        let msg = format!("ProfilePulse 发生未预期错误：\n{info}");
        tracing::error!("PANIC: {info}");
        show_dialog("ProfilePulse 运行异常", &msg, true);
    }));

    tracing::info!("ProfilePulse starting (args={:?})", args);

    let (fg_watcher, wake_monitor, sys_inspector) = create_default_platform();
    let hid_executor = Arc::new(HidApiExecutor::new());
    let core_runtime = Arc::new(CoreRuntime::new(
        hid_executor,
        fg_watcher,
        wake_monitor,
        sys_inspector,
    ));

    let has_minimized_arg = args.iter().any(|a| a == "--minimized");
    let has_autostart_arg = args.iter().any(|a| a == "--autostart");
    let start_minimized_setting = core_runtime.get_config().settings.start_minimized;
    let started_silent = has_minimized_arg || (has_autostart_arg && start_minimized_setting);

    let runtime_for_setup = Arc::clone(&core_runtime);
    let runtime_for_tray = Arc::clone(&core_runtime);

    let app_result = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if argv
                .iter()
                .any(|a| a == "--autostart" || a == "--minimized")
            {
                tracing::info!(
                    "Second silent instance detected (argv={:?}); ignoring without stealing focus.",
                    argv
                );
                return;
            }
            // 从另一路径启动的通常是新版本。它会直接退出，必须提示用户先退出旧托盘，否则升级不会生效。
            let running = std::env::current_exe().ok().and_then(|p| std::fs::canonicalize(p).ok());
            let launched = argv.first().and_then(|p| std::fs::canonicalize(p).ok());
            if let (Some(running), Some(launched)) = (running, launched) {
                if running != launched {
                    tracing::warn!("Second instance from another path: {:?}", launched);
                    let msg = format!(
                        "ProfilePulse 已在运行：\n{}\n\n如需运行或注册新版本：\n{}\n请先在托盘菜单中选择「退出」，再重新启动新版本。",
                        running.display(),
                        launched.display()
                    );
                    std::thread::spawn(move || show_dialog("ProfilePulse", &msg, false));
                }
            }
            tracing::info!("Second instance detected; focusing main window.");
            open_or_focus_main_window(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--autostart"]),
        ))
        .plugin(tauri_plugin_dialog::init())
        .manage(core_runtime)
        .invoke_handler(tauri::generate_handler![
            commands::get_runtime_snapshot,
            commands::get_config,
            commands::set_paused,
            commands::set_locked_rule,
            commands::quit_app,
            commands::clear_logs,
            commands::export_logs_to_path,
            commands::get_windows_service_status,
            commands::install_windows_service,
            commands::uninstall_windows_service,
            commands::upsert_device,
            commands::delete_device,
            commands::upsert_rule,
            commands::delete_rule,
            commands::update_default_bindings,
            commands::update_settings,
            commands::merge_default_processes,
            commands::export_config_json,
            commands::import_config_json,
            commands::list_running_apps,
            commands::get_config_dir_path,
            commands::open_config_directory,
            commands::test_device_action,
            commands::retry_device_action,
            commands::test_raw_packets,
            commands::open_sniffer_browser,
            commands::close_sniffer_browser,
            commands::is_sniffer_browser_open,
            commands::sniffer_start_recording,
            commands::sniffer_reset,
            commands::sniffer_get_status,
            commands::sniffer_select_recent_packet,
        ])
        .setup(move |app| {
            let open_item = MenuItem::with_id(app, "open", "打开主界面", true, None::<&str>)?;
            let toggle_item =
                MenuItem::with_id(app, "toggle_pause", "暂停自动切换", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;

            let menu = Menu::with_items(app, &[&open_item, &toggle_item, &quit_item])?;

            app.manage(TrayPauseMenuState(Mutex::new(toggle_item)));
            let rt_menu = Arc::clone(&runtime_for_tray);

            TrayIconBuilder::new()
                .icon(APP_ICON)
                .tooltip("ProfilePulse - 外设配置自动切换")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(move |app, event| match event.id().as_ref() {
                    "open" => open_or_focus_main_window(app),
                    "toggle_pause" => {
                        let next_paused = !rt_menu.is_paused();
                        rt_menu.set_paused(next_paused);
                        sync_tray_pause_menu_text(app, next_paused);
                        let _ = app.emit("runtime-updated", ());
                    }
                    "quit" => {
                        tracing::info!("User selected Quit from tray menu.");
                        request_app_exit(app, &rt_menu);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        open_or_focus_main_window(tray.app_handle());
                    }
                })
                .build(app)?;
            tracing::info!("System tray icon initialized.");

            runtime_for_setup.start_background_loop(app.handle().clone());

            if !started_silent {
                open_or_focus_main_window(app.handle());
            }

            Ok(())
        })
        .build(tauri::generate_context!());

    let app = match app_result {
        Ok(app) => app,
        Err(e) => {
            let msg = format!("ProfilePulse 初始化失败：\n{e}");
            tracing::error!("Failed to build Tauri app: {e}");
            show_dialog("ProfilePulse 启动失败", &msg, true);
            return;
        }
    };

    app.run(|_app_handle, event| {
        let RunEvent::ExitRequested { api, .. } = event else {
            return;
        };
        if !ALLOW_EXIT.load(Ordering::SeqCst) {
            tracing::info!("Main window closed; keeping tray process resident.");
            api.prevent_exit();
        }
    });
}
