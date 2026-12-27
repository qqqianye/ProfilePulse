use crate::config::{AppConfig, MatchType, RuleBinding};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForegroundApp {
    pub pid: u32,
    pub process_name: String,
    pub exe_path: String,
    pub window_title: Option<String>,
    pub timestamp_ms: u64,
    /// True for Windows task switcher (Alt+Tab), taskbar, or shell overlays.
    /// Holding Alt+Tab for any duration keeps the current profile intact.
    #[serde(default)]
    pub is_transient: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SwitchTarget {
    pub rule_id: Option<String>,
    pub rule_name: String,
    pub is_default: bool,
    pub bindings: Vec<RuleBinding>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineDecision {
    IgnoreTransient {
        process_name: String,
    },
    ApplyImmediately {
        app: ForegroundApp,
        target: SwitchTarget,
    },
    ScheduleFallback {
        deadline_ms: u64,
        app: ForegroundApp,
        target: SwitchTarget,
    },
}

#[derive(Debug, Clone)]
struct PendingFallback {
    deadline_ms: u64,
    app: ForegroundApp,
    target: SwitchTarget,
}

/// Asymmetric debounce and transient window filter state machine.
/// - Transient overlays (Alt+Tab task switcher) and ignored processes: keep current profile untouched indefinitely.
/// - Matched app rules: trigger immediately and cancel any pending fallback.
/// - Unmatched real apps: wait `fallback_debounce_ms` before falling back to default profile.
#[derive(Debug, Default)]
pub struct DebounceStateMachine {
    pending_fallback: Option<PendingFallback>,
    last_effective_target: Option<SwitchTarget>,
}

impl DebounceStateMachine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_ignored(config: &AppConfig, process_name: &str) -> bool {
        let lower = process_name.trim().to_ascii_lowercase();
        config
            .settings
            .ignored_processes
            .iter()
            .any(|p| p.trim().to_ascii_lowercase() == lower)
    }

    pub fn on_foreground_event(
        &mut self,
        app: ForegroundApp,
        config: &AppConfig,
        now_ms: u64,
    ) -> EngineDecision {
        if app.is_transient || Self::is_ignored(config, &app.process_name) {
            return EngineDecision::IgnoreTransient {
                process_name: app.process_name,
            };
        }

        let target = match_rule(config, &app);
        if !target.is_default {
            self.pending_fallback = None;
            self.last_effective_target = Some(target.clone());
            return EngineDecision::ApplyImmediately { app, target };
        }

        let debounce_ms = config.settings.fallback_debounce_ms;
        if debounce_ms == 0 {
            self.pending_fallback = None;
            self.last_effective_target = Some(target.clone());
            return EngineDecision::ApplyImmediately { app, target };
        }

        let deadline_ms = now_ms.saturating_add(debounce_ms);
        self.pending_fallback = Some(PendingFallback {
            deadline_ms,
            app: app.clone(),
            target: target.clone(),
        });
        EngineDecision::ScheduleFallback {
            deadline_ms,
            app,
            target,
        }
    }

    pub fn poll_due_fallback(&mut self, now_ms: u64) -> Option<EngineDecision> {
        let is_due = self
            .pending_fallback
            .as_ref()
            .map(|p| now_ms >= p.deadline_ms)
            .unwrap_or(false);

        if is_due {
            let pending = self.pending_fallback.take()?;
            self.last_effective_target = Some(pending.target.clone());
            Some(EngineDecision::ApplyImmediately {
                app: pending.app,
                target: pending.target,
            })
        } else {
            None
        }
    }

    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.pending_fallback.as_ref().map(|p| p.deadline_ms)
    }

    pub fn last_effective_target(&self) -> Option<&SwitchTarget> {
        self.last_effective_target.as_ref()
    }
}

fn normalize_path(path: &str) -> String {
    path.trim().replace('/', "\\").to_ascii_lowercase()
}

fn extract_filename(path_or_name: &str) -> String {
    let norm = normalize_path(path_or_name);
    norm.rsplit('\\').next().unwrap_or(&norm).to_string()
}

