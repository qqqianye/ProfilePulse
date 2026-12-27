use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use thiserror::Error;

pub const CONFIG_SCHEMA_VERSION: u32 = 2;
pub const LOCK_DEFAULT_RULE_ID: &str = "__default__";
const MAX_PACKET_DELAY_MS: u64 = 5_000;
const MAX_ACTION_DELAY_MS: u64 = 10_000;
const MAX_FALLBACK_DEBOUNCE_MS: u64 = 5_000;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Invalid hex value '{0}': {1}")]
    InvalidHex(String, String),
    #[error("Unsupported schemaVersion {0}, expected <= {CONFIG_SCHEMA_VERSION}")]
    UnsupportedSchema(u32),
    #[error("{0}")]
    InvalidConfig(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub schema_version: u32,
    pub settings: Settings,
    pub devices: Vec<DeviceConfig>,
    pub rules: Vec<AppRule>,
    #[serde(default)]
    pub default_bindings: Vec<RuleBinding>,
}

impl AppConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version > CONFIG_SCHEMA_VERSION {
            return Err(format!(
                "不支持的配置版本 schemaVersion={}（当前最高支持 {}）",
                self.schema_version, CONFIG_SCHEMA_VERSION
            ));
        }
        if self.settings.fallback_debounce_ms > MAX_FALLBACK_DEBOUNCE_MS {
            return Err(format!("回退延迟不能超过 {MAX_FALLBACK_DEBOUNCE_MS} ms"));
        }

        let mut devices = BTreeMap::new();
        for device in &self.devices {
            device.validate()?;
            if devices.insert(device.device_id.as_str(), device).is_some() {
                return Err(format!("设备 ID「{}」重复", device.device_id));
            }
        }

        let mut rule_ids = HashSet::new();
        for rule in &self.rules {
            if rule.id.trim().is_empty() || rule.id.trim() == LOCK_DEFAULT_RULE_ID {
                return Err(format!("规则「{}」的 ID 为空或使用了保留值", rule.name));
            }
            if !rule_ids.insert(rule.id.as_str()) {
                return Err(format!("规则 ID「{}」重复", rule.id));
            }
            if rule.name.trim().is_empty() || rule.pattern.trim().is_empty() {
                return Err(format!("规则「{}」必须填写名称和匹配模式", rule.id));
            }
            if rule.enabled && rule.bindings.is_empty() {
                return Err(format!(
                    "启用的规则「{}」至少需要绑定一个设备动作",
                    rule.name
                ));
            }
            validate_bindings(&rule.bindings, &devices)
                .map_err(|err| format!("规则「{}」：{err}", rule.name))?;
        }

        validate_bindings(&self.default_bindings, &devices)
            .map_err(|err| format!("默认配置：{err}"))
    }
}

fn validate_bindings(
    bindings: &[RuleBinding],
    devices: &BTreeMap<&str, &DeviceConfig>,
) -> Result<(), String> {
    let mut bound_devices = HashSet::new();
    for binding in bindings {
        let device_id = binding.device_id.as_str();
        let device = devices
            .get(device_id)
            .ok_or_else(|| format!("引用了不存在的设备「{device_id}」"))?;
        if !device.actions.contains_key(&binding.action_id) {
            return Err(format!(
                "设备「{device_id}」没有动作「{}」",
                binding.action_id
            ));
        }
        if !bound_devices.insert(device_id) {
            return Err(format!("设备「{device_id}」最多只能绑定一个动作"));
        }
    }
    Ok(())
}

fn default_true() -> bool {
    true
}

