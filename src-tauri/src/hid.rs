use crate::config::{DeviceConfig, HidMatcher, HidPacket, HidReportType};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum HidError {
    #[error("Device not connected or sleeping (no matching HID interface found)")]
    DeviceNotFound,
    #[error("Invalid matcher or packet config: {0}")]
    InvalidConfig(String),
    #[error("HID I/O error: {0}")]
    Io(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedHidDevice {
    pub vid: String,
    pub pid: String,
    pub usage_page: String,
    pub usage: String,
    pub product_name: String,
    pub manufacturer: String,
    pub path: String,
}

#[derive(Debug, Clone)]
pub struct HidSendStats {
    pub matched_transport: String,
    pub packets_sent: usize,
}

/// Abstract HID I/O trait so all execution & wake-retry logic is unit-testable without hardware.
pub trait HidExecutor: Send + Sync {
    fn send_packets(
        &self,
        matchers: &[HidMatcher],
        packets: &[HidPacket],
    ) -> Result<HidSendStats, HidError>;

    fn enumerate_devices(&self) -> Result<Vec<ConnectedHidDevice>, HidError>;
}

/// Native `hidapi` executor using short-lived handles:
/// open_path -> write/send_feature_report -> immediately drop handle so web drivers never get locked out.
pub struct HidApiExecutor;

impl HidApiExecutor {
    pub fn new() -> Self {
        Self
    }
}

impl Default for HidApiExecutor {
    fn default() -> Self {
        Self::new()
    }
}

impl HidExecutor for HidApiExecutor {
    fn send_packets(
        &self,
        matchers: &[HidMatcher],
        packets: &[HidPacket],
    ) -> Result<HidSendStats, HidError> {
        if matchers.is_empty() {
            return Err(HidError::InvalidConfig("Device has no matchers".into()));
        }

        let api = hidapi::HidApi::new().map_err(|e| HidError::Io(e.to_string()))?;

        let mut target_path = None;
        let mut matched_transport = String::new();

        for matcher in matchers {
            let vid = matcher
                .vid_u16()
                .map_err(|e| HidError::InvalidConfig(e.to_string()))?;
            let pid = matcher
                .pid_u16()
                .map_err(|e| HidError::InvalidConfig(e.to_string()))?;
            let usage_page = matcher
                .usage_page_u16()
                .map_err(|e| HidError::InvalidConfig(e.to_string()))?;
            let usage = matcher
                .usage_u16()
                .map_err(|e| HidError::InvalidConfig(e.to_string()))?;

            if let Some(info) = api.device_list().find(|d| {
                d.vendor_id() == vid
                    && d.product_id() == pid
                    && d.usage_page() == usage_page
                    && d.usage() == usage
            }) {
                target_path = Some(info.path().to_owned());
                matched_transport = matcher.transport.clone();
                break;
            }
        }

        let path = target_path.ok_or(HidError::DeviceNotFound)?;
        let device = api
            .open_path(&path)
            .map_err(|e| HidError::Io(format!("open_path failed: {e}")))?;

        let mut sent = 0usize;
        for (idx, pkt) in packets.iter().enumerate() {
            if idx > 0 && pkt.delay_ms > 0 {
                thread::sleep(Duration::from_millis(pkt.delay_ms));
            } else if idx == 0 && pkt.delay_ms > 0 {
                thread::sleep(Duration::from_millis(pkt.delay_ms));
            }
            let wire = pkt
                .to_hidapi_buffer()
                .map_err(|e| HidError::InvalidConfig(e.to_string()))?;
            match pkt.packet_type {
                HidReportType::Output => {
                    device
                        .write(&wire)
                        .map_err(|e| HidError::Io(format!("output write failed: {e}")))?;
                }
                HidReportType::Feature => {
                    device
                        .send_feature_report(&wire)
                        .map_err(|e| HidError::Io(format!("feature report failed: {e}")))?;
                }
            }
            sent += 1;
        }
        // `device` is dropped immediately here, releasing the OS HID handle.
        drop(device);

        Ok(HidSendStats {
            matched_transport,
            packets_sent: sent,
        })
    }

    fn enumerate_devices(&self) -> Result<Vec<ConnectedHidDevice>, HidError> {
        let api = hidapi::HidApi::new().map_err(|e| HidError::Io(e.to_string()))?;
        let mut out = Vec::new();
        for d in api.device_list() {
            out.push(ConnectedHidDevice {
                vid: crate::config::format_hex_u16(d.vendor_id()),
                pid: crate::config::format_hex_u16(d.product_id()),
                usage_page: crate::config::format_hex_u16(d.usage_page()),
                usage: crate::config::format_hex_u16(d.usage()),
                product_name: d.product_string().unwrap_or("Unknown HID").to_string(),
                manufacturer: d.manufacturer_string().unwrap_or("").to_string(),
                path: d.path().to_string_lossy().to_string(),
            });
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRuntimeState {
    pub device_id: String,
    pub desired_action: Option<String>,
    pub actual_action: Option<String>,
    pub pending_action: Option<String>,
    pub last_transport: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchOutcome {
    Applied { transport: String, packets_sent: usize },
    SkippedIdempotent,
    DeferredPending { reason: String },
    ActionMissing,
}

/// Manages desired/actual/pending state per device, idempotent deduplication,
/// and throttled wake-up retry for sleeping wireless peripherals.
#[derive(Debug, Default)]
pub struct HidDispatchManager {
    states: HashMap<String, DeviceRuntimeState>,
    last_retry_ms: u64,
}

impl HidDispatchManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> Vec<DeviceRuntimeState> {
        let mut list: Vec<_> = self.states.values().cloned().collect();
        list.sort_by(|a, b| a.device_id.cmp(&b.device_id));
        list
    }

    pub fn has_pending(&self) -> bool {
        self.states.values().any(|s| s.pending_action.is_some())
    }

    pub fn reset_device_state(&mut self, device_id: &str) {
        self.states.remove(device_id);
    }

    /// Clear cached `actual_action` on all devices (e.g. after Windows sleep resume or session unlock)
    /// so the next profile sync re-sends packets even if the desired action name has not changed.
    pub fn invalidate_actual_states(&mut self) {
        for state in self.states.values_mut() {
            state.actual_action = None;
        }
    }

    /// Execute an action on a device with idempotency check and sleep-to-pending fallback.
    pub fn apply_action(
        &mut self,
        device: &DeviceConfig,
        action_id: &str,
        force: bool,
        executor: &dyn HidExecutor,
    ) -> DispatchOutcome {
        let Some(packets) = device.actions.get(action_id) else {
            return DispatchOutcome::ActionMissing;
        };

        let entry = self
            .states
            .entry(device.device_id.clone())
            .or_insert_with(|| DeviceRuntimeState {
                device_id: device.device_id.clone(),
                ..Default::default()
            });

        entry.desired_action = Some(action_id.to_string());

        if !force
            && entry.actual_action.as_deref() == Some(action_id)
            && entry.pending_action.is_none()
        {
            return DispatchOutcome::SkippedIdempotent;
        }

        match executor.send_packets(&device.matchers, packets) {
            Ok(stats) => {
                entry.actual_action = Some(action_id.to_string());
                entry.pending_action = None;
                entry.last_transport = Some(stats.matched_transport.clone());
                entry.last_error = None;
                DispatchOutcome::Applied {
                    transport: stats.matched_transport,
                    packets_sent: stats.packets_sent,
                }
            }
            Err(err) => {
                let reason = err.to_string();
                entry.pending_action = Some(action_id.to_string());
                entry.last_error = Some(reason.clone());
                DispatchOutcome::DeferredPending { reason }
            }
        }
    }

    /// Called when an on-demand wake event (WM_INPUT / WM_DEVICECHANGE) fires.
    /// Rate-limited by `min_interval_ms` to avoid flooding HID writes during rapid mouse movement.
    pub fn retry_pending(
        &mut self,
        devices: &[DeviceConfig],
        executor: &dyn HidExecutor,
        now_ms: u64,
        min_interval_ms: u64,
    ) -> Vec<(String, String, DispatchOutcome)> {
        if !self.has_pending() {
            return Vec::new();
        }
        if now_ms.saturating_sub(self.last_retry_ms) < min_interval_ms {
            return Vec::new();
        }
        self.last_retry_ms = now_ms;

        let pending_pairs: Vec<(String, String)> = self
            .states
            .values()
            .filter_map(|s| {
                s.pending_action
                    .as_ref()
                    .map(|act| (s.device_id.clone(), act.clone()))
            })
            .collect();

        let mut results = Vec::new();
        for (device_id, action_id) in pending_pairs {
            if let Some(dev) = devices.iter().find(|d| d.device_id == device_id) {
                let outcome = self.apply_action(dev, &action_id, true, executor);
                results.push((device_id, action_id, outcome));
            } else {
                // Device was deleted from config; clear stale pending entry.
                self.states.remove(&device_id);
            }
        }
        results
    }
}

/// Mock HID executor for automated testing and non-hardware environments.
#[derive(Debug, Default, Clone)]
pub struct MockHidExecutor {
    pub online: Arc<Mutex<bool>>,
    pub sent_log: Arc<Mutex<Vec<(String, Vec<HidPacket>)>>>,
}

impl MockHidExecutor {
    pub fn new(online: bool) -> Self {
        Self {
            online: Arc::new(Mutex::new(online)),
            sent_log: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn set_online(&self, online: bool) {
        *self.online.lock().unwrap() = online;
    }

    pub fn sent_count(&self) -> usize {
        self.sent_log.lock().unwrap().len()
    }
}

impl HidExecutor for MockHidExecutor {
    fn send_packets(
        &self,
        matchers: &[HidMatcher],
        packets: &[HidPacket],
    ) -> Result<HidSendStats, HidError> {
        if !*self.online.lock().unwrap() {
            return Err(HidError::DeviceNotFound);
        }
        let transport = matchers
            .first()
            .map(|m| m.transport.clone())
            .unwrap_or_else(|| "mock".to_string());
        self.sent_log
            .lock()
            .unwrap()
            .push((transport.clone(), packets.to_vec()));
        Ok(HidSendStats {
            matched_transport: transport,
            packets_sent: packets.len(),
        })
    }

    fn enumerate_devices(&self) -> Result<Vec<ConnectedHidDevice>, HidError> {
        Ok(vec![ConnectedHidDevice {
            vid: "0x373b".into(),
            pid: "0x101b".into(),
            usage_page: "0xff02".into(),
            usage: "0x0002".into(),
            product_name: "Generic Wireless Mouse (Mock)".into(),
            manufacturer: "MockVendor".into(),
            path: "mock://wireless-mouse".into(),
        }])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{HidMatcher, HidPacket, HidReportType};
    use std::collections::BTreeMap;

    fn sample_test_device() -> DeviceConfig {
        let mut actions = BTreeMap::new();
        actions.insert(
            "profile_2".into(),
            vec![HidPacket {
                packet_type: HidReportType::Output,
                report_id: "0x08".into(),
                hex: "0f00000001010000000000000000003c".into(),
                delay_ms: 0,
            }],
        );
        actions.insert(
            "profile_3".into(),
            vec![HidPacket {
                packet_type: HidReportType::Output,
                report_id: "0x08".into(),
                hex: "0f00000001020000000000000000003b".into(),
                delay_ms: 0,
            }],
        );
        DeviceConfig {
            device_id: "test_mouse".into(),
            name: "Test Mouse".into(),
            matchers: vec![HidMatcher {
                transport: "2.4g".into(),
                vid: "0x1234".into(),
                pid: "0x5678".into(),
                usage_page: "0xff02".into(),
                usage: "0x0002".into(),
            }],
            actions,
        }
    }

    #[test]
    fn idempotent_skip_prevents_duplicate_writes() {
        let dev = sample_test_device();
        let mock = MockHidExecutor::new(true);
        let mut mgr = HidDispatchManager::new();

        let first = mgr.apply_action(&dev, "profile_2", false, &mock);
        assert!(matches!(first, DispatchOutcome::Applied { packets_sent: 1, .. }));
        assert_eq!(mock.sent_count(), 1);

        let second = mgr.apply_action(&dev, "profile_2", false, &mock);
        assert_eq!(second, DispatchOutcome::SkippedIdempotent);
        assert_eq!(mock.sent_count(), 1);
    }

    #[test]
    fn wireless_sleep_defers_to_pending_and_wake_retries_with_throttle() {
        let dev = sample_test_device();
        let devices = vec![dev.clone()];
        let mock = MockHidExecutor::new(false); // Wireless mouse is asleep
        let mut mgr = HidDispatchManager::new();

        // Attempt switch while asleep -> deferred to pending_action
        let res = mgr.apply_action(&dev, "profile_3", false, &mock);
        assert!(matches!(res, DispatchOutcome::DeferredPending { .. }));
        assert!(mgr.has_pending());
        assert_eq!(mock.sent_count(), 0);

        // Wake event arrives while mouse is still waking -> fails, still pending
        let r1 = mgr.retry_pending(&devices, &mock, 1000, 250);
        assert_eq!(r1.len(), 1);
        assert!(mgr.has_pending());

        // Throttled wake event 100ms later -> skipped (no HID spam)
        let r2 = mgr.retry_pending(&devices, &mock, 1100, 250);
        assert!(r2.is_empty());

        // Mouse wakes up, next wake event after throttle window -> succeeds & clears pending!
        mock.set_online(true);
        let r3 = mgr.retry_pending(&devices, &mock, 1300, 250);
        assert_eq!(r3.len(), 1);
        assert!(matches!(r3[0].2, DispatchOutcome::Applied { .. }));
        assert!(!mgr.has_pending());
        assert_eq!(mock.sent_count(), 1);

        // Subsequent switch to same profile is now idempotently skipped!
        let r4 = mgr.apply_action(&dev, "profile_3", false, &mock);
        assert_eq!(r4, DispatchOutcome::SkippedIdempotent);
        assert_eq!(mock.sent_count(), 1);
    }
}
