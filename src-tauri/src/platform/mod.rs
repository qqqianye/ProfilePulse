use crate::engine::ForegroundApp;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

pub mod mock;
#[cfg(target_os = "windows")]
pub mod windows;
#[cfg(target_os = "windows")]
pub mod windows_service;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningAppInfo {
    pub pid: u32,
    pub process_name: String,
    pub exe_path: String,
    pub window_title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictingDriverInfo {
    pub process_name: String,
    pub display_name: String,
    pub hint: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeSignal {
    MouseInput,
    DeviceChange,
    ConsoleDisconnected,
    SessionResumed,
}

/// Platform abstraction for event-driven foreground window observation.
pub trait ForegroundWatcher: Send + Sync {
    fn start(&self, tx: mpsc::UnboundedSender<ForegroundApp>) -> Result<(), String>;
    fn query_current_foreground(&self) -> Option<ForegroundApp>;
    fn stop(&self);
}

/// Platform abstraction for on-demand wireless wake monitoring (active ONLY when pending_action exists).
pub trait WakeMonitor: Send + Sync {
    fn start(&self, tx: mpsc::UnboundedSender<WakeSignal>) -> Result<(), String>;
    fn set_active(&self, active: bool);
    fn is_active(&self) -> bool;
    fn stop(&self);
}

/// Platform abstraction for enumerating running GUI apps and detecting conflicting processes.
pub trait SystemInspector: Send + Sync {
    fn list_running_apps(&self) -> Vec<RunningAppInfo>;
    fn detect_conflicting_drivers(&self, watch_list: &[String]) -> Vec<ConflictingDriverInfo>;
    fn open_directory(&self, path: &std::path::Path) -> Result<(), String>;
}

pub fn match_conflicting_process(
    process_name: &str,
    watch_list: &[String],
) -> Option<ConflictingDriverInfo> {
    let lower = process_name.trim().to_ascii_lowercase();
    if watch_list
        .iter()
        .any(|w| w.trim().to_ascii_lowercase() == lower)
    {
        Some(ConflictingDriverInfo {
            process_name: process_name.to_string(),
            display_name: process_name.to_string(),
            hint: "该进程在冲突提醒列表中，若同时管理同一外设可能互相覆盖配置。".to_string(),
        })
    } else {
        None
    }
}

pub fn create_default_platform() -> (
    std::sync::Arc<dyn ForegroundWatcher>,
    std::sync::Arc<dyn WakeMonitor>,
    std::sync::Arc<dyn SystemInspector>,
) {
    #[cfg(target_os = "windows")]
    {
        (
            std::sync::Arc::new(windows::WindowsForegroundWatcher::new()),
            std::sync::Arc::new(windows::WindowsWakeMonitor::new()),
            std::sync::Arc::new(windows::WindowsSystemInspector::new()),
        )
    }

    #[cfg(not(target_os = "windows"))]
    {
        (
            std::sync::Arc::new(mock::MockForegroundWatcher::new()),
            std::sync::Arc::new(mock::MockWakeMonitor::new()),
            std::sync::Arc::new(mock::MockSystemInspector::new()),
        )
    }
}
