use crate::config::{AppConfig, AppRule, MatchType, RuleBinding};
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
    /// True for Windows task switcher (Alt+Tab), taskbar, floating tool windows, or shell overlays.
    /// Holding Alt+Tab or hovering floating overlays keeps the current profile intact.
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
/// - Transient overlays (Alt+Tab task switcher, tool windows) and ignored processes: keep current profile untouched indefinitely.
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
        if lower == "profilepulse.exe" {
            return true;
        }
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
            self.clear_pending();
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

        // 同一进程的标题可能持续变化，仍然回退到相同目标时沿用首次截止时间。
        let deadline_ms = self
            .pending_fallback
            .as_ref()
            .filter(|p| p.app.pid == app.pid && p.target == target)
            .map_or_else(|| now_ms.saturating_add(debounce_ms), |p| p.deadline_ms);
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

    pub fn clear_pending(&mut self) {
        self.pending_fallback = None;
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

fn rule_patterns(rule: &AppRule) -> impl Iterator<Item = &str> {
    std::iter::once(rule.pattern.as_str()).chain(rule.extra_patterns.iter().map(|s| s.as_str()))
}

fn matches_title(rule: &AppRule, app_title: Option<&str>) -> bool {
    let filter = rule.window_title_contains.trim();
    if filter.is_empty() {
        return true;
    }
    let Some(title) = app_title else {
        return false;
    };
    title.to_lowercase().contains(&filter.to_lowercase())
}

fn rule_matches_full_path(rule: &AppRule, app_path_norm: &str) -> bool {
    if app_path_norm.is_empty() {
        return false;
    }
    rule_patterns(rule).any(|raw| {
        let pat = normalize_path(raw);
        !pat.is_empty() && pat == app_path_norm
    })
}

fn rule_matches_process_name(rule: &AppRule, app_name_norm: &str) -> bool {
    if app_name_norm.is_empty() {
        return false;
    }
    rule_patterns(rule).any(|raw| {
        let pat = extract_filename(raw);
        !pat.is_empty() && pat == app_name_norm
    })
}

fn to_switch_target(rule: &AppRule) -> SwitchTarget {
    SwitchTarget {
        rule_id: Some(rule.id.clone()),
        rule_name: rule.name.clone(),
        is_default: false,
        bindings: rule.bindings.clone(),
    }
}

/// Match foreground process against configured rules.
/// Priority (highest to lowest):
/// 1. FullPath + window_title_contains
/// 2. FullPath (no title filter)
/// 3. ProcessName + window_title_contains
/// 4. ProcessName (no title filter)
/// 5. Default profile
pub fn match_rule(config: &AppConfig, app: &ForegroundApp) -> SwitchTarget {
    let app_path_norm = normalize_path(&app.exe_path);
    let app_name_norm = extract_filename(&app.process_name);
    let app_title = app.window_title.as_deref();

    // 1. FullPath with title filter
    for rule in config.rules.iter().filter(|r| {
        r.enabled
            && r.match_type == MatchType::FullPath
            && !r.window_title_contains.trim().is_empty()
    }) {
        if rule_matches_full_path(rule, &app_path_norm) && matches_title(rule, app_title) {
            return to_switch_target(rule);
        }
    }

    // 2. FullPath without title filter
    for rule in config.rules.iter().filter(|r| {
        r.enabled
            && r.match_type == MatchType::FullPath
            && r.window_title_contains.trim().is_empty()
    }) {
        if rule_matches_full_path(rule, &app_path_norm) {
            return to_switch_target(rule);
        }
    }

    // 3. ProcessName with title filter
    for rule in config.rules.iter().filter(|r| {
        r.enabled
            && r.match_type == MatchType::ProcessName
            && !r.window_title_contains.trim().is_empty()
    }) {
        if rule_matches_process_name(rule, &app_name_norm) && matches_title(rule, app_title) {
            return to_switch_target(rule);
        }
    }

    // 4. ProcessName without title filter
    for rule in config.rules.iter().filter(|r| {
        r.enabled
            && r.match_type == MatchType::ProcessName
            && r.window_title_contains.trim().is_empty()
    }) {
        if rule_matches_process_name(rule, &app_name_norm) {
            return to_switch_target(rule);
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

    fn sample_config() -> AppConfig {
        let mut cfg = AppConfig::default();
        cfg.settings.fallback_debounce_ms = 120;
        cfg.rules = vec![
            AppRule {
                id: "r-app1".into(),
                name: "App One".into(),
                match_type: MatchType::ProcessName,
                pattern: "app1.exe".into(),
                extra_patterns: vec!["app1-win64.exe".into()],
                window_title_contains: String::new(),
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
                extra_patterns: vec![],
                window_title_contains: String::new(),
                enabled: true,
                bindings: vec![RuleBinding {
                    device_id: "dev-1".into(),
                    action_id: "profile_3".into(),
                }],
            },
            AppRule {
                id: "r-browser-general".into(),
                name: "Browser".into(),
                match_type: MatchType::ProcessName,
                pattern: "chrome.exe".into(),
                extra_patterns: vec!["msedge.exe".into()],
                window_title_contains: String::new(),
                enabled: true,
                bindings: vec![RuleBinding {
                    device_id: "dev-1".into(),
                    action_id: "profile_browser".into(),
                }],
            },
            AppRule {
                id: "r-browser-figma".into(),
                name: "Browser Figma".into(),
                match_type: MatchType::ProcessName,
                pattern: "chrome.exe".into(),
                extra_patterns: vec!["msedge.exe".into()],
                window_title_contains: "Figma".into(),
                enabled: true,
                bindings: vec![RuleBinding {
                    device_id: "dev-1".into(),
                    action_id: "profile_figma".into(),
                }],
            },
            AppRule {
                id: "r-disabled".into(),
                name: "Disabled Rule".into(),
                match_type: MatchType::ProcessName,
                pattern: "notepad.exe".into(),
                extra_patterns: vec![],
                window_title_contains: String::new(),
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

        // Extra pattern should match the same rule
        let a1_alt = make_app("app1-win64.exe", r"D:\Apps\app1-win64.exe", 15, false);
        let res = match_rule(&cfg, &a1_alt);
        assert_eq!(res.rule_id.as_deref(), Some("r-app1"));

        let a2 = make_app("app2.exe", "c:/apps/two/app2.exe", 20, false);
        let res = match_rule(&cfg, &a2);
        assert_eq!(res.rule_id.as_deref(), Some("r-path"));

        let np = make_app("notepad.exe", r"C:\Windows\System32\notepad.exe", 30, false);
        let res = match_rule(&cfg, &np);
        assert!(res.is_default);
        assert_eq!(res.bindings[0].action_id, "profile_1");
    }

    #[test]
    fn window_title_filter_takes_priority_over_general_process_rule() {
        let cfg = sample_config();

        let mut figma = make_app("msedge.exe", r"C:\Program Files\Edge\msedge.exe", 40, false);
        figma.window_title = Some("Design System - figma - Microsoft Edge".into());
        let res = match_rule(&cfg, &figma);
        assert_eq!(res.rule_id.as_deref(), Some("r-browser-figma"));

        let mut docs = make_app("msedge.exe", r"C:\Program Files\Edge\msedge.exe", 50, false);
        docs.window_title = Some("Documentation - Microsoft Edge".into());
        let res = match_rule(&cfg, &docs);
        assert_eq!(res.rule_id.as_deref(), Some("r-browser-general"));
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
        let alt_tab = make_app(
            "TaskSwitcher.exe",
            r"C:\Windows\TaskSwitcher.exe",
            150,
            true,
        );
        assert!(matches!(
            sm.on_foreground_event(alt_tab, &cfg, 150),
            EngineDecision::IgnoreTransient { .. }
        ));
        assert_eq!(sm.next_deadline_ms(), None);

        // Even 10 seconds later while still holding Alt+Tab, no fallback fires
        assert!(sm.poll_due_fallback(10_500).is_none());

        // 切换器出现前已安排的回退也要撤销。
        sm.on_foreground_event(make_app("other.exe", "", 11_000, false), &cfg, 11_000);
        sm.on_foreground_event(make_app("TaskSwitcher.exe", "", 11_050, true), &cfg, 11_050);
        assert!(sm.poll_due_fallback(11_200).is_none());
    }

    #[test]
    fn self_process_is_always_ignored() {
        let mut cfg = AppConfig::default();
        cfg.settings.ignored_processes.clear();
        assert!(DebounceStateMachine::is_ignored(&cfg, "ProfilePulse.exe"));
        assert!(DebounceStateMachine::is_ignored(&cfg, "profilepulse.exe"));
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
        let mut renamed = make_app("browser.exe", r"C:\Program Files\browser.exe", 710, false);
        renamed.window_title = Some("新标签页".into());
        sm.on_foreground_event(renamed, &cfg, 710);
        match sm.poll_due_fallback(720) {
            Some(EngineDecision::ApplyImmediately { target, .. }) => assert!(target.is_default),
            other => panic!("expected fallback apply, got {:?}", other),
        }
    }

    #[test]
    fn ring_buffer_evicts_oldest_entries() {
        let mut buf = SwitchLogBuffer::new(2);
        buf.push(
            "t1".into(),
            "a.exe".into(),
            "R1".into(),
            "d1".into(),
            "p1".into(),
            SwitchStatus::Applied,
            0.5,
            None,
        );
        buf.push(
            "t2".into(),
            "b.exe".into(),
            "R2".into(),
            "d1".into(),
            "p2".into(),
            SwitchStatus::Applied,
            0.6,
            None,
        );
        buf.push(
            "t3".into(),
            "c.exe".into(),
            "R3".into(),
            "d1".into(),
            "p3".into(),
            SwitchStatus::Applied,
            0.7,
            None,
        );
        let list = buf.list();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, 3);
        assert_eq!(list[1].id, 2);
    }
}
