use crate::config::{format_hex_u16, format_hex_u8, HidPacket, HidReportType};
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};

pub const BASELINE_DURATION_MS: u64 = 1500;
pub const CAPTURE_WINDOW_MS: u64 = 300;
pub const FLASH_WEAR_PACKET_THRESHOLD: usize = 5;
pub const RECENT_PACKETS_CAPACITY: usize = 30;
const TIMING_TOLERANCE_MS: u64 = 10;

/// Injected before page scripts run in the external WebHID driver window.
/// Never touches `window.__TAURI__`; relays packets via native WebView2 `window.chrome.webview.postMessage`
/// so external CSP `connect-src` policies cannot block capture and no localhost port is opened.
pub const WEBHID_HOOK_SCRIPT: &str = r#"
(function() {
  if (window.__profilepulse_hooked__) return;
  window.__profilepulse_hooked__ = true;

  function postBridge(obj) {
    try {
      const serialized = JSON.stringify(obj);
      if (window.chrome && window.chrome.webview && typeof window.chrome.webview.postMessage === 'function') {
        window.chrome.webview.postMessage(serialized);
      } else if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.profilepulse) {
        window.webkit.messageHandlers.profilepulse.postMessage(serialized);
      }
    } catch (_) {
      // Never break the host peripheral web driver.
    }
  }

  function sendPing() {
    postBridge({
      __profilepulse_hid_ping__: true,
      hasWebHid: typeof navigator !== 'undefined' && typeof navigator.hid !== 'undefined'
    });
  }

  sendPing();
  if (typeof document !== 'undefined') {
    document.addEventListener('DOMContentLoaded', sendPing, { once: true });
  }
  setTimeout(sendPing, 600);

  function toHex(data) {
    let bytes;
    if (data instanceof Uint8Array) {
      bytes = data;
    } else if (ArrayBuffer.isView(data)) {
      bytes = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
    } else if (data instanceof ArrayBuffer) {
      bytes = new Uint8Array(data);
    } else {
      bytes = new Uint8Array(0);
    }
    let hex = '';
    for (let i = 0; i < bytes.length; i++) {
      hex += bytes[i].toString(16).padStart(2, '0');
    }
    return hex;
  }

  function resolveCollection(device, reportId, reportType) {
    const cols = Array.isArray(device.collections) ? device.collections : [];
    const key = reportType === 'feature' ? 'featureReports' : 'outputReports';

    for (const col of cols) {
      const reports = Array.isArray(col[key]) ? col[key] : [];
      if (reports.some((r) => r && r.reportId === reportId)) {
        return { usagePage: col.usagePage || 0, usage: col.usage || 0, resolvedBy: 'exact' };
      }
    }
    // Fallback 1: vendor-defined usage page (>= 0xff00)
    const vendorCol = cols.find((c) => typeof c.usagePage === 'number' && c.usagePage >= 0xff00);
    if (vendorCol) {
      return { usagePage: vendorCol.usagePage, usage: vendorCol.usage || 0, resolvedBy: 'vendor-fallback' };
    }
    // Fallback 2: first available collection
    if (cols.length > 0) {
      return { usagePage: cols[0].usagePage || 0, usage: cols[0].usage || 0, resolvedBy: 'first-fallback' };
    }
    return { usagePage: 0, usage: 0, resolvedBy: 'unknown' };
  }

  function emitPacket(device, reportType, reportId, data) {
    try {
      const col = resolveCollection(device, reportId, reportType);
      postBridge({
        __profilepulse_hid__: true,
        vendorId: device.vendorId || 0,
        productId: device.productId || 0,
        productName: device.productName || 'Unknown WebHID Device',
        usagePage: col.usagePage,
        usage: col.usage,
        resolvedBy: col.resolvedBy,
        reportType: reportType,
        reportId: reportId & 0xff,
        hex: toHex(data),
        ts: Date.now()
      });
    } catch (_) {
      // Never break the host peripheral web driver.
    }
  }

  if (typeof HIDDevice !== 'undefined' && HIDDevice.prototype) {
    const origSendReport = HIDDevice.prototype.sendReport;
    if (typeof origSendReport === 'function') {
      HIDDevice.prototype.sendReport = function(reportId, data) {
        emitPacket(this, 'output', reportId, data);
        return origSendReport.apply(this, arguments);
      };
    }

    const origSendFeature = HIDDevice.prototype.sendFeatureReport;
    if (typeof origSendFeature === 'function') {
      HIDDevice.prototype.sendFeatureReport = function(reportId, data) {
        emitPacket(this, 'feature', reportId, data);
        return origSendFeature.apply(this, arguments);
      };
    }
  }
})();
"#;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnifferBridgePing {
    #[serde(rename = "__profilepulse_hid_ping__", default)]
    pub ping: bool,
    #[serde(default)]
    pub has_web_hid: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapturedRawPacket {
    #[serde(rename = "__profilepulse_hid__", default)]
    pub marker: bool,
    pub vendor_id: u16,
    pub product_id: u16,
    pub product_name: String,
    pub usage_page: u16,
    pub usage: u16,
    #[serde(default)]
    pub resolved_by: String,
    pub report_type: HidReportType,
    pub report_id: u8,
    pub hex: String,
    pub ts: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecentRawPacket {
    pub id: u64,
    pub vendor_id: String,
    pub product_id: String,
    pub product_name: String,
    pub usage_page: String,
    pub usage: String,
    pub report_type: HidReportType,
    pub report_id: String,
    pub hex: String,
    pub ts: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PacketFingerprint {
    vendor_id: u16,
    product_id: u16,
    usage_page: u16,
    usage: u16,
    report_type: HidReportType,
    report_id: u8,
    hex: String,
}

impl From<&CapturedRawPacket> for PacketFingerprint {
    fn from(p: &CapturedRawPacket) -> Self {
        Self {
            vendor_id: p.vendor_id,
            product_id: p.product_id,
            usage_page: p.usage_page,
            usage: p.usage,
            report_type: p.report_type,
            report_id: p.report_id,
            hex: p.hex.to_ascii_lowercase(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecordedSequence {
    pub vendor_id: String,
    pub product_id: String,
    pub product_name: String,
    pub usage_page: String,
    pub usage: String,
    pub packets: Vec<HidPacket>,
    pub filtered_noise_count: usize,
    pub flash_wear_warning: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SnifferPhase {
    Idle,
    SamplingBaseline,
    WaitingForAction,
    CapturingWindow,
    Completed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnifferStatusSnapshot {
    pub phase: SnifferPhase,
    pub bridge_connected: bool,
    pub web_hid_available: bool,
    pub baseline_noise_count: usize,
    pub captured_count: usize,
    pub total_seen_packets: usize,
    pub recent_packets: Vec<RecentRawPacket>,
    pub result: Option<RecordedSequence>,
    pub verify_diff: Option<StabilityDiffResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PacketByteDiff {
    pub packet_index: usize,
    pub first_hex: String,
    pub second_hex: String,
    pub changed_byte_offsets: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum StabilityVerdict {
    StaticPerfect,
    DynamicMismatch,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StabilityDiffResult {
    pub verdict: StabilityVerdict,
    pub message: String,
    pub packet_count_first: usize,
    pub packet_count_second: usize,
    pub diffs: Vec<PacketByteDiff>,
}

/// Three-stage intelligent denoising & safety-verification state machine:
/// 1. 1.5s silent baseline sampling -> builds heartbeat/battery polling noise blacklist.
/// 2. Action capture window -> locks onto first non-noise packet, captures for 300ms with relative `delayMs`, then auto-finishes.
/// 3. Safety checks -> Flash wear warning (>5 packets) & two-click static vs. dynamic Diff verification.
///
/// Also keeps a live ring buffer of recent raw packets even during `Idle` so user actions are never silently lost.
#[derive(Debug)]
pub struct SnifferSession {
    phase: SnifferPhase,
    bridge_connected: bool,
    web_hid_available: bool,
    baseline_started_ms: u64,
    first_action_packet_ms: u64,
    noise_blacklist: HashSet<PacketFingerprint>,
    filtered_noise_count: usize,
    total_seen_packets: usize,
    last_recent_packet_id: u64,
    recent_packets: VecDeque<RecentRawPacket>,
    active_device: Option<(u16, u16, String, u16, u16)>,
    captured_raw: Vec<(u64, HidPacket)>,
    last_completed: Option<RecordedSequence>,
    verify_baseline: Option<RecordedSequence>,
    verify_diff: Option<StabilityDiffResult>,
}

impl Default for SnifferSession {
    fn default() -> Self {
        Self::new()
    }
}

impl SnifferSession {
    pub fn new() -> Self {
        Self {
            phase: SnifferPhase::Idle,
            bridge_connected: false,
            web_hid_available: false,
            baseline_started_ms: 0,
            first_action_packet_ms: 0,
            noise_blacklist: HashSet::new(),
            filtered_noise_count: 0,
            total_seen_packets: 0,
            last_recent_packet_id: 0,
            recent_packets: VecDeque::with_capacity(RECENT_PACKETS_CAPACITY),
            active_device: None,
            captured_raw: Vec::new(),
            last_completed: None,
            verify_baseline: None,
            verify_diff: None,
        }
    }

    pub fn record_bridge_ping(&mut self, has_web_hid: bool) {
        self.bridge_connected = true;
        self.web_hid_available = has_web_hid;
    }

    pub fn set_bridge_disconnected(&mut self) {
        self.bridge_connected = false;
    }

    pub fn start_recording(&mut self, now_ms: u64, is_verification_pass: bool) {
        if is_verification_pass {
            self.verify_baseline = self.last_completed.clone();
            self.verify_diff = None;
        } else {
            self.verify_baseline = None;
            self.verify_diff = None;
            self.last_completed = None;
        }
        self.phase = SnifferPhase::SamplingBaseline;
        self.baseline_started_ms = now_ms;
        self.first_action_packet_ms = 0;
        self.noise_blacklist.clear();
        self.filtered_noise_count = 0;
        self.active_device = None;
        self.captured_raw.clear();
    }

    pub fn reset(&mut self) {
        *self = Self {
            bridge_connected: self.bridge_connected,
            web_hid_available: self.web_hid_available,
            // 界面可能仍持有重置前的报文 ID，下一轮继续递增。
            last_recent_packet_id: self.last_recent_packet_id,
            ..Self::new()
        };
    }

    /// Promote a single raw packet from the live stream into the active RecordedSequence.
    pub fn select_recent_packet(&mut self, id: u64) -> Option<RecordedSequence> {
        let raw = self.recent_packets.iter().find(|raw| raw.id == id)?.clone();
        let seq = RecordedSequence {
            vendor_id: raw.vendor_id,
            product_id: raw.product_id,
            product_name: raw.product_name,
            usage_page: raw.usage_page,
            usage: raw.usage,
            packets: vec![HidPacket {
                packet_type: raw.report_type,
                report_id: raw.report_id,
                hex: raw.hex,
                delay_ms: 0,
            }],
            filtered_noise_count: 0,
            flash_wear_warning: false,
        };
        self.phase = SnifferPhase::Completed;
        self.verify_diff = None;
        self.last_completed = Some(seq.clone());
        Some(seq)
    }

    pub fn phase(&self) -> &SnifferPhase {
        &self.phase
    }

    /// True when the sniffer is actively counting down a baseline or capture window
    /// and needs periodic timer ticks.
    pub fn needs_timer_tick(&self) -> bool {
        matches!(
            self.phase,
            SnifferPhase::SamplingBaseline | SnifferPhase::CapturingWindow
        )
    }

    /// Advance time-based phase transitions (baseline 1500ms end, capture window 300ms end).
    pub fn tick(&mut self, now_ms: u64) -> Option<RecordedSequence> {
        match self.phase {
            SnifferPhase::SamplingBaseline => {
                if now_ms.saturating_sub(self.baseline_started_ms) >= BASELINE_DURATION_MS {
                    self.phase = SnifferPhase::WaitingForAction;
                }
                None
            }
            SnifferPhase::CapturingWindow => {
                if now_ms.saturating_sub(self.first_action_packet_ms) >= CAPTURE_WINDOW_MS {
                    Some(self.finalize_capture())
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Ingest a raw WebHID packet from the sniffer window.
    pub fn ingest_packet(&mut self, pkt: CapturedRawPacket) -> Option<RecordedSequence> {
        self.bridge_connected = true;
        self.web_hid_available = true;
        self.total_seen_packets += 1;
        self.last_recent_packet_id += 1;
        let ts = pkt.ts;

        // Always record into the live recent-packet ring buffer (newest first)
        // so packets sent while Idle are still visible and selectable.
        if self.recent_packets.len() >= RECENT_PACKETS_CAPACITY {
            self.recent_packets.pop_back();
        }
        self.recent_packets.push_front(RecentRawPacket {
            id: self.last_recent_packet_id,
            vendor_id: format_hex_u16(pkt.vendor_id),
            product_id: format_hex_u16(pkt.product_id),
            product_name: pkt.product_name.clone(),
            usage_page: format_hex_u16(pkt.usage_page),
            usage: format_hex_u16(pkt.usage),
            report_type: pkt.report_type,
            report_id: format_hex_u8(pkt.report_id),
            hex: pkt.hex.to_ascii_lowercase(),
            ts,
        });

        // First advance phase if time already elapsed.
        if let Some(done) = self.tick(ts) {
            return Some(done);
        }

        let fp = PacketFingerprint::from(&pkt);

        match self.phase {
            SnifferPhase::Idle | SnifferPhase::Completed => None,
            SnifferPhase::SamplingBaseline => {
                self.noise_blacklist.insert(fp);
                None
            }
            SnifferPhase::WaitingForAction => {
                if self.noise_blacklist.contains(&fp) {
                    self.filtered_noise_count += 1;
                    return None;
                }
                // First non-noise packet starts the 300ms precision capture window!
                self.phase = SnifferPhase::CapturingWindow;
                self.first_action_packet_ms = ts;
                self.active_device = Some((
                    pkt.vendor_id,
                    pkt.product_id,
                    pkt.product_name.clone(),
                    pkt.usage_page,
                    pkt.usage,
                ));
                self.captured_raw.push((
                    ts,
                    HidPacket {
                        packet_type: pkt.report_type,
                        report_id: format_hex_u8(pkt.report_id),
                        hex: pkt.hex.to_ascii_lowercase(),
                        delay_ms: 0,
                    },
                ));
                None
            }
            SnifferPhase::CapturingWindow => {
                // 仅将首包所属 HID 接口的报文纳入回放序列。
                let (vid, pid, _, usage_page, usage) = self.active_device.as_ref()?;
                if (*vid, *pid, *usage_page, *usage)
                    != (pkt.vendor_id, pkt.product_id, pkt.usage_page, pkt.usage)
                {
                    return None;
                }
                if self.noise_blacklist.contains(&fp) {
                    self.filtered_noise_count += 1;
                    return None;
                }
                let prev_ts = self
                    .captured_raw
                    .last()
                    .map(|(t, _)| *t)
                    .unwrap_or(self.first_action_packet_ms);
                let rel_delay = ts.saturating_sub(prev_ts).min(CAPTURE_WINDOW_MS);
                self.captured_raw.push((
                    ts,
                    HidPacket {
                        packet_type: pkt.report_type,
                        report_id: format_hex_u8(pkt.report_id),
                        hex: pkt.hex.to_ascii_lowercase(),
                        delay_ms: rel_delay,
                    },
                ));
                None
            }
        }
    }

    fn finalize_capture(&mut self) -> RecordedSequence {
        self.phase = SnifferPhase::Completed;
        let (vid, pid, product_name, usage_page, usage) =
            self.active_device
                .clone()
                .unwrap_or((0, 0, "Unknown".into(), 0, 0));
        let packets: Vec<HidPacket> = self.captured_raw.iter().map(|(_, p)| p.clone()).collect();
        let flash_wear_warning = packets.len() > FLASH_WEAR_PACKET_THRESHOLD;

        let seq = RecordedSequence {
            vendor_id: format_hex_u16(vid),
            product_id: format_hex_u16(pid),
            product_name,
            usage_page: format_hex_u16(usage_page),
            usage: format_hex_u16(usage),
            packets,
            filtered_noise_count: self.filtered_noise_count,
            flash_wear_warning,
        };

        if let Some(ref baseline) = self.verify_baseline {
            self.verify_diff = Some(compare_recordings(baseline, &seq));
        } else {
            self.last_completed = Some(seq.clone());
        }

        seq
    }

    pub fn snapshot(&self) -> SnifferStatusSnapshot {
        SnifferStatusSnapshot {
            phase: self.phase.clone(),
            bridge_connected: self.bridge_connected,
            web_hid_available: self.web_hid_available,
            baseline_noise_count: self.noise_blacklist.len(),
            captured_count: self.captured_raw.len(),
            total_seen_packets: self.total_seen_packets,
            recent_packets: self.recent_packets.iter().cloned().collect(),
            result: self.last_completed.clone(),
            verify_diff: self.verify_diff.clone(),
        }
    }
}

/// Compare the HID interface, reports and relative timing of two recordings.
pub fn compare_recordings(
    first: &RecordedSequence,
    second: &RecordedSequence,
) -> StabilityDiffResult {
    let mut diffs = Vec::new();
    let mut timing_diffs = Vec::new();
    let max_len = first.packets.len().max(second.packets.len());

    for idx in 0..max_len {
        let p1 = first.packets.get(idx);
        let p2 = second.packets.get(idx);
        match (p1, p2) {
            (Some(a), Some(b)) => {
                if a.packet_type != b.packet_type
                    || !a.report_id.eq_ignore_ascii_case(&b.report_id)
                    || !a.hex.eq_ignore_ascii_case(&b.hex)
                {
                    let changed = diff_hex_byte_offsets(&a.hex, &b.hex);
                    diffs.push(PacketByteDiff {
                        packet_index: idx,
                        first_hex: a.hex.clone(),
                        second_hex: b.hex.clone(),
                        changed_byte_offsets: changed,
                    });
                }
                if a.delay_ms.abs_diff(b.delay_ms) > TIMING_TOLERANCE_MS {
                    timing_diffs.push(format!(
                        "第 {} 包（{} ms / {} ms）",
                        idx + 1,
                        a.delay_ms,
                        b.delay_ms
                    ));
                }
            }
            (Some(a), None) => {
                diffs.push(PacketByteDiff {
                    packet_index: idx,
                    first_hex: a.hex.clone(),
                    second_hex: "<missing>".to_string(),
                    changed_byte_offsets: Vec::new(),
                });
            }
            (None, Some(b)) => {
                diffs.push(PacketByteDiff {
                    packet_index: idx,
                    first_hex: "<missing>".to_string(),
                    second_hex: b.hex.clone(),
                    changed_byte_offsets: Vec::new(),
                });
            }
            (None, None) => {}
        }
    }

    let mut messages = Vec::new();
    if !first.vendor_id.eq_ignore_ascii_case(&second.vendor_id)
        || !first.product_id.eq_ignore_ascii_case(&second.product_id)
        || !first.usage_page.eq_ignore_ascii_case(&second.usage_page)
        || !first.usage.eq_ignore_ascii_case(&second.usage)
    {
        messages.push("两次录制的 HID 设备接口不同（VID/PID/UsagePage/Usage）。".to_string());
    }
    if !diffs.is_empty() {
        messages.push(format!("两次录制有 {} 个报文位置存在差异。", diffs.len()));
    }
    if !timing_diffs.is_empty() {
        messages.push(format!(
            "报文间隔相差超过 {TIMING_TOLERANCE_MS} ms 的位置为 {}。",
            timing_diffs.join("、")
        ));
    }
    let (verdict, message) = if messages.is_empty() {
        (
            StabilityVerdict::StaticPerfect,
            format!("两次录制的设备接口和报文一致，报文间隔差均在 {TIMING_TOLERANCE_MS} ms 内。"),
        )
    } else {
        (StabilityVerdict::DynamicMismatch, messages.join(""))
    };
    StabilityDiffResult {
        verdict,
        message,
        packet_count_first: first.packets.len(),
        packet_count_second: second.packets.len(),
        diffs,
    }
}

fn diff_hex_byte_offsets(hex_a: &str, hex_b: &str) -> Vec<usize> {
    let a = hex_a.as_bytes();
    let b = hex_b.as_bytes();
    let max_bytes = a.len().max(b.len()).div_ceil(2);
    let mut offsets = Vec::new();
    for i in 0..max_bytes {
        let sa = a.get(i * 2..((i * 2 + 2).min(a.len())));
        let sb = b.get(i * 2..((i * 2 + 2).min(b.len())));
        if !sa
            .unwrap_or_default()
            .eq_ignore_ascii_case(sb.unwrap_or_default())
        {
            offsets.push(i);
        }
    }
    offsets
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_pkt(hex: &str, ts: u64) -> CapturedRawPacket {
        CapturedRawPacket {
            marker: true,
            vendor_id: 0x373b,
            product_id: 0x101b,
            product_name: "ATK F1 Pro".to_string(),
            usage_page: 0xff02,
            usage: 0x0002,
            resolved_by: "exact".to_string(),
            report_type: HidReportType::Output,
            report_id: 0x08,
            hex: hex.to_string(),
            ts,
        }
    }

    #[test]
    fn three_stage_denoising_filters_heartbeat_and_truncates_at_300ms() {
        let mut session = SnifferSession::new();
        session.start_recording(1000, false);

        // Stage 1 (1000..2500ms): heartbeat / battery query noise
        assert!(session
            .ingest_packet(raw_pkt("04000000000000000000000000000049", 1200))
            .is_none());
        assert!(session
            .ingest_packet(raw_pkt("04000000000000000000000000000049", 2100))
            .is_none());
        assert_eq!(session.phase(), &SnifferPhase::SamplingBaseline);

        // Baseline completes at 2500ms
        assert!(session.tick(2500).is_none());
        assert_eq!(session.phase(), &SnifferPhase::WaitingForAction);

        // Noise packet during WaitingForAction is silently ignored
        assert!(session
            .ingest_packet(raw_pkt("04000000000000000000000000000049", 2700))
            .is_none());
        assert_eq!(session.phase(), &SnifferPhase::WaitingForAction);

        // Stage 2: User clicks profile 2 at 3000ms -> starts 300ms window
        assert!(session
            .ingest_packet(raw_pkt("0f00000001010000000000000000003c", 3000))
            .is_none());
        assert_eq!(session.phase(), &SnifferPhase::CapturingWindow);

        let mut other_interface = raw_pkt("abcd", 3020);
        other_interface.usage += 1;
        session.ingest_packet(other_interface);
        // Secondary action packet 45ms later -> captured with delayMs = 45
        assert!(session
            .ingest_packet(raw_pkt("0f00000002010000000000000000003b", 3045))
            .is_none());

        // Heartbeat inside 300ms window -> still filtered
        assert!(session
            .ingest_packet(raw_pkt("04000000000000000000000000000049", 3150))
            .is_none());

        // UI readback flood at 4000ms (> 300ms after 3000ms) -> auto-finalizes and drops readback!
        let completed = session
            .ingest_packet(raw_pkt("aa000000000000000000000000000001", 4000))
            .expect("should auto-complete after 300ms window");

        assert_eq!(completed.packets.len(), 2);
        assert_eq!(completed.packets[0].delay_ms, 0);
        assert_eq!(completed.packets[1].delay_ms, 45);
        assert_eq!(completed.filtered_noise_count, 2);
        assert!(!completed.flash_wear_warning);
    }

    #[test]
    fn flash_wear_warning_triggers_above_five_packets() {
        let mut session = SnifferSession::new();
        session.start_recording(0, false);
        session.tick(1500);

        for i in 0..6u64 {
            session.ingest_packet(raw_pkt(&format!("0f000000010{i}0000"), 2000 + i * 20));
        }
        let seq = session.tick(2350).expect("window should complete");
        assert_eq!(seq.packets.len(), 6);
        assert!(seq.flash_wear_warning);
    }

    #[test]
    fn double_click_diff_detects_static_and_dynamic_protocols() {
        let make_seq = |hex: &str| RecordedSequence {
            vendor_id: "0x373b".into(),
            product_id: "0x101b".into(),
            product_name: "ATK F1 Pro".into(),
            usage_page: "0xff02".into(),
            usage: "0x0002".into(),
            packets: vec![HidPacket {
                packet_type: HidReportType::Output,
                report_id: "0x08".into(),
                hex: hex.into(),
                delay_ms: 0,
            }],
            filtered_noise_count: 0,
            flash_wear_warning: false,
        };

        let s1 = make_seq("0f00000001010000000000000000003c");
        let s2 = make_seq("0f00000001010000000000000000003c");
        let ok = compare_recordings(&s1, &s2);
        assert_eq!(ok.verdict, StabilityVerdict::StaticPerfect);
        assert!(ok.diffs.is_empty());

        let mut changed = s2.clone();
        changed.usage = "0x0003".into();
        assert_eq!(
            compare_recordings(&s1, &changed).verdict,
            StabilityVerdict::DynamicMismatch
        );
        changed = s2;
        changed.packets[0].delay_ms = 11;
        assert_eq!(
            compare_recordings(&s1, &changed).verdict,
            StabilityVerdict::DynamicMismatch
        );

        let s3 = make_seq("0f01000001010000000000000000003b");
        let bad = compare_recordings(&s1, &s3);
        assert_eq!(bad.verdict, StabilityVerdict::DynamicMismatch);
        assert_eq!(bad.diffs.len(), 1);
        assert_eq!(bad.diffs[0].changed_byte_offsets, vec![1, 15]);
    }

    #[test]
    fn idle_packets_are_retained_in_recent_stream_and_selectable() {
        let mut session = SnifferSession::new();
        assert!(session
            .ingest_packet(raw_pkt("0f00000001020000000000000000003b", 500))
            .is_none());
        let snap = session.snapshot();
        assert!(snap.bridge_connected);
        assert!(snap.web_hid_available);
        assert_eq!(snap.recent_packets.len(), 1);
        assert_eq!(
            snap.recent_packets[0].hex,
            "0f00000001020000000000000000003b"
        );

        session.ingest_packet(raw_pkt("abcd", 501));
        let selected = session
            .select_recent_packet(snap.recent_packets[0].id)
            .expect("should select packet");
        assert_eq!(selected.packets.len(), 1);
        assert_eq!(selected.packets[0].hex, snap.recent_packets[0].hex);
        assert_eq!(selected.vendor_id, "0x373b");
        assert_eq!(session.phase(), &SnifferPhase::Completed);
        session.reset();
        session.ingest_packet(raw_pkt("abcd", 502));
        assert!(session
            .select_recent_packet(snap.recent_packets[0].id)
            .is_none());
    }
}
