use crate::runtime::CoreRuntime;
use crate::sniffer::{CapturedRawPacket, SnifferBridgePing, WEBHID_HOOK_SCRIPT};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use url::Url;

pub const SNIFFER_WINDOW_LABEL: &str = "sniffer";

/// Open an isolated WebView2 window for an external peripheral web driver.
/// Must be invoked from an `async` Tauri command so WebView2 COM creation never deadlocks the UI thread.
pub async fn open_sniffer_window(
    app: &AppHandle,
    runtime: Arc<CoreRuntime>,
    raw_url: &str,
) -> Result<(), String> {
    let parsed = Url::parse(raw_url.trim()).map_err(|e| format!("无效的网址: {e}"))?;
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return Err("仅支持 http:// 或 https:// 网页地址".to_string());
    }

    tracing::info!("Opening learning browser window for URL: {}", parsed.as_str());

    if let Some(existing) = app.get_webview_window(SNIFFER_WINDOW_LABEL) {
        let _ = existing.destroy();
        tokio::time::sleep(Duration::from_millis(120)).await;
    }

    runtime.sniffer.lock().unwrap().set_bridge_disconnected();

    let window = WebviewWindowBuilder::new(
        app,
        SNIFFER_WINDOW_LABEL,
        WebviewUrl::External(parsed),
    )
    .title("ProfilePulse - 网页驱动抓包")
    .inner_size(1180.0, 780.0)
    .center()
    .initialization_script_for_all_frames(WEBHID_HOOK_SCRIPT)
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
            tracing::info!("Learning browser window destroyed.");
            rt_for_events.sniffer.lock().unwrap().set_bridge_disconnected();
            let _ = app_for_events.emit("sniffer-updated", ());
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
    if let Ok(ping) = serde_json::from_str::<SnifferBridgePing>(json_str) {
        if ping.ping {
            tracing::info!(
                "Learning browser bridge connected (hasWebHid={}, url={})",
                ping.has_web_hid,
                ping.url
            );
            runtime.sniffer.lock().unwrap().record_bridge_ping(ping.has_web_hid);
            let _ = app_handle.emit("sniffer-updated", ());
            return;
        }
    }

    let Ok(pkt) = serde_json::from_str::<CapturedRawPacket>(json_str) else {
        return;
    };
    if !pkt.marker {
        return;
    }
    tracing::info!(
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
