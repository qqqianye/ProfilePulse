use crate::config::{
    default_config_path, load_config_from_path, save_config_to_path, AppConfig,
};
use crate::engine::{
    match_rule, DebounceStateMachine, EngineDecision, ForegroundApp, SwitchLogBuffer,
    SwitchLogEntry, SwitchStatus, SwitchTarget,
};
use crate::hid::{DeviceRuntimeState, DispatchOutcome, HidDispatchManager, HidExecutor};
use crate::platform::{
    ConflictingDriverInfo, ForegroundWatcher, SystemInspector, WakeMonitor, WakeSignal,
};
use crate::sniffer::SnifferSession;
use chrono::Local;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc;

const WAKE_RETRY_MIN_INTERVAL_MS: u64 = 250;
const SWITCH_LOG_CAPACITY: usize = 200;
const VERIFY_WATCHDOG_DELAY_MS: u64 = 1_800;
pub const LOCK_DEFAULT_RULE_ID: &str = "__default__";

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn formatted_time() -> String {
    Local::now().format("%H:%M:%S%.3f").to_string()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeSnapshot {
    pub paused: bool,
    pub wake_monitor_active: bool,
    pub current_app: Option<ForegroundApp>,
    pub active_rule_name: String,
    pub active_rule_id: Option<String>,
    pub is_default_profile: bool,
    pub locked_rule_id: Option<String>,
    pub locked_rule_name: Option<String>,
    pub device_states: Vec<DeviceRuntimeState>,
    pub logs: Vec<SwitchLogEntry>,
    pub conflicting_drivers: Vec<ConflictingDriverInfo>,
}

/// Core runtime state, decoupled from any WebView window lifetime.
pub struct CoreRuntime {
    pub config_path: PathBuf,
    pub config: Mutex<AppConfig>,
    pub paused: AtomicBool,
    pub locked_rule_id: Mutex<Option<String>>,
    pub current_app: Mutex<Option<ForegroundApp>>,
    pub active_target: Mutex<Option<SwitchTarget>>,
    pub hid_manager: Mutex<HidDispatchManager>,
    pub logs: Mutex<SwitchLogBuffer>,
    pub sniffer: Mutex<SnifferSession>,
    pub hid_executor: Arc<dyn HidExecutor>,
    pub foreground_watcher: Arc<dyn ForegroundWatcher>,
    pub wake_monitor: Arc<dyn WakeMonitor>,
    pub system_inspector: Arc<dyn SystemInspector>,
}

impl CoreRuntime {
    pub fn new(
        hid_executor: Arc<dyn HidExecutor>,
        foreground_watcher: Arc<dyn ForegroundWatcher>,
        wake_monitor: Arc<dyn WakeMonitor>,
        system_inspector: Arc<dyn SystemInspector>,
    ) -> Self {
        let config_path = default_config_path();
        let config = match load_config_from_path(&config_path) {
            Ok(cfg) => {
                tracing::info!(
                    "Loaded config from {:?} ({} devices, {} rules)",
                    config_path,
                    cfg.devices.len(),
                    cfg.rules.len()
                );
                cfg
            }
            Err(e) => {
                tracing::warn!("Failed to load config at {:?}, using default: {e}", config_path);
                AppConfig::default()
            }
        };

        Self {
            config_path,
            config: Mutex::new(config),
            paused: AtomicBool::new(false),
            locked_rule_id: Mutex::new(None),
            current_app: Mutex::new(None),
            active_target: Mutex::new(None),
            hid_manager: Mutex::new(HidDispatchManager::new()),
            logs: Mutex::new(SwitchLogBuffer::new(SWITCH_LOG_CAPACITY)),
            sniffer: Mutex::new(SnifferSession::new()),
            hid_executor,
            foreground_watcher,
            wake_monitor,
            system_inspector,
        }
    }

    pub fn get_config(&self) -> AppConfig {
        self.config.lock().unwrap().clone()
    }

    pub fn update_config(&self, new_cfg: AppConfig) -> Result<(), String> {
        save_config_to_path(&self.config_path, &new_cfg).map_err(|e| {
            tracing::error!("Failed to save config to {:?}: {e}", self.config_path);
            e.to_string()
        })?;
        tracing::info!(
            "Saved config ({} devices, {} rules, debounce={}ms)",
            new_cfg.devices.len(),
            new_cfg.rules.len(),
            new_cfg.settings.fallback_debounce_ms
        );
        *self.config.lock().unwrap() = new_cfg;
        Ok(())
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
        tracing::info!("Auto-switching paused state changed -> {paused}");
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub fn get_locked_rule_id(&self) -> Option<String> {
        self.locked_rule_id.lock().unwrap().clone()
    }

    fn resolve_locked_target(&self, cfg: &AppConfig, locked_id: &str) -> Option<SwitchTarget> {
        if locked_id == LOCK_DEFAULT_RULE_ID {
            return Some(SwitchTarget {
                rule_id: None,
                rule_name: "默认配置".to_string(),
                is_default: true,
                bindings: cfg.default_bindings.clone(),
            });
        }
        cfg.rules
            .iter()
            .find(|r| r.id == locked_id)
            .map(|r| SwitchTarget {
                rule_id: Some(r.id.clone()),
                rule_name: r.name.clone(),
                is_default: false,
                bindings: r.bindings.clone(),
            })
    }

    pub fn set_locked_rule(&self, rule_id: Option<String>) -> Result<(), String> {
        let cfg = self.get_config();
        match rule_id {
            Some(id) => {
                let target = self
                    .resolve_locked_target(&cfg, &id)
                    .ok_or_else(|| format!("未找到要锁定的规则 '{id}'"))?;
                *self.locked_rule_id.lock().unwrap() = Some(id.clone());
                tracing::info!("Profile locked to '{}' ({id})", target.rule_name);
                let synthetic_app = ForegroundApp {
                    pid: 0,
                    process_name: "配置锁定".into(),
                    exe_path: String::new(),
                    window_title: None,
                    timestamp_ms: now_epoch_ms(),
                    is_transient: false,
                };
                self.execute_target(&synthetic_app, &target, Instant::now(), false);
            }
            None => {
                *self.locked_rule_id.lock().unwrap() = None;
                tracing::info!("Profile lock released; resuming automatic switching.");
                if !self.is_paused() {
                    self.resync_active_or_foreground(false);
                }
            }
        }
        Ok(())
    }

    pub fn resync_active_or_foreground(&self, force: bool) {
        let cfg = self.get_config();
        let started_at = Instant::now();
        if let Some(locked_id) = self.get_locked_rule_id() {
            if let Some(target) = self.resolve_locked_target(&cfg, &locked_id) {
                let app = ForegroundApp {
                    pid: 0,
                    process_name: if force { "系统恢复(锁定)".into() } else { "配置锁定".into() },
                    exe_path: String::new(),
                    window_title: None,
                    timestamp_ms: now_epoch_ms(),
                    is_transient: false,
                };
                self.execute_target(&app, &target, started_at, force);
                return;
            }
        }

        let fg = self
            .foreground_watcher
            .query_current_foreground()
            .filter(|a| !a.is_transient && !DebounceStateMachine::is_ignored(&cfg, &a.process_name))
            .or_else(|| self.current_app.lock().unwrap().clone());

        if let Some(app) = fg {
            *self.current_app.lock().unwrap() = Some(app.clone());
            let target = match_rule(&cfg, &app);
            self.execute_target(&app, &target, started_at, force);
        } else if force {
            let fallback_app = ForegroundApp {
                pid: 0,
                process_name: "系统恢复".into(),
                exe_path: String::new(),
                window_title: None,
                timestamp_ms: now_epoch_ms(),
                is_transient: false,
            };
            let target = SwitchTarget {
                rule_id: None,
                rule_name: "默认配置".to_string(),
                is_default: true,
                bindings: cfg.default_bindings.clone(),
            };
            self.execute_target(&fallback_app, &target, started_at, true);
        }
    }

    pub fn snapshot(&self) -> RuntimeSnapshot {
        let cfg = self.get_config();
        let target = self.active_target.lock().unwrap().clone();
        let locked_id = self.get_locked_rule_id();
        let locked_name = locked_id
            .as_deref()
            .and_then(|id| self.resolve_locked_target(&cfg, id))
            .map(|t| t.rule_name);

        let conflicts = if cfg.settings.conflict_warning_enabled {
            self.system_inspector
                .detect_conflicting_drivers(&cfg.settings.conflicting_processes)
        } else {
            Vec::new()
        };

        RuntimeSnapshot {
            paused: self.is_paused(),
            wake_monitor_active: self.wake_monitor.is_active(),
            current_app: self.current_app.lock().unwrap().clone(),
            active_rule_name: target
                .as_ref()
                .map(|t| t.rule_name.clone())
                .unwrap_or_else(|| "等待窗口切换".to_string()),
            active_rule_id: target.as_ref().and_then(|t| t.rule_id.clone()),
            is_default_profile: target.as_ref().map(|t| t.is_default).unwrap_or(true),
            locked_rule_id: locked_id,
            locked_rule_name: locked_name,
            device_states: self.hid_manager.lock().unwrap().snapshot(),
            logs: self.logs.lock().unwrap().list(),
            conflicting_drivers: conflicts,
        }
    }

    pub fn execute_target(
        &self,
        app: &ForegroundApp,
        target: &SwitchTarget,
        started_at: Instant,
        force: bool,
    ) {
        *self.active_target.lock().unwrap() = Some(target.clone());
        let cfg = self.get_config();
        let mut mgr = self.hid_manager.lock().unwrap();
        let mut logs = self.logs.lock().unwrap();

        for binding in &target.bindings {
            let Some(dev) = cfg
                .devices
                .iter()
                .find(|d| d.device_id == binding.device_id)
            else {
                tracing::warn!(
                    "Rule '{}' references missing device '{}'",
                    target.rule_name,
                    binding.device_id
                );
                continue;
            };
            let outcome =
                mgr.apply_action(dev, &binding.action_id, force, self.hid_executor.as_ref());
            let latency_ms = started_at.elapsed().as_secs_f64() * 1000.0;
            let (status, detail) = match outcome {
                DispatchOutcome::Applied {
                    transport,
                    packets_sent,
                } => {
                    tracing::info!(
                        "Switch applied: app={} rule={} device={} action={} transport={} packets={} force={} latency={:.2}ms",
                        app.process_name,
                        target.rule_name,
                        binding.device_id,
                        binding.action_id,
                        transport,
                        packets_sent,
                        force,
                        latency_ms
                    );
                    (
                        SwitchStatus::Applied,
                        Some(format!("{transport} · {packets_sent} 包")),
                    )
                }
                DispatchOutcome::SkippedIdempotent => (
                    SwitchStatus::SkippedIdempotent,
                    Some("状态一致，跳过重复发送".into()),
                ),
                DispatchOutcome::DeferredPending { reason } => {
                    tracing::warn!(
                        "Switch deferred (pending wake): device={} action={} reason={}",
                        binding.device_id,
                        binding.action_id,
                        reason
                    );
                    (
                        SwitchStatus::PendingSleep,
                        Some(format!("设备未就绪，已挂起等待唤醒：{reason}")),
                    )
                }
                DispatchOutcome::ActionMissing => {
                    tracing::warn!(
                        "Action '{}' missing on device '{}'",
                        binding.action_id,
                        binding.device_id
                    );
                    (
                        SwitchStatus::Failed,
                        Some(format!("动作 '{}' 不存在", binding.action_id)),
                    )
                }
            };
            logs.push(
                formatted_time(),
                app.process_name.clone(),
                target.rule_name.clone(),
                binding.device_id.clone(),
                binding.action_id.clone(),
                status,
                (latency_ms * 100.0).round() / 100.0,
                detail,
            );
        }

        let need_wake = mgr.has_pending();
        drop(mgr);
        self.wake_monitor.set_active(need_wake);
    }

    pub fn handle_wake_signal(&self, signal: WakeSignal) {
        if signal == WakeSignal::SessionResumed {
            tracing::info!(
                "Session unlocked or resumed from sleep; invalidating cached device states and re-applying profile."
            );
            self.hid_manager.lock().unwrap().invalidate_actual_states();
            self.resync_active_or_foreground(true);
            return;
        }

        let cfg = self.get_config();
        let now_ms = now_epoch_ms();
        let started_at = Instant::now();
        let mut mgr = self.hid_manager.lock().unwrap();
        let outcomes = mgr.retry_pending(
            &cfg.devices,
            self.hid_executor.as_ref(),
            now_ms,
            WAKE_RETRY_MIN_INTERVAL_MS,
        );
        let need_wake = mgr.has_pending();
        drop(mgr);

        if !outcomes.is_empty() {
            let mut logs = self.logs.lock().unwrap();
            let trigger_label = match signal {
                WakeSignal::MouseInput => "鼠标唤醒",
                WakeSignal::DeviceChange => "设备重连",
                WakeSignal::SessionResumed => "系统唤醒",
            };
            let latency_ms = (started_at.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
            for (device_id, action_id, outcome) in outcomes {
                match outcome {
                    DispatchOutcome::Applied { transport, .. } => {
                        tracing::info!(
                            "Wake retry succeeded: trigger={trigger_label} device={device_id} action={action_id} transport={transport} latency={latency_ms:.2}ms"
                        );
                        logs.push(
                            formatted_time(),
                            trigger_label.into(),
                            "休眠补切".into(),
                            device_id,
                            action_id,
                            SwitchStatus::WakeRetried,
                            latency_ms,
                            Some(format!("补切成功 ({transport})")),
                        );
                    }
                    DispatchOutcome::DeferredPending { reason } => {
                        tracing::debug!("Wake retry still pending for {device_id}: {reason}");
                    }
                    _ => {}
                }
            }
        }

        self.wake_monitor.set_active(need_wake);
    }

    pub fn start_background_loop(self: &Arc<Self>, app_handle: AppHandle) {
        let (fg_tx, mut fg_rx) = mpsc::unbounded_channel::<ForegroundApp>();
        let (wake_tx, mut wake_rx) = mpsc::unbounded_channel::<WakeSignal>();

        if let Err(e) = self.foreground_watcher.start(fg_tx) {
            tracing::error!("Failed to start foreground watcher: {e}");
        } else {
            tracing::info!("Foreground watcher started.");
        }
        if let Err(e) = self.wake_monitor.start(wake_tx) {
            tracing::error!("Failed to start wake monitor: {e}");
        } else {
            tracing::info!("Wake monitor initialized.");
        }

        let rt = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let mut debounce = DebounceStateMachine::new();
            let mut verify_deadline_ms: Option<u64> = None;
            let mut tick_interval = tokio::time::interval(Duration::from_millis(25));
            tick_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            loop {
                tokio::select! {
                    Some(app) = fg_rx.recv() => {
                        let started = Instant::now();
                        if !app.is_transient {
                            *rt.current_app.lock().unwrap() = Some(app.clone());
                        }
                        if rt.is_paused() || rt.get_locked_rule_id().is_some() {
                            debounce.clear_pending();
                            verify_deadline_ms = None;
                            let _ = app_handle.emit("runtime-updated", ());
                            continue;
                        }
                        let cfg = rt.get_config();
                        let now = now_epoch_ms();
                        match debounce.on_foreground_event(app, &cfg, now) {
                            EngineDecision::IgnoreTransient { process_name } => {
                                tracing::debug!("Ignored transient/system foreground: {process_name}");
                            }
                            EngineDecision::ApplyImmediately { app, target } => {
                                rt.execute_target(&app, &target, started, false);
                                verify_deadline_ms = Some(now.saturating_add(VERIFY_WATCHDOG_DELAY_MS));
                            }
                            EngineDecision::ScheduleFallback { deadline_ms, app, .. } => {
                                tracing::debug!("Scheduled fallback for {} at {}", app.process_name, deadline_ms);
                                verify_deadline_ms = Some(deadline_ms.saturating_add(VERIFY_WATCHDOG_DELAY_MS));
                            }
                        }
                        let _ = app_handle.emit("runtime-updated", ());
                    }
                    Some(sig) = wake_rx.recv() => {
                        if !rt.is_paused() {
                            rt.handle_wake_signal(sig);
                            let _ = app_handle.emit("runtime-updated", ());
                        }
                    }
                    _ = tick_interval.tick() => {
                        let now = now_epoch_ms();
                        if !rt.is_paused() && rt.get_locked_rule_id().is_none() {
                            if let Some(EngineDecision::ApplyImmediately { app, target }) =
                                debounce.poll_due_fallback(now)
                            {
                                let started = Instant::now();
                                rt.execute_target(&app, &target, started, false);
                                let _ = app_handle.emit("runtime-updated", ());
                            }

                            // One-shot post-switch verification watchdog (zero idle polling).
                            if let Some(deadline) = verify_deadline_ms {
                                if now >= deadline {
                                    verify_deadline_ms = None;
                                    let cfg = rt.get_config();
                                    if let Some(real_app) = rt.foreground_watcher.query_current_foreground() {
                                        if !real_app.is_transient
                                            && !DebounceStateMachine::is_ignored(&cfg, &real_app.process_name)
                                        {
                                            let expected_target = match_rule(&cfg, &real_app);
                                            let active_rule_id = rt
                                                .active_target
                                                .lock()
                                                .unwrap()
                                                .as_ref()
                                                .and_then(|t| t.rule_id.clone());
                                            let active_is_default = rt
                                                .active_target
                                                .lock()
                                                .unwrap()
                                                .as_ref()
                                                .map(|t| t.is_default)
                                                .unwrap_or(true);
                                            if expected_target.rule_id != active_rule_id
                                                || expected_target.is_default != active_is_default
                                            {
                                                tracing::info!(
                                                    "Post-switch watchdog corrected drift: foreground={} -> rule={}",
                                                    real_app.process_name,
                                                    expected_target.rule_name
                                                );
                                                *rt.current_app.lock().unwrap() = Some(real_app.clone());
                                                let started = Instant::now();
                                                rt.execute_target(&real_app, &expected_target, started, false);
                                                let _ = app_handle.emit("runtime-updated", ());
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        let completed = {
                            let mut sniffer = rt.sniffer.lock().unwrap();
                            let prev_phase = sniffer.phase().clone();
                            let done = sniffer.tick(now);
                            done.is_some() || sniffer.phase() != &prev_phase
                        };
                        if completed {
                            let _ = app_handle.emit("sniffer-updated", ());
                        }
                    }
                }
            }
        });
    }
}