/// Match foreground process against configured rules.
/// FullPath rules take precedence over ProcessName rules; both are case-insensitive.
pub fn match_rule(config: &AppConfig, app: &ForegroundApp) -> SwitchTarget {
    let app_path_norm = normalize_path(&app.exe_path);
    let app_name_norm = extract_filename(&app.process_name);

    for rule in config
        .rules
        .iter()
        .filter(|r| r.enabled && r.match_type == MatchType::FullPath)
    {
        if !app_path_norm.is_empty() && normalize_path(&rule.pattern) == app_path_norm {
            return SwitchTarget {
                rule_id: Some(rule.id.clone()),
                rule_name: rule.name.clone(),
                is_default: false,
                bindings: rule.bindings.clone(),
            };
        }
    }

    for rule in config
        .rules
        .iter()
        .filter(|r| r.enabled && r.match_type == MatchType::ProcessName)
    {
        let pat = extract_filename(&rule.pattern);
        if !pat.is_empty() && pat == app_name_norm {
            return SwitchTarget {
                rule_id: Some(rule.id.clone()),
                rule_name: rule.name.clone(),
                is_default: false,
                bindings: rule.bindings.clone(),
            };
        }
    }

    SwitchTarget {
        rule_id: None,
        rule_name: "默认配置".to_string(),
        is_default: true,
        bindings: config.default_bindings.clone(),
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SwitchStatus {
    Applied,
    SkippedIdempotent,
    PendingSleep,
    WakeRetried,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchLogEntry {
    pub id: u64,
    pub timestamp: String,
    pub process_name: String,
    pub rule_name: String,
    pub device_id: String,
    pub action_id: String,
    pub status: SwitchStatus,
    pub latency_ms: f64,
    pub detail: Option<String>,
}

/// Fixed-capacity ring buffer storing recent profile switches.
#[derive(Debug)]
pub struct SwitchLogBuffer {
    capacity: usize,
    next_id: u64,
    entries: VecDeque<SwitchLogEntry>,
}

impl SwitchLogBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            next_id: 1,
            entries: VecDeque::with_capacity(capacity.max(1)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push(
        &mut self,
        timestamp: String,
        process_name: String,
        rule_name: String,
        device_id: String,
        action_id: String,
        status: SwitchStatus,
        latency_ms: f64,
        detail: Option<String>,
    ) -> SwitchLogEntry {
        let entry = SwitchLogEntry {
            id: self.next_id,
            timestamp,
            process_name,
            rule_name,
            device_id,
            action_id,
            status,
            latency_ms,
            detail,
        };
        self.next_id += 1;
        if self.entries.len() == self.capacity {
            self.entries.pop_back();
        }
        self.entries.push_front(entry.clone());
        entry
    }

    pub fn list(&self) -> Vec<SwitchLogEntry> {
        self.entries.iter().cloned().collect()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppRule;

    fn sample_config() -> AppConfig {
        let mut cfg = AppConfig::default();
        cfg.settings.fallback_debounce_ms = 120;
        cfg.rules = vec![
            AppRule {
                id: "r-app1".into(),
                name: "App One".into(),
                match_type: MatchType::ProcessName,
                pattern: "app1.exe".into(),
                enabled: true,
                bindings: vec![
                    RuleBinding {
                        device_id: "dev-1".into(),
                        action_id: "profile_2".into(),
                    },
                    RuleBinding {
                        device_id: "dev-2".into(),
                        action_id: "layer_2".into(),
                    },
                ],
            },
            AppRule {
                id: "r-path".into(),
                name: "App Two".into(),
                match_type: MatchType::FullPath,
                pattern: r"C:\Apps\Two\app2.exe".into(),
                enabled: true,
                bindings: vec![RuleBinding {
                    device_id: "dev-1".into(),
                    action_id: "profile_3".into(),
                }],
            },
            AppRule {
                id: "r-disabled".into(),
                name: "Disabled Rule".into(),
                match_type: MatchType::ProcessName,
                pattern: "notepad.exe".into(),
                enabled: false,
                bindings: vec![RuleBinding {
                    device_id: "dev-1".into(),
                    action_id: "profile_4".into(),
                }],
            },
        ];
        cfg.default_bindings = vec![RuleBinding {
            device_id: "dev-1".into(),
            action_id: "profile_1".into(),
        }];
        cfg
    }

    fn make_app(name: &str, path: &str, ts: u64, is_transient: bool) -> ForegroundApp {
        ForegroundApp {
            pid: 1000,
            process_name: name.to_string(),
            exe_path: path.to_string(),
            window_title: None,
            timestamp_ms: ts,
            is_transient,
        }
    }

    #[test]
    fn case_insensitive_process_and_full_path_matching() {
        let cfg = sample_config();

        let a1 = make_app("APP1.EXE", r"D:\Apps\app1.EXE", 10, false);
        let res = match_rule(&cfg, &a1);
        assert!(!res.is_default);
        assert_eq!(res.rule_id.as_deref(), Some("r-app1"));
        assert_eq!(res.bindings.len(), 2);

        let a2 = make_app("app2.exe", "c:/apps/two/app2.exe", 20, false);
        let res = match_rule(&cfg, &a2);
        assert_eq!(res.rule_id.as_deref(), Some("r-path"));

        let np = make_app("notepad.exe", r"C:\Windows\System32\notepad.exe", 30, false);
        let res = match_rule(&cfg, &np);
        assert!(res.is_default);
        assert_eq!(res.bindings[0].action_id, "profile_1");
    }

    #[test]
    fn alt_tab_transient_window_never_triggers_fallback_even_if_held_long() {
        let cfg = sample_config();
        let mut sm = DebounceStateMachine::new();

        // Active matched app
        let a1 = make_app("app1.exe", r"D:\app1.exe", 100, false);
        assert!(matches!(
            sm.on_foreground_event(a1, &cfg, 100),
            EngineDecision::ApplyImmediately { .. }
        ));

        // User holds Alt+Tab (task switcher overlay) -> ignored, NO fallback scheduled!
        let alt_tab = make_app("TaskSwitcher.exe", r"C:\Windows\TaskSwitcher.exe", 150, true);
        assert!(matches!(
            sm.on_foreground_event(alt_tab, &cfg, 150),
            EngineDecision::IgnoreTransient { .. }
        ));
        assert_eq!(sm.next_deadline_ms(), None);

        // Even 10 seconds later while still holding Alt+Tab, no fallback fires
        assert!(sm.poll_due_fallback(10_500).is_none());
    }

    #[test]
    fn asymmetric_debounce_and_transient_filtering() {
        let cfg = sample_config();
        let mut sm = DebounceStateMachine::new();

        let a1 = make_app("app1.exe", r"D:\app1.exe", 100, false);
        match sm.on_foreground_event(a1, &cfg, 100) {
            EngineDecision::ApplyImmediately { target, .. } => {
                assert_eq!(target.rule_id.as_deref(), Some("r-app1"));
            }
            other => panic!("expected immediate apply, got {:?}", other),
        }

        let explorer = make_app("Explorer.EXE", r"C:\Windows\explorer.exe", 150, false);
        assert!(matches!(
            sm.on_foreground_event(explorer, &cfg, 150),
            EngineDecision::IgnoreTransient { .. }
        ));
        assert_eq!(sm.next_deadline_ms(), None);

        let browser = make_app("browser.exe", r"C:\Program Files\browser.exe", 200, false);
        match sm.on_foreground_event(browser, &cfg, 200) {
            EngineDecision::ScheduleFallback { deadline_ms, .. } => assert_eq!(deadline_ms, 320),
            other => panic!("expected scheduled fallback, got {:?}", other),
        }
        assert!(sm.poll_due_fallback(280).is_none());

        let a1_back = make_app("app1.exe", r"D:\app1.exe", 290, false);
        assert!(matches!(
            sm.on_foreground_event(a1_back, &cfg, 290),
            EngineDecision::ApplyImmediately { .. }
        ));
        assert!(sm.poll_due_fallback(500).is_none());

        let browser2 = make_app("browser.exe", r"C:\Program Files\browser.exe", 600, false);
        assert!(matches!(
            sm.on_foreground_event(browser2, &cfg, 600),
            EngineDecision::ScheduleFallback {
                deadline_ms: 720,
                ..
            }
        ));
        match sm.poll_due_fallback(720) {
            Some(EngineDecision::ApplyImmediately { target, .. }) => assert!(target.is_default),
            other => panic!("expected fallback apply, got {:?}", other),
        }
    }

    #[test]
    fn ring_buffer_evicts_oldest_entries() {
        let mut buf = SwitchLogBuffer::new(2);
        buf.push("t1".into(), "a.exe".into(), "R1".into(), "d1".into(), "p1".into(), SwitchStatus::Applied, 0.5, None);
        buf.push("t2".into(), "b.exe".into(), "R2".into(), "d1".into(), "p2".into(), SwitchStatus::Applied, 0.6, None);
        buf.push("t3".into(), "c.exe".into(), "R3".into(), "d1".into(), "p3".into(), SwitchStatus::Applied, 0.7, None);
        let list = buf.list();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, 3);
        assert_eq!(list[1].id, 2);
    }
}
