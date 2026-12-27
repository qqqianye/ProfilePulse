use crate::config::{
    default_config_path, load_config_from_path, save_config_to_path, AppConfig, DeviceConfig,
    HidMatcher, HidMatcherKey, HidPacket, RuleBinding, LOCK_DEFAULT_RULE_ID,
};
use crate::engine::{
    match_rule, DebounceStateMachine, EngineDecision, ForegroundApp, SwitchLogBuffer,
    SwitchLogEntry, SwitchStatus, SwitchTarget,
};
use crate::hid::{
    DeviceRuntimeState, DispatchOutcome, HidDispatchManager, HidError, HidExecutor, PrepareDispatch,
};
use crate::platform::{
    ConflictingDriverInfo, ForegroundWatcher, SystemInspector, WakeMonitor, WakeSignal,
};
use crate::sniffer::SnifferSession;
use chrono::Local;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, Mutex as AsyncMutex, Notify, OwnedMutexGuard};

const WAKE_RETRY_MIN_INTERVAL_MS: u64 = 250;
const SWITCH_LOG_CAPACITY: usize = 200;
const VERIFY_WATCHDOG_DELAY_MS: u64 = 1_800;
const SNIFFER_TIMER_STEP_MS: u64 = 50;
const CONFLICT_CACHE_TTL: Duration = Duration::from_secs(3);

