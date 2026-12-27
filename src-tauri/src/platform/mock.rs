use crate::engine::ForegroundApp;
use crate::platform::{
    ConflictingDriverInfo, ForegroundWatcher, RunningAppInfo, SystemInspector, WakeMonitor,
    WakeSignal,
};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tokio::sync::mpsc;

/// Mock foreground watcher used on non-Windows platforms and in unit tests.
pub struct MockForegroundWatcher {
    tx: Mutex<Option<mpsc::UnboundedSender<ForegroundApp>>>,
    last_app: Mutex<Option<ForegroundApp>>,
}

impl MockForegroundWatcher {
    pub fn new() -> Self {
        Self {
            tx: Mutex::new(None),
            last_app: Mutex::new(None),
        }
    }

    #[allow(dead_code)]
    pub fn emit(&self, app: ForegroundApp) {
        *self.last_app.lock().unwrap() = Some(app.clone());
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            let _ = tx.send(app);
        }
    }
}

impl Default for MockForegroundWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl ForegroundWatcher for MockForegroundWatcher {
    fn start(&self, tx: mpsc::UnboundedSender<ForegroundApp>) -> Result<(), String> {
        *self.tx.lock().unwrap() = Some(tx);
        Ok(())
    }

    fn query_current_foreground(&self) -> Option<ForegroundApp> {
        self.last_app.lock().unwrap().clone()
    }

    fn stop(&self) {
        *self.tx.lock().unwrap() = None;
    }
}

/// Mock on-demand wake monitor used on non-Windows platforms and in unit tests.
pub struct MockWakeMonitor {
    active: AtomicBool,
    tx: Mutex<Option<mpsc::UnboundedSender<WakeSignal>>>,
}

impl MockWakeMonitor {
    pub fn new() -> Self {
        Self {
            active: AtomicBool::new(false),
            tx: Mutex::new(None),
        }
    }

    #[allow(dead_code)]
    pub fn trigger(&self, signal: WakeSignal) {
        if self.active.load(Ordering::SeqCst) {
            if let Some(tx) = self.tx.lock().unwrap().as_ref() {
                let _ = tx.send(signal);
            }
        }
    }
}

impl Default for MockWakeMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl WakeMonitor for MockWakeMonitor {
    fn start(&self, tx: mpsc::UnboundedSender<WakeSignal>) -> Result<(), String> {
        *self.tx.lock().unwrap() = Some(tx);
        Ok(())
    }

    fn set_active(&self, active: bool) {
        self.active.store(active, Ordering::SeqCst);
    }

    fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    fn stop(&self) {
        self.active.store(false, Ordering::SeqCst);
        *self.tx.lock().unwrap() = None;
    }
}

pub struct MockSystemInspector;

impl MockSystemInspector {
    pub fn new() -> Self {
        Self
    }
}

impl Default for MockSystemInspector {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemInspector for MockSystemInspector {
    fn list_running_apps(&self) -> Vec<RunningAppInfo> {
        vec![
            RunningAppInfo {
                pid: 4120,
                process_name: "app_a.exe".into(),
                exe_path: r"C:\Apps\AppA\app_a.exe".into(),
                window_title: "Sample App A".into(),
            },
            RunningAppInfo {
                pid: 5312,
                process_name: "editor.exe".into(),
                exe_path: r"C:\Apps\Editor\editor.exe".into(),
                window_title: "Sample Editor".into(),
            },
        ]
    }

    fn detect_conflicting_drivers(&self, _watch_list: &[String]) -> Vec<ConflictingDriverInfo> {
        Vec::new()
    }

    fn open_directory(&self, path: &Path) -> Result<(), String> {
        let _ = std::fs::create_dir_all(path);
        #[cfg(target_os = "linux")]
        {
            let _ = std::process::Command::new("xdg-open").arg(path).spawn();
        }
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("open").arg(path).spawn();
        }
        Ok(())
    }
}
