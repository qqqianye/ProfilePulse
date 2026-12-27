use crate::runtime::CoreRuntime;
use crate::sniffer::{CapturedRawPacket, SnifferBridgePing, WEBHID_HOOK_SCRIPT};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{
    AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
use url::{Host, Url};

pub const SNIFFER_WINDOW_LABEL: &str = "sniffer";
const MAX_WEBMESSAGE_BYTES: usize = 16 * 1024;
const MAX_PACKET_HEX_CHARS: usize = 4096;
const MAX_PRODUCT_NAME_CHARS: usize = 128;

static SNIFFER_GENERATION: AtomicU64 = AtomicU64::new(0);

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn is_allowed_sniffer_url(parsed: &Url) -> bool {
    match parsed.scheme() {
        "https" => true,
        "http" => match parsed.host() {
            Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        },
        _ => false,
    }
}

fn sanitize_incoming_packet(
    mut pkt: CapturedRawPacket,
    server_now_ms: u64,
) -> Option<CapturedRawPacket> {
    if !pkt.marker {
        return None;
    }
    if pkt.hex.len() > MAX_PACKET_HEX_CHARS
        || pkt.hex.len() % 2 != 0
        || !pkt.hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    if pkt.product_name.chars().count() > MAX_PRODUCT_NAME_CHARS {
        pkt.product_name = pkt
            .product_name
            .chars()
            .take(MAX_PRODUCT_NAME_CHARS)
            .collect();
    }
    // Always overwrite timestamp with Rust's own clock so untrusted pages cannot forge delay_ms.
    pkt.ts = server_now_ms;
    Some(pkt)
}

/// Open an isolated WebView2 window for an external peripheral web driver.
/// Must be invoked from an `async` Tauri command so WebView2 COM creation never deadlocks the UI thread.
pub async fn open_sniffer_window(
    app: &AppHandle,
    runtime: Arc<CoreRuntime>,
    raw_url: &str,
) -> Result<(), String> {
    let parsed = Url::parse(raw_url.trim()).map_err(|e| format!("无效的网址: {e}"))?;
    if !is_allowed_sniffer_url(&parsed) {
        return Err(
            "仅允许打开 https:// 网址，或本机 http://localhost / 127.0.0.1 / [::1] 调试地址"
                .to_string(),
        );
    }

    tracing::info!(
        "Opening learning browser window for host: {}",
        parsed.host_str().unwrap_or_default()
    );

    let my_gen = SNIFFER_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;

    if let Some(existing) = app.get_webview_window(SNIFFER_WINDOW_LABEL) {
        let _ = existing.destroy();
        for _ in 0..25 {
            if app.get_webview_window(SNIFFER_WINDOW_LABEL).is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    runtime.sniffer.lock().unwrap().set_bridge_disconnected();

    let window = WebviewWindowBuilder::new(app, SNIFFER_WINDOW_LABEL, WebviewUrl::External(parsed))
        .title("ProfilePulse - 网页驱动抓包")
        .inner_size(1180.0, 780.0)
        .center()
        .initialization_script(WEBHID_HOOK_SCRIPT)
        .build()
        .map_err(|e| format!("无法打开网页抓包窗口: {e}"))?;

    let app_for_events = app.clone();
    let rt_for_events = Arc::clone(&runtime);
    let win_for_close = window.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::CloseRequested { api, .. } => {
            tracing::info!("Learning browser close requested by user.");
            api.prevent_close();
            let win = win_for_close.clone();
            tauri::async_runtime::spawn(async move {
                let _ = win.destroy();
            });
        }
        WindowEvent::Destroyed => {
            tracing::info!("Learning browser window destroyed (gen={my_gen}).");
            if SNIFFER_GENERATION.load(Ordering::SeqCst) == my_gen {
                rt_for_events
                    .sniffer
                    .lock()
                    .unwrap()
                    .set_bridge_disconnected();
                let _ = app_for_events.emit("sniffer-updated", ());
            }
        }
        _ => {}
    });

    attach_webmessage_bridge(&window, runtime, app.clone())?;
    let _ = app.emit("sniffer-updated", ());
    Ok(())
}

pub fn close_sniffer_window(app: &AppHandle) -> bool {
    if let Some(win) = app.get_webview_window(SNIFFER_WINDOW_LABEL) {
        tracing::info!("Closing learning browser window programmatically.");
        let _ = win.destroy();
        let _ = app.emit("sniffer-updated", ());
        true
    } else {
        false
    }
}

pub fn is_sniffer_window_open(app: &AppHandle) -> bool {
    app.get_webview_window(SNIFFER_WINDOW_LABEL).is_some()
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn handle_incoming_webmessage(
    json_str: &str,
    runtime: &CoreRuntime,
    app_handle: &AppHandle,
) {
    if json_str.len() > MAX_WEBMESSAGE_BYTES {
        tracing::warn!(
            "Dropped oversized WebMessage from sniffer ({} bytes > {} limit)",
            json_str.len(),
            MAX_WEBMESSAGE_BYTES
        );
        return;
    }

    if let Some(ping) = serde_json::from_str::<SnifferBridgePing>(json_str)
        .ok()
        .filter(|p| p.ping)
    {
        tracing::info!(
            "Learning browser bridge connected (hasWebHid={})",
            ping.has_web_hid
        );
        runtime
            .sniffer
            .lock()
            .unwrap()
            .record_bridge_ping(ping.has_web_hid);
        let _ = app_handle.emit("sniffer-updated", ());
        return;
    }

    let Ok(raw_pkt) = serde_json::from_str::<CapturedRawPacket>(json_str) else {
        return;
    };
    let Some(pkt) = sanitize_incoming_packet(raw_pkt, now_epoch_ms()) else {
        return;
    };

    tracing::debug!(
        "Captured WebHID packet: vid=0x{:04x} pid=0x{:04x} up=0x{:04x} u=0x{:04x} type={:?} id=0x{:02x} hex={}",
        pkt.vendor_id,
        pkt.product_id,
        pkt.usage_page,
        pkt.usage,
        pkt.report_type,
        pkt.report_id,
        pkt.hex
    );
    let mut session = runtime.sniffer.lock().unwrap();
    let _ = session.ingest_packet(pkt);
    drop(session);
    runtime.notify_loop_wake();
    let _ = app_handle.emit("sniffer-updated", ());
}

#[cfg(target_os = "windows")]
fn attach_webmessage_bridge(
    window: &WebviewWindow,
    runtime: Arc<CoreRuntime>,
    app_handle: AppHandle,
) -> Result<(), String> {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2WebMessageReceivedEventArgs;
    use webview2_com::{take_pwstr, WebMessageReceivedEventHandler};
    use windows_core::PWSTR;

    window
        .with_webview(move |platform_webview| unsafe {
            if let Ok(core) = platform_webview.controller().CoreWebView2() {
                if let Ok(settings) = core.Settings() {
                    let _ = settings.SetIsWebMessageEnabled(true);
                }
                let mut token = 0i64;
                let handler = WebMessageReceivedEventHandler::create(Box::new(
                    move |_sender, args: Option<ICoreWebView2WebMessageReceivedEventArgs>| {
                        if let Some(args) = args {
                            let mut raw_msg = PWSTR::null();
                            if args.TryGetWebMessageAsString(&mut raw_msg).is_ok() {
                                let json_str = take_pwstr(raw_msg);
                                handle_incoming_webmessage(&json_str, &runtime, &app_handle);
                            }
                        }
                        Ok(())
                    },
                ));
                let _ = core.add_WebMessageReceived(&handler, &mut token);
                tracing::info!("Attached WebView2 WebMessageReceived bridge.");
            }
        })
        .map_err(|e| format!("初始化网页抓包桥接失败: {e}"))
}

#[cfg(not(target_os = "windows"))]
fn attach_webmessage_bridge(
    _window: &WebviewWindow,
    _runtime: Arc<CoreRuntime>,
    _app_handle: AppHandle,
) -> Result<(), String> {
    tracing::info!("Non-Windows platform: WebView2 bridge skipped.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::HidReportType;

    #[test]
    fn sniffer_url_allowlist_permits_https_and_loopback_http_only() {
        assert!(is_allowed_sniffer_url(
            &Url::parse("https://hub.atk.pro").unwrap()
        ));
        assert!(is_allowed_sniffer_url(
            &Url::parse("http://localhost:3000").unwrap()
        ));
        assert!(is_allowed_sniffer_url(
            &Url::parse("http://127.0.0.1:8080/driver").unwrap()
        ));
        assert!(is_allowed_sniffer_url(
            &Url::parse("http://[::1]:5173").unwrap()
        ));

        assert!(!is_allowed_sniffer_url(
            &Url::parse("http://example.com").unwrap()
        ));
        assert!(!is_allowed_sniffer_url(
            &Url::parse("file:///C:/Windows/win.ini").unwrap()
        ));
        assert!(!is_allowed_sniffer_url(
            &Url::parse("javascript:alert(1)").unwrap()
        ));
    }

    #[test]
    fn incoming_packet_sanitization_bounds_fields_and_overrides_timestamp() {
        let base = CapturedRawPacket {
            marker: true,
            vendor_id: 0x373b,
            product_id: 0x101b,
            product_name: "A".repeat(200),
            usage_page: 0xff02,
            usage: 0x0002,
            resolved_by: "exact".into(),
            report_type: HidReportType::Output,
            report_id: 0x08,
            hex: "0f00ab".into(),
            ts: 999_999_999,
        };

        let sanitized = sanitize_incoming_packet(base.clone(), 12_345).expect("valid packet");
        assert_eq!(sanitized.ts, 12_345);
        assert_eq!(
            sanitized.product_name.chars().count(),
            MAX_PRODUCT_NAME_CHARS
        );

        let mut odd_hex = base.clone();
        odd_hex.hex = "0f0".into();
        assert!(sanitize_incoming_packet(odd_hex, 12_345).is_none());

        let mut bad_hex = base.clone();
        bad_hex.hex = "0fzz".into();
        assert!(sanitize_incoming_packet(bad_hex, 12_345).is_none());

        let mut oversized_hex = base;
        oversized_hex.hex = "aa".repeat((MAX_PACKET_HEX_CHARS / 2) + 1);
        assert!(sanitize_incoming_packet(oversized_hex, 12_345).is_none());
    }
}