pub(crate) fn now_epoch_ms() -> u64 {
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
    conflict_cache: Mutex<Option<(Instant, Vec<ConflictingDriverInfo>)>>,
    loop_wake: Arc<Notify>,
    needs_sync: AtomicBool,
    device_locks: Mutex<HashMap<HidMatcherKey, Weak<AsyncMutex<()>>>>,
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
                if config_path.exists() {
                    let backup_name = format!("config.json.corrupt.{}.bak", now_epoch_ms());
                    let backup_path = config_path.with_file_name(backup_name);
                    match std::fs::copy(&config_path, &backup_path) {
                        Ok(_) => tracing::error!(
                            "Failed to load config at {:?}: {e}; backed up corrupt file to {:?} before using default",
                            config_path,
                            backup_path
                        ),
                        Err(copy_err) => tracing::error!(
                            "Failed to load config at {:?}: {e}; also failed to back up corrupt file to {:?}: {copy_err}",
                            config_path,
                            backup_path
                        ),
                    }
                } else {
                    tracing::warn!(
                        "Failed to load config at {:?}, using default: {e}",
                        config_path
                    );
                }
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
            conflict_cache: Mutex::new(None),
            loop_wake: Arc::new(Notify::new()),
            needs_sync: AtomicBool::new(false),
            device_locks: Mutex::new(HashMap::new()),
        }
    }

    pub fn notify_loop_wake(&self) {
        self.loop_wake.notify_one();
    }

    pub fn invalidate_conflict_cache(&self) {
        *self.conflict_cache.lock().unwrap() = None;
    }

    pub fn sync_wake_monitor(&self) {
        let manager = self.hid_manager.lock().unwrap();
        self.wake_monitor
            .set_active(!self.is_paused() && manager.has_pending());
    }

    pub fn get_config(&self) -> AppConfig {
        self.config.lock().unwrap().clone()
    }

    /// Atomically read, mutate, and persist `config.json` under the config lock
    /// to eliminate concurrent read-modify-write lost updates.
    pub fn mutate_config<F, R>(&self, mutator: F) -> Result<(AppConfig, R), String>
    where
        F: FnOnce(&mut AppConfig) -> Result<R, String>,
    {
        let mut guard = self.config.lock().unwrap();
        let mut candidate = guard.clone();
        let ret = mutator(&mut candidate)?;

        save_config_to_path(&self.config_path, &candidate).map_err(|e| {
            tracing::error!("Failed to save config to {:?}: {e}", self.config_path);
            e.to_string()
        })?;

        let conflicts_changed =
            candidate.settings.conflicting_processes != guard.settings.conflicting_processes;
        tracing::info!(
            "Saved config ({} devices, {} rules, debounce={}ms)",
            candidate.devices.len(),
            candidate.rules.len(),
            candidate.settings.fallback_debounce_ms
        );
        *guard = candidate.clone();
        drop(guard);

        if conflicts_changed {
            self.invalidate_conflict_cache();
        }
        Ok((candidate, ret))
    }

    pub fn set_paused(&self, paused: bool) {
        if self.paused.swap(paused, Ordering::SeqCst) == paused {
            return;
        }
        if paused {
            self.sync_wake_monitor();
            self.notify_loop_wake();
        } else {
            // 暂停期间设备可能重连或重置，恢复时重新应用当前配置。
            self.hid_manager.lock().unwrap().invalidate_actual_states();
            self.request_sync();
        }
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
            .find(|r| r.id == locked_id && !r.bindings.is_empty())
            .map(|r| SwitchTarget {
                rule_id: Some(r.id.clone()),
                rule_name: r.name.clone(),
                is_default: false,
                bindings: r.bindings.clone(),
            })
    }

    // 配置变更、锁定和恢复都交给拥有防抖计时器的后台循环处理。
    fn request_sync(&self) {
        self.needs_sync.store(true, Ordering::SeqCst);
        self.notify_loop_wake();
    }

    pub fn sync_after_config_mutation(&self) {
        let cfg = self.get_config();
        let mut locked = self.locked_rule_id.lock().unwrap();
        if locked
            .as_deref()
            .is_some_and(|id| self.resolve_locked_target(&cfg, id).is_none())
        {
            *locked = None;
        }
        drop(locked);
        if self.is_paused() {
            *self.active_target.lock().unwrap() = None;
            self.hid_manager.lock().unwrap().retain_pending_for(&[]);
        } else {
            self.request_sync();
        }
    }

    pub fn set_locked_rule(&self, rule_id: Option<String>) -> Result<(), String> {
        if let Some(id) = rule_id.as_deref() {
            self.resolve_locked_target(&self.get_config(), id)
                .ok_or_else(|| format!("找不到可锁定的规则「{id}」"))?;
        }
        tracing::info!("Profile lock changed: {rule_id:?}");
        *self.locked_rule_id.lock().unwrap() = rule_id;
        self.request_sync();
        Ok(())
    }

    fn get_cached_conflicting_drivers(&self, watch_list: &[String]) -> Vec<ConflictingDriverInfo> {
        {
            let cache = self.conflict_cache.lock().unwrap();
            if let Some((_, list)) = cache
                .as_ref()
                .filter(|(captured_at, _)| captured_at.elapsed() < CONFLICT_CACHE_TTL)
            {
                return list.clone();
            }
        }
        let fresh = self.system_inspector.detect_conflicting_drivers(watch_list);
        *self.conflict_cache.lock().unwrap() = Some((Instant::now(), fresh.clone()));
        fresh
    }

    pub fn snapshot(&self) -> RuntimeSnapshot {
        let cfg = self.get_config();
        let target = self.active_target.lock().unwrap().clone();
        let locked_id = self.get_locked_rule_id();
        let locked_name = locked_id
            .as_deref()
            .and_then(|id| self.resolve_locked_target(&cfg, id))
            .map(|t| t.rule_name);

        let conflicts = self.get_cached_conflicting_drivers(&cfg.settings.conflicting_processes);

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

    // 原始测试也按接口排队。多个连接方式统一排序加锁，避免同时写同一设备或相互等待。
    async fn lock_interfaces(
        &self,
        matchers: &[HidMatcher],
        wake: bool,
    ) -> Option<Vec<OwnedMutexGuard<()>>> {
        let mut keys: Vec<_> = matchers.iter().filter_map(|m| m.key().ok()).collect();
        keys.sort_unstable();
        keys.dedup();
        let mut guards = Vec::with_capacity(keys.len());
        for key in keys {
            let lock = {
                let mut locks = self.device_locks.lock().unwrap();
                locks.retain(|_, lock| lock.strong_count() > 0);
                locks.get(&key).and_then(Weak::upgrade).unwrap_or_else(|| {
                    let lock = Arc::new(AsyncMutex::new(()));
                    locks.insert(key, Arc::downgrade(&lock));
                    lock
                })
            };
            // 已有发送在进行时跳过本次鼠标唤醒，防止补发任务不断积压。
            guards.push(if wake {
                lock.try_lock_owned().ok()?
            } else {
                lock.lock_owned().await
            });
        }
        Some(guards)
    }

    async fn send_packets(
        &self,
        generation: u32,
        matchers: Vec<HidMatcher>,
        packets: Vec<HidPacket>,
    ) -> Result<crate::hid::HidSendStats, HidError> {
        let executor = Arc::clone(&self.hid_executor);
        tokio::task::spawn_blocking(move || executor.send_packets(generation, &matchers, &packets))
            .await
            .map_err(|e| HidError::Io(e.to_string()))?
    }

    // 单次试发不改变目标和补发队列。即使中途出错，设备也可能已经收到部分报文。
    pub async fn test_packets(
        &self,
        matchers: Vec<HidMatcher>,
        packets: Vec<HidPacket>,
    ) -> Result<crate::hid::HidSendStats, HidError> {
        let generation = self
            .hid_executor
            .active_console_generation()
            .ok_or(HidError::SessionChanged)?;
        let _guards = self.lock_interfaces(&matchers, false).await;
        let keys: Vec<_> = matchers.iter().filter_map(|m| m.key().ok()).collect();
        let result = self.send_packets(generation, matchers, packets).await;
        let cfg = self.config.lock().unwrap();
        let mut mgr = self.hid_manager.lock().unwrap();
        for dev in &cfg.devices {
            if dev
                .matchers
                .iter()
                .any(|m| m.key().is_ok_and(|key| keys.contains(&key)))
            {
                mgr.invalidate_device_actual(&dev.device_id);
            }
        }
        result
    }

    pub async fn dispatch_single_action(
        &self,
        dev: &DeviceConfig,
        action_id: &str,
        force: bool,
        wake: bool,
    ) -> Option<DispatchOutcome> {
        let generation = self.hid_executor.active_console_generation()?;
        let _guards = self.lock_interfaces(&dev.matchers, wake).await?;
        let is_current = |target: &Option<SwitchTarget>, cfg: &AppConfig| {
            !self.needs_sync.load(Ordering::SeqCst)
                && self.hid_executor.active_console_generation() == Some(generation)
                && (!self.is_paused() || (!wake && self.get_locked_rule_id().is_some()))
                && target.as_ref().is_some_and(|t| {
                    t.bindings
                        .iter()
                        .any(|b| b.device_id == dev.device_id && b.action_id == action_id)
                })
                && cfg.devices.contains(dev)
        };
        let prepared = {
            let cfg = self.config.lock().unwrap();
            let active = self.active_target.lock().unwrap();
            let mut mgr = self.hid_manager.lock().unwrap();
            if !is_current(&active, &cfg) || (wake && !mgr.is_pending(&dev.device_id, action_id)) {
                return None;
            }
            mgr.prepare_action(dev, action_id, force)
        };
        let outcome = match prepared {
            PrepareDispatch::Immediate(outcome) => outcome,
            PrepareDispatch::Execute { matchers, packets } => {
                let result = self.send_packets(generation, matchers, packets).await;
                let cfg = self.config.lock().unwrap();
                let active = self.active_target.lock().unwrap();
                let mut mgr = self.hid_manager.lock().unwrap();
                // 等待硬件时可能已换挡或删除设备，旧结果不能覆盖新的目标及补发队列。
                if matches!(result, Err(HidError::SessionChanged)) || !is_current(&active, &cfg) {
                    mgr.invalidate_device_actual(&dev.device_id);
                    return None;
                }
                mgr.commit_action(&dev.device_id, action_id, result)
            }
        };
        self.sync_wake_monitor();
        Some(outcome)
    }

    fn queue_action(
        self: &Arc<Self>,
        handle: &AppHandle,
        binding: RuleBinding,
        process: String,
        rule: String,
        force: bool,
        wake: bool,
    ) {
        let Some(dev) = self
            .config
            .lock()
            .unwrap()
            .devices
            .iter()
            .find(|d| d.device_id == binding.device_id)
            .cloned()
        else {
            tracing::warn!("Missing device: {}", binding.device_id);
            return;
        };
        let rt = Arc::clone(self);
        let handle = handle.clone();
        let started = Instant::now();
        tauri::async_runtime::spawn(async move {
            let Some(outcome) = rt
                .dispatch_single_action(&dev, &binding.action_id, force, wake)
                .await
            else {
                return;
            };
            let latency_ms = (started.elapsed().as_secs_f64() * 100_000.0).round() / 100.0;
            let (status, detail) = match outcome {
                DispatchOutcome::Applied {
                    transport,
                    packets_sent,
                } => (
                    if wake {
                        SwitchStatus::WakeRetried
                    } else {
                        SwitchStatus::Applied
                    },
                    format!("{transport} · {packets_sent} 包"),
                ),
                DispatchOutcome::SkippedIdempotent => (
                    SwitchStatus::SkippedIdempotent,
                    "状态一致，跳过重复发送".into(),
                ),
                DispatchOutcome::DeferredPending { reason } => {
                    if wake {
                        return;
                    }
                    (
                        SwitchStatus::PendingSleep,
                        format!("设备未就绪，已挂起等待唤醒：{reason}"),
                    )
                }
                DispatchOutcome::Failed { reason } => (SwitchStatus::Failed, reason),
                DispatchOutcome::ActionMissing => (SwitchStatus::Failed, "动作不存在".into()),
            };
            match status {
                SwitchStatus::Failed => tracing::error!(device = %binding.device_id,
                    action = %binding.action_id, detail, "Profile switch failed"),
                SwitchStatus::PendingSleep => tracing::warn!(device = %binding.device_id,
                    action = %binding.action_id, detail, "Waiting for device"),
                SwitchStatus::SkippedIdempotent => {}
                _ => tracing::info!(?status, process, rule, device = %binding.device_id,
                    action = %binding.action_id, latency_ms, detail, "Profile switch"),
            }
            rt.logs.lock().unwrap().push(
                formatted_time(),
                process,
                rule,
                binding.device_id,
                binding.action_id,
                status,
                latency_ms,
                Some(detail),
            );
            let _ = handle.emit("runtime-updated", ());
        });
    }

    fn activate_target(&self, target: &SwitchTarget) {
        let mut active = self.active_target.lock().unwrap();
        self.hid_manager
            .lock()
            .unwrap()
            .retain_pending_for(&target.bindings);
        *active = Some(target.clone());
        drop(active);
        self.sync_wake_monitor();
    }

    fn execute_target(
        self: &Arc<Self>,
        handle: &AppHandle,
        process: &str,
        target: SwitchTarget,
        force: bool,
    ) {
        self.activate_target(&target);
        for binding in target.bindings {
            self.queue_action(
                handle,
                binding,
                process.into(),
                target.rule_name.clone(),
                force,
                false,
            );
        }
    }

    fn resync_active_or_foreground(self: &Arc<Self>, handle: &AppHandle, force: bool) {
        let cfg = self.get_config();
        if let Some(target) = self
            .get_locked_rule_id()
            .and_then(|id| self.resolve_locked_target(&cfg, &id))
        {
            self.execute_target(handle, "配置锁定", target, force);
            return;
        }
        if self.is_paused() {
            return;
        }
        let usable = |app: &ForegroundApp| {
            !app.is_transient && !DebounceStateMachine::is_ignored(&cfg, &app.process_name)
        };
        let fg = self
            .foreground_watcher
            .query_current_foreground()
            .filter(usable)
            .or_else(|| self.current_app.lock().unwrap().clone().filter(usable));
        if let Some(app) = fg {
            *self.current_app.lock().unwrap() = Some(app.clone());
            self.execute_target(handle, &app.process_name, match_rule(&cfg, &app), force);
        } else {
            // 前台仅有系统浮层时，按最新配置恢复上次有效目标，避免重放已删除的绑定。
            let previous = self.active_target.lock().unwrap().clone();
            let target = previous.as_ref().and_then(|old| {
                let id = old.rule_id.as_deref().unwrap_or(LOCK_DEFAULT_RULE_ID);
                self.resolve_locked_target(&cfg, id).filter(|target| {
                    target.is_default || cfg.rules.iter().any(|r| r.id == id && r.enabled)
                })
            });
            if let Some(target) = target {
                self.execute_target(handle, "配置同步", target, force);
            } else if force && previous.is_none() {
                if let Some(default) = self.resolve_locked_target(&cfg, LOCK_DEFAULT_RULE_ID) {
                    self.execute_target(handle, "系统恢复", default, true);
                }
            } else {
                *self.active_target.lock().unwrap() = None;
                self.hid_manager.lock().unwrap().retain_pending_for(&[]);
                self.sync_wake_monitor();
            }
        }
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
        let loop_wake = Arc::clone(&self.loop_wake);
        tauri::async_runtime::spawn(async move {
            let mut debounce = DebounceStateMachine::new();
            let mut verify_deadline_ms: Option<u64> = None;

            loop {
                if rt.needs_sync.swap(false, Ordering::SeqCst) {
                    debounce.clear_pending();
                    verify_deadline_ms = None;
                    rt.resync_active_or_foreground(&app_handle, false);
                    let _ = app_handle.emit("runtime-updated", ());
                }
                let next_sleep_ms = {
                    let now = now_epoch_ms();
                    let mut earliest: Option<u64> = None;
                    let mut consider = |ts: u64| {
                        earliest = Some(match earliest {
                            Some(cur) => cur.min(ts),
                            None => ts,
                        });
                    };

                    if !rt.is_paused() && rt.get_locked_rule_id().is_none() {
                        if let Some(d) = debounce.next_deadline_ms() {
                            consider(d);
                        }
                        if let Some(v) = verify_deadline_ms {
                            consider(v);
                        }
                    }

                    if rt.sniffer.lock().unwrap().needs_timer_tick() {
                        consider(now.saturating_add(SNIFFER_TIMER_STEP_MS));
                    }

                    earliest.map(|target| target.saturating_sub(now))
                };

                let timer_fut = async {
                    match next_sleep_ms {
                        Some(ms) => {
                            let target = tokio::time::Instant::now() + Duration::from_millis(ms);
                            tokio::time::sleep_until(target).await;
                        }
                        None => std::future::pending::<()>().await,
                    }
                };

                tokio::select! {
                    Some(app) = fg_rx.recv() => {
                        if rt.hid_executor.active_console_generation().is_none() { continue; }
                        let cfg = rt.get_config();
                        if !app.is_transient
                            && !DebounceStateMachine::is_ignored(&cfg, &app.process_name)
                        {
                            *rt.current_app.lock().unwrap() = Some(app.clone());
                        }
                        if rt.is_paused() || rt.get_locked_rule_id().is_some() {
                            debounce.clear_pending();
                            verify_deadline_ms = None;
                            let _ = app_handle.emit("runtime-updated", ());
                            continue;
                        }
                        let now = now_epoch_ms();
                        match debounce.on_foreground_event(app, &cfg, now) {
                            EngineDecision::IgnoreTransient { process_name } => {
                                verify_deadline_ms = None;
                                tracing::debug!("Ignored transient/system foreground: {process_name}");
                            }
                            EngineDecision::ApplyImmediately { app, target } => {
                                rt.execute_target(&app_handle, &app.process_name, target, false);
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
                        if sig == WakeSignal::ConsoleDisconnected {
                            // 切走后清空旧用户的补发队列，保留用户自己的暂停与锁定选择。
                            debounce.clear_pending();
                            verify_deadline_ms = None;
                            rt.hid_manager.lock().unwrap().clear_all_states();
                            rt.sync_wake_monitor();
                            let _ = app_handle.emit("runtime-updated", ());
                            continue;
                        }
                        if rt.is_paused() || rt.needs_sync.load(Ordering::SeqCst)
                            || rt.hid_executor.active_console_generation().is_none() { continue; }
                        if sig == WakeSignal::MouseInput {
                            if debounce.next_deadline_ms().is_some() { continue; }
                            let work = {
                                let cfg = rt.config.lock().unwrap();
                                rt.hid_manager.lock().unwrap().collect_due_pending(
                                    &cfg.devices, now_epoch_ms(), WAKE_RETRY_MIN_INTERVAL_MS)
                            };
                            for (dev, action_id) in work {
                                let binding = RuleBinding { device_id: dev.device_id, action_id };
                                rt.queue_action(&app_handle, binding, "鼠标唤醒".into(), "休眠补切".into(), true, true);
                            }
                        } else {
                            // 接收器插拔、解锁和系统唤醒都可能让硬件回到出厂挡位。
                            rt.hid_manager.lock().unwrap().invalidate_actual_states();
                            if debounce.next_deadline_ms().is_none() {
                                rt.resync_active_or_foreground(&app_handle, true);
                            }
                            let _ = app_handle.emit("runtime-updated", ());
                        }
                    }
                    _ = loop_wake.notified() => {
                        // Wake up immediately to recompute sleep deadlines (e.g. sniffer recording started).
                    }
                    _ = timer_fut => {
                        if rt.needs_sync.load(Ordering::SeqCst) { continue; }
                        let now = now_epoch_ms();
                        if !rt.is_paused() && rt.get_locked_rule_id().is_none() {
                            if let Some(EngineDecision::ApplyImmediately { app, target }) =
                                debounce.poll_due_fallback(now)
                            {
                                rt.execute_target(&app_handle, &app.process_name, target, false);
                                let _ = app_handle.emit("runtime-updated", ());
                            }

                            // One-shot post-switch verification watchdog (zero idle polling).
                            if verify_deadline_ms.is_some_and(|deadline| now >= deadline) {
                                verify_deadline_ms = None;
                                let cfg = rt.get_config();
                                if let Some(real_app) = rt
                                    .foreground_watcher
                                    .query_current_foreground()
                                    .filter(|app| {
                                        !app.is_transient
                                            && !DebounceStateMachine::is_ignored(&cfg, &app.process_name)
                                    })
                                {
                                    let expected_target = match_rule(&cfg, &real_app);
                                    let (active_rule_id, active_is_default) = {
                                        let guard = rt.active_target.lock().unwrap();
                                        (
                                            guard.as_ref().and_then(|t| t.rule_id.clone()),
                                            guard.as_ref().map(|t| t.is_default).unwrap_or(true),
                                        )
                                    };
                                    if expected_target.rule_id != active_rule_id
                                        || expected_target.is_default != active_is_default
                                    {
                                        tracing::info!(
                                            "Post-switch watchdog corrected drift: foreground={} -> rule={}",
                                            real_app.process_name,
                                            expected_target.rule_name
                                        );
                                        *rt.current_app.lock().unwrap() = Some(real_app.clone());
                                        rt.execute_target(&app_handle, &real_app.process_name, expected_target, false);
                                        let _ = app_handle.emit("runtime-updated", ());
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DeviceConfig, HidMatcher, HidPacket, HidReportType, RuleBinding};
    use crate::hid::MockHidExecutor;
    use crate::platform::mock::{MockForegroundWatcher, MockSystemInspector, MockWakeMonitor};
    use std::collections::BTreeMap;

    fn sample_device() -> DeviceConfig {
        let mut actions = BTreeMap::new();
        actions.insert(
            "fps".into(),
            vec![HidPacket {
                packet_type: HidReportType::Output,
                report_id: "0x08".into(),
                hex: "0f0001".into(),
                delay_ms: 0,
            }],
        );
        DeviceConfig {
            device_id: "mouse-1".into(),
            name: "Test Mouse".into(),
            matchers: vec![HidMatcher {
                transport: "2.4G".into(),
                vid: "0x373b".into(),
                pid: "0x101b".into(),
                usage_page: "0xff02".into(),
                usage: "0x0002".into(),
            }],
            actions,
        }
    }

    #[tokio::test]
    async fn manual_test_dispatch_and_reset_sync_wake_monitor() {
        let hid = Arc::new(MockHidExecutor::new(false));
        let wake = Arc::new(MockWakeMonitor::new());
        let rt = CoreRuntime::new(
            Arc::clone(&hid) as Arc<dyn HidExecutor>,
            Arc::new(MockForegroundWatcher::new()),
            Arc::clone(&wake) as Arc<dyn WakeMonitor>,
            Arc::new(MockSystemInspector::new()),
        );

        let dev = sample_device();
        {
            let mut cfg = rt.config.lock().unwrap();
            cfg.devices = vec![dev.clone()];
        }

        let target = SwitchTarget {
            rule_id: Some("r1".into()),
            rule_name: "FPS Rule".into(),
            is_default: false,
            bindings: vec![RuleBinding {
                device_id: "mouse-1".into(),
                action_id: "fps".into(),
            }],
        };

        // 离线手动测试不进入补发队列。
        let result = rt
            .test_packets(dev.matchers.clone(), dev.actions["fps"].clone())
            .await;
        assert!(result.is_err());
        assert!(!rt.hid_manager.lock().unwrap().has_pending());
        assert!(!wake.is_active());

        // Offline switch defers action and activates wake monitor.
        rt.activate_target(&target);
        rt.dispatch_single_action(&dev, "fps", false, false)
            .await
            .unwrap();
        assert!(rt.hid_manager.lock().unwrap().has_pending());
        assert!(wake.is_active());

        // Device comes online; retrying the active action clears the wake monitor.
        hid.set_online(true);
        let outcome = rt
            .dispatch_single_action(&dev, "fps", true, true)
            .await
            .unwrap();
        assert!(matches!(outcome, DispatchOutcome::Applied { .. }));
        assert!(!rt.hid_manager.lock().unwrap().has_pending());
        assert!(!wake.is_active());

        // 切走时自动和手动发送都要停下，切回后也不可沿用上次排队的任务。
        let busy = rt.lock_interfaces(&dev.matchers, false).await.unwrap();
        let (queued, ()) = tokio::join!(
            biased;
            rt.dispatch_single_action(&dev, "fps", true, false),
            async {
                *hid.console_generation.lock().unwrap() = None;
                drop(busy);
                let inactive = rt.test_packets(dev.matchers.clone(), dev.actions["fps"].clone()).await;
                assert!(matches!(inactive, Err(HidError::SessionChanged)));
                *hid.console_generation.lock().unwrap() = Some(1);
            }
        );
        assert!(queued.is_none());
        assert_eq!(hid.sent_count(), 1);
        assert!(!wake.is_active());

        // Trigger pending again, then reset device state + sync_wake_monitor() clears it.
        hid.set_online(false);
        let deferred = rt
            .dispatch_single_action(&dev, "fps", true, false)
            .await
            .unwrap();
        assert!(matches!(deferred, DispatchOutcome::DeferredPending { .. }));
        assert!(rt.hid_manager.lock().unwrap().has_pending());
        assert!(wake.is_active());

        rt.hid_manager
            .lock()
            .unwrap()
            .reset_device_state(&dev.device_id);
        rt.sync_wake_monitor();
        assert!(!rt.hid_manager.lock().unwrap().has_pending());
        assert!(!wake.is_active());

        // 切离游戏后，即使设备恢复在线也要丢弃之前排队的动作。
        rt.dispatch_single_action(&dev, "fps", true, false)
            .await
            .unwrap();
        hid.set_online(true);
        let busy = rt.lock_interfaces(&dev.matchers, false).await.unwrap();
        let (queued, ()) = tokio::join!(
            biased;
            rt.dispatch_single_action(&dev, "fps", true, false),
            async {
                rt.activate_target(&SwitchTarget { bindings: Vec::new(), ..target });
                drop(busy);
            }
        );
        assert!(queued.is_none());
        assert!(!wake.is_active());
        assert!(rt
            .dispatch_single_action(&dev, "fps", true, true)
            .await
            .is_none());
        assert_eq!(hid.sent_count(), 1);
    }
}
