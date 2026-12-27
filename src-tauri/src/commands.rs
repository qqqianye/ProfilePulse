use crate::config::{
    backup_config_before_import, default_config_dir, default_conflicting_processes,
    default_ignored_processes, merge_missing_case_insensitive, AppConfig, AppRule, DeviceConfig,
    HidPacket, RuleBinding, Settings,
};
use crate::hid::DispatchOutcome;
use crate::logger;
use crate::platform::RunningAppInfo;
use crate::runtime::{CoreRuntime, RuntimeSnapshot};
use crate::sniffer::SnifferStatusSnapshot;
use crate::webview_sniffer;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_autostart::ManagerExt;

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Synchronize OS autostart state only when the desired state differs from the current state,
/// preventing `disable()` from failing with `os error 2` when the Run registry value is absent.
fn save_with_autostart(
    app: &AppHandle,
    runtime: &CoreRuntime,
    change: impl FnOnce(&mut AppConfig) -> Result<(), String>,
) -> Result<AppConfig, String> {
    let autostart_mgr = app.autolaunch();
    let apply = |enabled| {
        if enabled {
            autostart_mgr.enable()
        } else {
            autostart_mgr.disable()
        }
    };
    let mut restore = None;
    let saved = runtime.mutate_config(|cfg| {
        change(cfg)?;
        cfg.validate()?;
        let current = autostart_mgr
            .is_enabled()
            .map_err(|e| format!("查询开机自启失败：{e}"))?;
        if current != cfg.settings.autostart {
            apply(cfg.settings.autostart).map_err(|e| format!("修改开机自启失败：{e}"))?;
            restore = Some(current);
        }
        Ok(())
    });
    match saved {
        Ok((cfg, ())) => Ok(cfg),
        Err(e) => {
            // 写盘失败时恢复本次修改前的系统自启状态。
            if let Some(previous) = restore {
                apply(previous).map_err(|err| format!("{e}，恢复开机自启失败：{err}"))?;
            }
            Err(e)
        }
    }
}

/// Remove bindings referencing `(device_id, removed_action_id)` from all rules and default bindings.
fn prune_removed_device_actions(
    cfg: &mut AppConfig,
    device_id: &str,
    removed_actions: &HashSet<String>,
) {
    if removed_actions.is_empty() {
        return;
    }
    for rule in &mut cfg.rules {
        rule.bindings
            .retain(|b| !(b.device_id == device_id && removed_actions.contains(&b.action_id)));
        if rule.bindings.is_empty() {
            rule.enabled = false;
        }
    }
    cfg.default_bindings
        .retain(|b| !(b.device_id == device_id && removed_actions.contains(&b.action_id)));
}

#[tauri::command]
pub fn get_runtime_snapshot(runtime: State<'_, Arc<CoreRuntime>>) -> RuntimeSnapshot {
    runtime.snapshot()
}

#[tauri::command]
pub fn get_config(runtime: State<'_, Arc<CoreRuntime>>) -> AppConfig {
    runtime.get_config()
}

#[tauri::command]
pub fn set_paused(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
    paused: bool,
) -> RuntimeSnapshot {
    runtime.set_paused(paused);
    crate::sync_tray_pause_menu_text(&app, paused);
    let _ = app.emit("runtime-updated", ());
    runtime.snapshot()
}

#[tauri::command]
pub fn set_locked_rule(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
    rule_id: Option<String>,
) -> Result<RuntimeSnapshot, String> {
    runtime.set_locked_rule(rule_id)?;
    let _ = app.emit("runtime-updated", ());
    Ok(runtime.snapshot())
}

#[tauri::command]
pub fn quit_app(app: AppHandle, runtime: State<'_, Arc<CoreRuntime>>) {
    tracing::info!("User clicked Quit in main window.");
    crate::request_app_exit(&app, runtime.inner());
}