pub fn default_ignored_processes() -> Vec<String> {
    vec![
        "explorer.exe".to_string(),
        "ShellExperienceHost.exe".to_string(),
        "ShellHost.exe".to_string(),
        "SearchHost.exe".to_string(),
        "StartMenuExperienceHost.exe".to_string(),
        "LockApp.exe".to_string(),
        "Taskmgr.exe".to_string(),
        "dwm.exe".to_string(),
        "TabTip.exe".to_string(),
        "TextInputHost.exe".to_string(),
        "NVIDIAShare.exe".to_string(),
        "NVIDIANotification.exe".to_string(),
        "GameBar.exe".to_string(),
        "DiscordOverlayHelper.exe".to_string(),
        "DiscordOverlayHelper64.exe".to_string(),
        "OverwolfOverlayHelper.exe".to_string(),
        "OverwolfBrowser.exe".to_string(),
        "RadeonSoftware.exe".to_string(),
    ]
}

pub fn default_conflicting_processes() -> Vec<String> {
    vec![
        "lghub_agent.exe".to_string(),
        "RazerSynapse.exe".to_string(),
        "SynapseService.exe".to_string(),
        "iCUE.exe".to_string(),
        "SteelSeriesGG.exe".to_string(),
        "ArmouryCrate.exe".to_string(),
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub fallback_debounce_ms: u64,
    #[serde(default = "default_ignored_processes")]
    pub ignored_processes: Vec<String>,
    #[serde(default = "default_conflicting_processes")]
    pub conflicting_processes: Vec<String>,
    pub autostart: bool,
    pub start_minimized: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            fallback_debounce_ms: 120,
            ignored_processes: default_ignored_processes(),
            conflicting_processes: default_conflicting_processes(),
            autostart: false,
            start_minimized: true,
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            settings: Settings::default(),
            devices: Vec::new(),
            rules: Vec::new(),
            default_bindings: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceConfig {
    pub device_id: String,
    pub name: String,
    pub matchers: Vec<HidMatcher>,
    pub actions: BTreeMap<String, Vec<HidPacket>>,
}

impl DeviceConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.device_id.trim().is_empty() || self.device_id.trim() == "__new__" {
            return Err("设备 ID 为空或使用了保留值".to_string());
        }
        if self.matchers.is_empty() {
            return Err(format!("设备「{}」至少需要配置 1 个 HID 匹配器", self.name));
        }
        for (idx, matcher) in self.matchers.iter().enumerate() {
            matcher
                .validate()
                .map_err(|e| format!("设备「{}」第 {} 个匹配器无效：{}", self.name, idx + 1, e))?;
        }
        for (action_id, packets) in &self.actions {
            if action_id.trim().is_empty() {
                return Err(format!("设备「{}」的动作名不能为空", self.name));
            }
            validate_packets(packets)
                .map_err(|err| format!("设备「{}」动作「{action_id}」：{err}", self.name))?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub struct HidMatcher {
    pub transport: String,
    pub vid: String,
    pub pid: String,
    pub usage_page: String,
    pub usage: String,
}

pub type HidMatcherKey = (u16, u16, u16, u16);

impl HidMatcher {
    pub fn key(&self) -> Result<HidMatcherKey, ConfigError> {
        Ok((
            self.vid_u16()?,
            self.pid_u16()?,
            self.usage_page_u16()?,
            self.usage_u16()?,
        ))
    }

    pub fn vid_u16(&self) -> Result<u16, ConfigError> {
        parse_hex_u16(&self.vid)
    }

    pub fn pid_u16(&self) -> Result<u16, ConfigError> {
        parse_hex_u16(&self.pid)
    }

    pub fn usage_page_u16(&self) -> Result<u16, ConfigError> {
        parse_hex_u16(&self.usage_page)
    }

    pub fn usage_u16(&self) -> Result<u16, ConfigError> {
        parse_hex_u16(&self.usage)
    }

    pub fn validate(&self) -> Result<(), String> {
        self.vid_u16()
            .map_err(|e| format!("VID 十六进制值无效 ({}): {e}", self.vid))?;
        self.pid_u16()
            .map_err(|e| format!("PID 十六进制值无效 ({}): {e}", self.pid))?;
        self.usage_page_u16()
            .map_err(|e| format!("UsagePage 十六进制值无效 ({}): {e}", self.usage_page))?;
        self.usage_u16()
            .map_err(|e| format!("Usage 十六进制值无效 ({}): {e}", self.usage))?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum HidReportType {
    Output,
    Feature,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub struct HidPacket {
    #[serde(rename = "type")]
    pub packet_type: HidReportType,
    pub report_id: String,
    pub hex: String,
    #[serde(default)]
    pub delay_ms: u64,
}

impl HidPacket {
    pub fn report_id_u8(&self) -> Result<u8, ConfigError> {
        parse_hex_u8(&self.report_id)
    }

    pub fn payload_bytes(&self) -> Result<Vec<u8>, ConfigError> {
        parse_hex_bytes(&self.hex)
    }

    pub fn validate(&self) -> Result<(), String> {
        self.report_id_u8()
            .map_err(|e| format!("Report ID 十六进制值无效 ({}): {e}", self.report_id))?;
        let payload = self
            .payload_bytes()
            .map_err(|e| format!("报文 Hex 数据无效: {e}"))?;
        if payload.is_empty() {
            return Err("报文 Hex 数据不能为空".to_string());
        }
        if self.delay_ms > MAX_PACKET_DELAY_MS {
            return Err(format!("单条报文延迟不能超过 {MAX_PACKET_DELAY_MS} ms"));
        }
        Ok(())
    }

    /// Build the wire buffer expected by hidapi (`[report_id, payload...]`).
    pub fn to_hidapi_buffer(&self) -> Result<Vec<u8>, ConfigError> {
        let report_id = self.report_id_u8()?;
        let payload = self.payload_bytes()?;
        let mut buf = Vec::with_capacity(1 + payload.len());
        buf.push(report_id);
        buf.extend_from_slice(&payload);
        Ok(buf)
    }
}

pub fn validate_packets(packets: &[HidPacket]) -> Result<(), String> {
    if packets.is_empty() {
        return Err("待发送报文列表不能为空".to_string());
    }
    let mut total_delay = 0;
    for (idx, packet) in packets.iter().enumerate() {
        packet
            .validate()
            .map_err(|err| format!("第 {} 条报文无效：{err}", idx + 1))?;
        total_delay += packet.delay_ms;
        if total_delay > MAX_ACTION_DELAY_MS {
            return Err(format!("动作报文总延迟不能超过 {MAX_ACTION_DELAY_MS} ms"));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum MatchType {
    ProcessName,
    FullPath,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RuleBinding {
    pub device_id: String,
    pub action_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppRule {
    pub id: String,
    pub name: String,
    pub match_type: MatchType,
    pub pattern: String,
    /// Additional process names or executable paths bound to the same rule.
    #[serde(default)]
    pub extra_patterns: Vec<String>,
    /// Optional case-insensitive substring match against the foreground window title.
    #[serde(default)]
    pub window_title_contains: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub bindings: Vec<RuleBinding>,
}

pub fn parse_hex_u16(input: &str) -> Result<u16, ConfigError> {
    let trimmed = input.trim();
    let stripped = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"));
    match stripped {
        Some(hex) => u16::from_str_radix(hex, 16)
            .map_err(|e| ConfigError::InvalidHex(input.to_string(), e.to_string())),
        None => trimmed
            .parse::<u16>()
            .or_else(|_| u16::from_str_radix(trimmed, 16))
            .map_err(|e| ConfigError::InvalidHex(input.to_string(), e.to_string())),
    }
}

pub fn parse_hex_u8(input: &str) -> Result<u8, ConfigError> {
    let trimmed = input.trim();
    let stripped = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"));
    match stripped {
        Some(hex) => u8::from_str_radix(hex, 16)
            .map_err(|e| ConfigError::InvalidHex(input.to_string(), e.to_string())),
        None => trimmed
            .parse::<u8>()
            .or_else(|_| u8::from_str_radix(trimmed, 16))
            .map_err(|e| ConfigError::InvalidHex(input.to_string(), e.to_string())),
    }
}

pub fn parse_hex_bytes(input: &str) -> Result<Vec<u8>, ConfigError> {
    let cleaned: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    if cleaned.len() % 2 != 0 {
        return Err(ConfigError::InvalidHex(
            input.to_string(),
            "odd number of hex digits".to_string(),
        ));
    }
    let mut out = Vec::with_capacity(cleaned.len() / 2);
    for chunk in cleaned.as_bytes().chunks(2) {
        let s = std::str::from_utf8(chunk)
            .map_err(|e| ConfigError::InvalidHex(input.to_string(), e.to_string()))?;
        let byte = u8::from_str_radix(s, 16)
            .map_err(|e| ConfigError::InvalidHex(input.to_string(), e.to_string()))?;
        out.push(byte);
    }
    Ok(out)
}

pub fn format_hex_u16(value: u16) -> String {
    format!("0x{:04x}", value)
}

pub fn format_hex_u8(value: u8) -> String {
    format!("0x{:02x}", value)
}

/// Resolve `%APPDATA%/ProfilePulse/config.json` on Windows (and `$XDG_CONFIG_HOME/ProfilePulse/config.json` on Linux).
pub fn default_config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("ProfilePulse")
}

pub fn default_config_path() -> PathBuf {
    default_config_dir().join("config.json")
}

pub fn merge_missing_case_insensitive(target: &mut Vec<String>, defaults: Vec<String>) -> usize {
    let mut added = 0;
    for item in defaults {
        if !target
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&item))
        {
            target.push(item);
            added += 1;
        }
    }
    added
}

pub fn load_config_from_path(path: &Path) -> Result<AppConfig, ConfigError> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(AppConfig::default()),
        Err(err) => return Err(err.into()),
    };
    let mut cfg: AppConfig = serde_json::from_str(&raw)?;
    if cfg.schema_version > CONFIG_SCHEMA_VERSION {
        return Err(ConfigError::UnsupportedSchema(cfg.schema_version));
    }
    // 旧版删除设备可能留下空规则，保留条件并停用规则，待用户重新绑定。
    for rule in &mut cfg.rules {
        if rule.enabled && rule.bindings.is_empty() {
            rule.enabled = false;
        }
    }
    cfg.settings.fallback_debounce_ms = cfg
        .settings
        .fallback_debounce_ms
        .min(MAX_FALLBACK_DEBOUNCE_MS);
    if let Err(err) = cfg.validate() {
        tracing::warn!(?path, "现有配置需要修正才能保存：{err}");
    }
    Ok(cfg)
}

pub fn save_config_to_path(path: &Path, cfg: &AppConfig) -> Result<(), ConfigError> {
    cfg.validate().map_err(ConfigError::InvalidConfig)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let serialized = serde_json::to_vec_pretty(cfg)?;
    write_config_atomically(path, &serialized)?;
    Ok(())
}

pub fn backup_config_before_import(path: &Path) -> Result<(), String> {
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(format!("读取导入前的配置失败：{err}")),
    };
    // 保留可读取配置的原字节，已有备份也可用于当前文件损坏时恢复。
    if serde_json::from_slice::<AppConfig>(&raw).is_err() {
        return Ok(());
    }
    let backup_path = path.with_file_name("config.json.before-import.bak");
    write_config_atomically(&backup_path, &raw)
        .map_err(|err| format!("写入导入前的配置备份失败：{err}"))
}

fn write_config_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp_path = path.as_os_str().to_os_string();
    tmp_path.push(format!(".{}.tmp", std::process::id()));
    let tmp_path = PathBuf::from(tmp_path);
    let mut tmp = fs::File::create_new(&tmp_path)?;
    let result = tmp.write_all(bytes).and_then(|()| tmp.sync_all());
    drop(tmp);
    let result = result.and_then(|()| fs::rename(&tmp_path, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_device() -> DeviceConfig {
        let mut actions = BTreeMap::new();
        actions.insert(
            "profile_1".to_string(),
            vec![HidPacket {
                packet_type: HidReportType::Output,
                report_id: "0x08".to_string(),
                hex: "0f00000001000000000000000000003d".to_string(),
                delay_ms: 0,
            }],
        );
        DeviceConfig {
            device_id: "mouse-1".to_string(),
            name: "Sample Mouse".to_string(),
            matchers: vec![HidMatcher {
                transport: "2.4g".to_string(),
                vid: "0x1234".to_string(),
                pid: "0x5678".to_string(),
                usage_page: "0xff02".to_string(),
                usage: "0x0002".to_string(),
            }],
            actions,
        }
    }

    #[test]
    fn config_roundtrip_serialization_and_disk_persistence() {
        let mut cfg = AppConfig::default();
        cfg.devices.push(sample_device());
        cfg.rules.push(AppRule {
            id: "rule-1".to_string(),
            name: "App A".to_string(),
            match_type: MatchType::ProcessName,
            pattern: "app_a.exe".to_string(),
            extra_patterns: vec!["app_a_alt.exe".to_string()],
            window_title_contains: String::new(),
            enabled: true,
            bindings: vec![RuleBinding {
                device_id: "mouse-1".to_string(),
                action_id: "profile_1".to_string(),
            }],
        });

        let dir = std::env::temp_dir().join(format!("profilepulse_test_{}", std::process::id()));
        let path = dir.join("config.json");
        save_config_to_path(&path, &cfg).unwrap();
        let loaded = load_config_from_path(&path).unwrap();
        assert_eq!(cfg, loaded);
        backup_config_before_import(&path).unwrap();
        cfg.rules[0].bindings[0].action_id = "已删除".into();
        assert!(save_config_to_path(&path, &cfg).is_err());
        assert_eq!(load_config_from_path(&path).unwrap(), loaded);
        save_config_to_path(&path, &AppConfig::default()).unwrap();
        let backup = dir.join("config.json.before-import.bak");
        assert_eq!(load_config_from_path(&backup).unwrap(), loaded);
        backup_config_before_import(&path).unwrap();
        assert_eq!(
            load_config_from_path(&backup).unwrap(),
            AppConfig::default()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wire_buffer_prepends_report_id() {
        let dev = sample_device();
        let wire = dev.actions["profile_1"][0].to_hidapi_buffer().unwrap();
        assert_eq!(wire.len(), 17);
        assert_eq!(wire[0], 0x08);
        assert_eq!(wire[1], 0x0f);
        assert_eq!(wire[16], 0x3d);
    }

    #[test]
    fn invalid_hex_returns_error() {
        assert!(parse_hex_bytes("abc").is_err());
        assert!(parse_hex_bytes("zz").is_err());
        assert!(parse_hex_u16("0xgggg").is_err());
    }

    #[test]
    fn device_validate_rejects_empty_matchers_and_bad_hex() {
        let mut dev = sample_device();
        assert!(dev.validate().is_ok());

        dev.matchers.clear();
        assert!(dev.validate().is_err());

        let mut dev2 = sample_device();
        dev2.matchers[0].vid = "0xzzzz".to_string();
        assert!(dev2.validate().is_err());

        let mut dev3 = sample_device();
        dev3.actions.get_mut("profile_1").unwrap()[0].hex = "0f0".to_string();
        assert!(dev3.validate().is_err());
    }

    #[test]
    fn merge_defaults_preserves_custom_and_dedups_case_insensitively() {
        let mut list = vec!["EXPLORER.EXE".to_string(), "custom_tool.exe".to_string()];
        let defaults = default_ignored_processes();
        let expected_added = defaults.len() - 1;

        let added = merge_missing_case_insensitive(&mut list, defaults);
        assert_eq!(added, expected_added);
        assert!(list.iter().any(|p| p == "custom_tool.exe"));
        assert!(list.iter().any(|p| p == "NVIDIAShare.exe"));
        assert!(list.iter().any(|p| p == "GameBar.exe"));
        assert_eq!(
            list.iter()
                .filter(|p| p.eq_ignore_ascii_case("explorer.exe"))
                .count(),
            1
        );

        let added_again = merge_missing_case_insensitive(&mut list, default_ignored_processes());
        assert_eq!(added_again, 0);
    }
}
