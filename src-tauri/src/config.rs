use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub const CONFIG_SCHEMA_VERSION: u32 = 2;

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
    #[serde(default = "default_true")]
    pub conflict_warning_enabled: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            fallback_debounce_ms: 120,
            ignored_processes: default_ignored_processes(),
            conflicting_processes: default_conflicting_processes(),
            autostart: false,
            start_minimized: true,
            conflict_warning_enabled: true,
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub struct HidMatcher {
    pub transport: String,
    pub vid: String,
    pub pid: String,
    pub usage_page: String,
    pub usage: String,
}

impl HidMatcher {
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

fn merge_missing_case_insensitive(target: &mut Vec<String>, defaults: Vec<String>) -> bool {
    let mut changed = false;
    for item in defaults {
        if !target.iter().any(|existing| existing.eq_ignore_ascii_case(&item)) {
            target.push(item);
            changed = true;
        }
    }
    changed
}

pub fn load_config_from_path(path: &Path) -> Result<AppConfig, ConfigError> {
    if !path.exists() {
        return Ok(AppConfig::default());
    }
    let raw = fs::read_to_string(path)?;
    let mut cfg: AppConfig = serde_json::from_str(&raw)?;
    if cfg.schema_version > CONFIG_SCHEMA_VERSION {
        return Err(ConfigError::UnsupportedSchema(cfg.schema_version));
    }
    if cfg.schema_version < CONFIG_SCHEMA_VERSION {
        let _ = merge_missing_case_insensitive(
            &mut cfg.settings.ignored_processes,
            default_ignored_processes(),
        );
        let _ = merge_missing_case_insensitive(
            &mut cfg.settings.conflicting_processes,
            default_conflicting_processes(),
        );
        cfg.schema_version = CONFIG_SCHEMA_VERSION;
        let _ = save_config_to_path(path, &cfg);
    }
    Ok(cfg)
}

pub fn save_config_to_path(path: &Path, cfg: &AppConfig) -> Result<(), ConfigError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = path.with_extension("json.tmp");
    let serialized = serde_json::to_string_pretty(cfg)?;
    fs::write(&tmp_path, serialized)?;
    fs::rename(&tmp_path, path)?;
    Ok(())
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
    fn schema_v1_migrates_new_default_ignored_processes() {
        let dir = std::env::temp_dir().join(format!("profilepulse_mig_{}", std::process::id()));
        let path = dir.join("config.json");
        let mut old_cfg = AppConfig::default();
        old_cfg.schema_version = 1;
        old_cfg.settings.ignored_processes = vec!["explorer.exe".into(), "custom_tool.exe".into()];
        save_config_to_path(&path, &old_cfg).unwrap();

        let migrated = load_config_from_path(&path).unwrap();
        assert_eq!(migrated.schema_version, CONFIG_SCHEMA_VERSION);
        assert!(migrated.settings.ignored_processes.iter().any(|p| p == "custom_tool.exe"));
        assert!(migrated.settings.ignored_processes.iter().any(|p| p == "NVIDIAShare.exe"));
        assert!(migrated.settings.ignored_processes.iter().any(|p| p == "GameBar.exe"));
        let _ = fs::remove_dir_all(&dir);
    }
}