#[tauri::command]
pub fn clear_logs(app: AppHandle, runtime: State<'_, Arc<CoreRuntime>>) {
    tracing::info!("Switch log ring buffer cleared by user.");
    runtime.logs.lock().unwrap().clear();
    let _ = app.emit("runtime-updated", ());
}

#[tauri::command]
pub fn export_logs_to_path(dest_path: String) -> Result<String, String> {
    let path = PathBuf::from(dest_path.trim());
    let bytes = logger::export_logs_to_path(&path)?;
    tracing::info!("Exported application log ({bytes} bytes) to {:?}", path);
    Ok(format!("日志已导出到 {}（{} 字节）", path.display(), bytes))
}

#[tauri::command]
pub fn get_windows_service_status() -> String {
    #[cfg(target_os = "windows")]
    {
        crate::platform::windows_service::query_service_status()
    }
    #[cfg(not(target_os = "windows"))]
    {
        "unsupported".to_string()
    }
}

#[tauri::command]
pub async fn install_windows_service() -> Result<String, String> {
    #[cfg(target_os = "windows")]
    {
        tracing::info!("User requested Windows service installation.");
        tokio::task::spawn_blocking(
            crate::platform::windows_service::request_install_service_elevated,
        )
        .await
        .map_err(|e| format!("等待管理员权限操作失败: {e}"))??;
        Ok("Windows 服务已注册并启动".to_string())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("当前操作系统不支持 Windows 服务".to_string())
    }
}

#[tauri::command]
pub async fn uninstall_windows_service() -> Result<String, String> {
    #[cfg(target_os = "windows")]
    {
        tracing::info!("User requested Windows service uninstallation.");
        tokio::task::spawn_blocking(
            crate::platform::windows_service::request_uninstall_service_elevated,
        )
        .await
        .map_err(|e| format!("等待管理员权限操作失败: {e}"))??;
        Ok("Windows 服务已停止并卸载".to_string())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("当前操作系统不支持 Windows 服务".to_string())
    }
}

#[tauri::command]
pub fn upsert_device(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
    device: DeviceConfig,
) -> Result<AppConfig, String> {
    device.validate()?;
    let device_id = device.device_id.clone();
    tracing::info!("Upserting device '{}' ({})", device.name, device_id);

    let (cfg, ()) = runtime.mutate_config(|cfg| {
        let removed_actions: HashSet<String> = cfg
            .devices
            .iter()
            .find(|d| d.device_id == device_id)
            .map(|old| {
                old.actions
                    .keys()
                    .filter(|k| !device.actions.contains_key(*k))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        if let Some(existing) = cfg.devices.iter_mut().find(|d| d.device_id == device_id) {
            *existing = device;
        } else {
            cfg.devices.push(device);
        }

        prune_removed_device_actions(cfg, &device_id, &removed_actions);
        Ok(())
    })?;

    runtime
        .hid_manager
        .lock()
        .unwrap()
        .reset_device_state(&device_id);
    runtime.sync_wake_monitor();
    runtime.sync_after_config_mutation();
    let _ = app.emit("runtime-updated", ());
    Ok(cfg)
}

#[tauri::command]
pub fn delete_device(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
    device_id: String,
) -> Result<AppConfig, String> {
    tracing::info!("Deleting device '{device_id}'");
    let (cfg, ()) = runtime.mutate_config(|cfg| {
        cfg.devices.retain(|d| d.device_id != device_id);
        for rule in &mut cfg.rules {
            rule.bindings.retain(|b| b.device_id != device_id);
            if rule.bindings.is_empty() {
                rule.enabled = false;
            }
        }
        cfg.default_bindings.retain(|b| b.device_id != device_id);
        Ok(())
    })?;
    runtime
        .hid_manager
        .lock()
        .unwrap()
        .reset_device_state(&device_id);
    runtime.sync_wake_monitor();
    runtime.sync_after_config_mutation();
    let _ = app.emit("runtime-updated", ());
    Ok(cfg)
}

#[tauri::command]
pub fn upsert_rule(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
    rule: AppRule,
) -> Result<AppConfig, String> {
    tracing::info!("Upserting rule '{}' (pattern={})", rule.name, rule.pattern);
    let (cfg, ()) = runtime.mutate_config(|cfg| {
        if let Some(existing) = cfg.rules.iter_mut().find(|r| r.id == rule.id) {
            *existing = rule;
        } else {
            cfg.rules.push(rule);
        }
        Ok(())
    })?;
    runtime.sync_after_config_mutation();
    let _ = app.emit("runtime-updated", ());
    Ok(cfg)
}

#[tauri::command]
pub fn delete_rule(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
    rule_id: String,
) -> Result<AppConfig, String> {
    tracing::info!("Deleting rule '{rule_id}'");
    let (cfg, ()) = runtime.mutate_config(|cfg| {
        cfg.rules.retain(|r| r.id != rule_id);
        Ok(())
    })?;
    runtime.sync_after_config_mutation();
    let _ = app.emit("runtime-updated", ());
    Ok(cfg)
}

#[tauri::command]
pub fn update_default_bindings(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
    bindings: Vec<RuleBinding>,
) -> Result<AppConfig, String> {
    tracing::info!(
        "Updating default fallback bindings ({} items)",
        bindings.len()
    );
    let (cfg, ()) = runtime.mutate_config(|cfg| {
        cfg.default_bindings = bindings;
        Ok(())
    })?;
    runtime.sync_after_config_mutation();
    let _ = app.emit("runtime-updated", ());
    Ok(cfg)
}

#[tauri::command]
pub fn update_settings(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
    settings: Settings,
) -> Result<AppConfig, String> {
    let cfg = save_with_autostart(&app, &runtime, |cfg| {
        cfg.settings = settings;
        Ok(())
    })?;
    runtime.sync_after_config_mutation();
    let _ = app.emit("runtime-updated", ());
    Ok(cfg)
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DefaultProcessListKind {
    Ignored,
    Conflicting,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeDefaultsResult {
    pub config: AppConfig,
    pub added_count: usize,
}

#[tauri::command]
pub fn merge_default_processes(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
    kind: DefaultProcessListKind,
) -> Result<MergeDefaultsResult, String> {
    let (cfg, added_count) = runtime.mutate_config(|cfg| {
        let added = match kind {
            DefaultProcessListKind::Ignored => merge_missing_case_insensitive(
                &mut cfg.settings.ignored_processes,
                default_ignored_processes(),
            ),
            DefaultProcessListKind::Conflicting => merge_missing_case_insensitive(
                &mut cfg.settings.conflicting_processes,
                default_conflicting_processes(),
            ),
        };
        Ok(added)
    })?;
    if added_count > 0 {
        runtime.sync_after_config_mutation();
        tracing::info!("Merged {added_count} default {:?} processes.", kind);
        let _ = app.emit("runtime-updated", ());
    }
    Ok(MergeDefaultsResult {
        config: cfg,
        added_count,
    })
}

#[tauri::command]
pub fn export_config_json(runtime: State<'_, Arc<CoreRuntime>>) -> Result<String, String> {
    serde_json::to_string_pretty(&runtime.get_config()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn import_config_json(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
    raw_json: String,
) -> Result<AppConfig, String> {
    let parsed: AppConfig =
        serde_json::from_str(&raw_json).map_err(|e| format!("配置 JSON 格式无效: {e}"))?;
    parsed.validate()?;

    let cfg = save_with_autostart(&app, &runtime, |cfg| {
        backup_config_before_import(&runtime.config_path)?;
        *cfg = parsed;
        Ok(())
    })?;

    runtime.hid_manager.lock().unwrap().clear_all_states();
    runtime.sync_wake_monitor();
    runtime.sync_after_config_mutation();
    let _ = app.emit("runtime-updated", ());
    Ok(cfg)
}

#[tauri::command]
pub fn list_running_apps(runtime: State<'_, Arc<CoreRuntime>>) -> Vec<RunningAppInfo> {
    runtime.system_inspector.list_running_apps()
}

#[tauri::command]
pub fn get_config_dir_path() -> String {
    default_config_dir().to_string_lossy().into_owned()
}

#[tauri::command]
pub fn open_config_directory(runtime: State<'_, Arc<CoreRuntime>>) -> Result<(), String> {
    runtime
        .system_inspector
        .open_directory(&default_config_dir())
}

#[tauri::command]
pub async fn test_device_action(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
    device_id: String,
    action_id: String,
) -> Result<String, String> {
    tracing::info!("Testing device action: device={device_id} action={action_id}");
    if webview_sniffer::close_sniffer_window(&app) {
        tokio::time::sleep(Duration::from_millis(160)).await;
    }

    let cfg = runtime.get_config();
    let dev = cfg
        .devices
        .iter()
        .find(|d| d.device_id == device_id)
        .cloned()
        .ok_or_else(|| format!("未找到设备 '{device_id}'"))?;

    let packets = dev
        .actions
        .get(&action_id)
        .ok_or_else(|| format!("动作 '{action_id}' 不存在"))?;
    let result = runtime.test_packets(dev.matchers, packets.clone()).await;
    let _ = app.emit("runtime-updated", ());
    let stats = result.map_err(|e| format!("测试发送失败：{e}"))?;
    Ok(format!(
        "测试成功：通过 {} 发送 {} 条报文",
        stats.matched_transport, stats.packets_sent
    ))
}

#[tauri::command]
pub async fn retry_device_action(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
    device_id: String,
    action_id: String,
) -> Result<String, String> {
    let dev = runtime
        .get_config()
        .devices
        .into_iter()
        .find(|d| d.device_id == device_id)
        .ok_or_else(|| format!("未找到设备 '{device_id}'"))?;
    let outcome = runtime
        .dispatch_single_action(&dev, &action_id, true, false)
        .await
        .ok_or_else(|| "当前目标已变更或已暂停，请刷新后重试".to_string())?;
    let _ = app.emit("runtime-updated", ());

    match outcome {
        DispatchOutcome::Applied {
            transport,
            packets_sent,
        } => Ok(format!(
            "重试成功：通过 {transport} 发送 {packets_sent} 条报文"
        )),
        DispatchOutcome::DeferredPending { reason } => Err(format!(
            "发送失败（设备可能未连接、休眠中或被其他程序占用）：{reason}"
        )),
        DispatchOutcome::Failed { reason } => Err(format!("配置无效，无法发送：{reason}")),
        DispatchOutcome::ActionMissing => Err(format!("动作 '{action_id}' 不存在")),
        DispatchOutcome::SkippedIdempotent => Ok("状态一致".into()),
    }
}

#[tauri::command]
pub async fn test_raw_packets(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
    vid: String,
    pid: String,
    usage_page: String,
    usage: String,
    packets: Vec<HidPacket>,
) -> Result<String, String> {
    tracing::info!(
        "Testing raw packets: vid={vid} pid={pid} count={}",
        packets.len()
    );
    crate::config::validate_packets(&packets)?;

    let matcher = crate::config::HidMatcher {
        transport: "sniffer-test".into(),
        vid,
        pid,
        usage_page,
        usage,
    };
    matcher.validate()?;

    if webview_sniffer::close_sniffer_window(&app) {
        tokio::time::sleep(Duration::from_millis(160)).await;
    }

    let result = runtime.test_packets(vec![matcher], packets).await;
    let _ = app.emit("runtime-updated", ());
    let stats = result.map_err(|e| format!("测试发送失败：{e}"))?;

    Ok(format!("测试成功：已发送 {} 条报文", stats.packets_sent))
}

#[tauri::command]
pub async fn open_sniffer_browser(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
    url: String,
) -> Result<(), String> {
    webview_sniffer::open_sniffer_window(&app, Arc::clone(runtime.inner()), &url).await
}

#[tauri::command]
pub async fn close_sniffer_browser(app: AppHandle) -> bool {
    webview_sniffer::close_sniffer_window(&app)
}

#[tauri::command]
pub async fn is_sniffer_browser_open(app: AppHandle) -> bool {
    webview_sniffer::is_sniffer_window_open(&app)
}

#[tauri::command]
pub fn sniffer_select_recent_packet(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
    id: u64,
) -> Result<SnifferStatusSnapshot, String> {
    let mut session = runtime.sniffer.lock().unwrap();
    session
        .select_recent_packet(id)
        .ok_or_else(|| "该报文已过期，请重新选择".to_string())?;
    let snap = session.snapshot();
    drop(session);
    let _ = app.emit("sniffer-updated", ());
    Ok(snap)
}

#[tauri::command]
pub fn sniffer_start_recording(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
    is_verification_pass: bool,
) -> SnifferStatusSnapshot {
    tracing::info!("Sniffer recording started (verification={is_verification_pass})");
    let mut session = runtime.sniffer.lock().unwrap();
    session.start_recording(now_epoch_ms(), is_verification_pass);
    let snap = session.snapshot();
    drop(session);
    runtime.notify_loop_wake();
    let _ = app.emit("sniffer-updated", ());
    snap
}

#[tauri::command]
pub fn sniffer_reset(
    app: AppHandle,
    runtime: State<'_, Arc<CoreRuntime>>,
) -> SnifferStatusSnapshot {
    let mut session = runtime.sniffer.lock().unwrap();
    session.reset();
    let snap = session.snapshot();
    drop(session);
    let _ = app.emit("sniffer-updated", ());
    snap
}

#[tauri::command]
pub fn sniffer_get_status(runtime: State<'_, Arc<CoreRuntime>>) -> SnifferStatusSnapshot {
    runtime.sniffer.lock().unwrap().snapshot()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::MatchType;

    #[test]
    fn prune_removed_device_actions_cleans_rules_and_default_bindings() {
        let mut cfg = AppConfig::default();
        cfg.rules.push(AppRule {
            id: "r1".into(),
            name: "Game".into(),
            match_type: MatchType::ProcessName,
            pattern: "game.exe".into(),
            extra_patterns: vec![],
            window_title_contains: String::new(),
            enabled: true,
            bindings: vec![
                RuleBinding {
                    device_id: "mouse-1".into(),
                    action_id: "profile_deleted".into(),
                },
                RuleBinding {
                    device_id: "mouse-1".into(),
                    action_id: "profile_keep".into(),
                },
                RuleBinding {
                    device_id: "kb-1".into(),
                    action_id: "profile_deleted".into(),
                },
            ],
        });
        cfg.default_bindings = vec![
            RuleBinding {
                device_id: "mouse-1".into(),
                action_id: "profile_deleted".into(),
            },
            RuleBinding {
                device_id: "kb-1".into(),
                action_id: "profile_deleted".into(),
            },
        ];

        let removed = HashSet::from(["profile_deleted".to_string()]);
        prune_removed_device_actions(&mut cfg, "mouse-1", &removed);

        assert_eq!(cfg.rules[0].bindings.len(), 2);
        assert!(cfg.rules[0]
            .bindings
            .iter()
            .any(|b| b.device_id == "mouse-1" && b.action_id == "profile_keep"));
        assert!(cfg.rules[0]
            .bindings
            .iter()
            .any(|b| b.device_id == "kb-1" && b.action_id == "profile_deleted"));
        assert_eq!(cfg.default_bindings.len(), 1);
        assert_eq!(cfg.default_bindings[0].device_id, "kb-1");
        prune_removed_device_actions(&mut cfg, "kb-1", &removed);
        assert!(cfg.rules[0].enabled);
        prune_removed_device_actions(&mut cfg, "mouse-1", &HashSet::from(["profile_keep".into()]));
        assert!(!cfg.rules[0].enabled);
    }
}
