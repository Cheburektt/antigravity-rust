use crate::addons::AddonManager;
use crate::mcp_views::ProtocolRegistry;
use crate::storage::StorageManager;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use tao::event_loop::EventLoopProxy;

#[derive(Debug, Clone)]
pub enum UserEvent {
    EvalJs(String),
    EmitEvent { channel: String, payload: Value },
    WindowCmd(WindowCommand),
    WcvCmd(WcvCommand),
    #[allow(dead_code)]
    NavigateMain(String),
    BackendReady,
    BackendError(String),
    StartupPhaseFinished,
}

#[derive(Debug, Clone)]
pub enum WindowCommand {
    Minimize,
    Maximize,
    Unmaximize,
    ToggleMaximize,
    Close,
    Quit,
    ToggleDevTools,
    ZoomDelta(f64),
    ZoomReset,
    FocusHub,
    SetTitle(String),
    QueryMaximized(u64),
    StartDrag,
    StartResize(String),
    MiniPlayerOpen {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        state: Value,
    },
    MiniPlayerClose,
    MiniPlayerState(Value),
    MiniPlayerStartDrag,
    MiniPlayerStartResize(String),
    MiniPlayerControl(String),
    MiniPlayerClosedByUser,
    MiniPlayerReady,
    PickFolder { req_id: u64, title: String, multi: bool },
}

#[derive(Debug, Clone)]
pub enum WcvCommand {
    Acquire {
        req_id: u64,
        tab_key: Option<String>,
        url: Option<String>,
    },
    Show {
        id: String,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    Hide {
        id: String,
    },
    SetBounds {
        id: String,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    Navigate {
        id: String,
        url: String,
    },
    Control {
        id: String,
        action: String,
    },
    Dispose {
        id: String,
    },
    EvalJs {
        req_id: u64,
        id: String,
        code: String,
    },
}

#[derive(Deserialize)]
pub struct IncomingIpc {
    pub kind: String,
    pub id: Option<u64>,
    pub channel: String,
    #[serde(default)]
    pub args: Vec<Value>,
}

#[derive(Clone)]
pub struct IpcContext {
    pub storage: StorageManager,
    pub protocols: ProtocolRegistry,
    pub addons: AddonManager,
    pub proxy: EventLoopProxy<UserEvent>,
    pub ls_log_path: PathBuf,
    pub pending_deep_link: Arc<std::sync::Mutex<Option<String>>>,
}

pub fn reply_ok(proxy: &EventLoopProxy<UserEvent>, id: u64, value: Value) {
    let serialized = serde_json::to_string(&value).unwrap_or_else(|_| "null".to_string());
    let js = format!("window.__agyRustDispatchResponse && window.__agyRustDispatchResponse({id}, true, {serialized});");
    let _ = proxy.send_event(UserEvent::EvalJs(js));
}

pub fn reply_err(proxy: &EventLoopProxy<UserEvent>, id: u64, err: &str) {
    let serialized = serde_json::to_string(err).unwrap_or_else(|_| "\"error\"".to_string());
    let js = format!("window.__agyRustDispatchResponse && window.__agyRustDispatchResponse({id}, false, {serialized});");
    let _ = proxy.send_event(UserEvent::EvalJs(js));
}

pub fn handle_ipc_message(raw: String, ctx: Arc<IpcContext>, rt: tokio::runtime::Handle) {
    let msg: IncomingIpc = match serde_json::from_str(&raw) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("[IPC] Failed to parse message: {e}");
            return;
        }
    };

    if msg.kind == "send" {
        match msg.channel.as_str() {
            "window:start-drag" => {
                let _ = ctx.proxy.send_event(UserEvent::WindowCmd(WindowCommand::StartDrag));
            }
            "window:toggle-maximize" => {
                let _ = ctx
                    .proxy
                    .send_event(UserEvent::WindowCmd(WindowCommand::ToggleMaximize));
            }
            "window:start-resize" => {
                if let Some(dir) = msg.args.first().and_then(|v| v.as_str()) {
                    let _ = ctx
                        .proxy
                        .send_event(UserEvent::WindowCmd(WindowCommand::StartResize(
                            dir.to_string(),
                        )));
                }
            }
            _ => {}
        }
        return;
    }

    let req_id = match msg.id {
        Some(i) => i,
        None => return,
    };

    rt.spawn(async move {
        dispatch_invoke(req_id, msg.channel, msg.args, ctx).await;
    });
}

async fn dispatch_invoke(req_id: u64, channel: String, args: Vec<Value>, ctx: Arc<IpcContext>) {
    // Forward to matching external addon sidecar first (generic, host-agnostic)
    if let Some(addon_res) = ctx.addons.try_forward_ipc(&channel, &args).await {
        match addon_res {
            Ok(v) => reply_ok(&ctx.proxy, req_id, v),
            Err(e) => reply_err(&ctx.proxy, req_id, &e),
        }
        return;
    }

    match channel.as_str() {
        // --- Storage ---
        "storage:get-items" => {
            let items = ctx.storage.get_items();
            reply_ok(&ctx.proxy, req_id, json!(items));
        }
        "storage:update-items" => {
            let changes_val = args.first().cloned().unwrap_or(Value::Null);
            let mut changes: HashMap<String, Option<String>> = HashMap::new();
            if let Value::Object(map) = changes_val {
                for (k, v) in map {
                    if v.is_null() {
                        changes.insert(k, None);
                    } else if let Some(s) = v.as_str() {
                        changes.insert(k, Some(s.to_string()));
                    } else {
                        changes.insert(k, Some(v.to_string()));
                    }
                }
            }
            match ctx.storage.update_items(changes) {
                Ok(applied) => {
                    let _ = ctx.proxy.send_event(UserEvent::EmitEvent {
                        channel: "storage:changed".to_string(),
                        payload: json!(applied),
                    });
                    reply_ok(&ctx.proxy, req_id, Value::Null);
                }
                Err(e) => reply_err(&ctx.proxy, req_id, &e),
            }
        }

        // --- Native dialogs (parented to main window HWND so Explorer always opens on top) ---
        "dialog:open-workspace" => {
            let _ = ctx.proxy.send_event(UserEvent::WindowCmd(WindowCommand::PickFolder {
                req_id,
                title: "Open workspace".to_string(),
                multi: false,
            }));
        }
        "dialog:open-workspaces" => {
            let _ = ctx.proxy.send_event(UserEvent::WindowCmd(WindowCommand::PickFolder {
                req_id,
                title: "Open workspaces".to_string(),
                multi: true,
            }));
        }
        "dialog:get-default-download-dir" => {
            let dir = dirs::download_dir()
                .or_else(dirs::home_dir)
                .unwrap_or_else(|| PathBuf::from("."));
            reply_ok(
                &ctx.proxy,
                req_id,
                Value::String(dir.to_string_lossy().to_string()),
            );
        }
        "dialog:select-download-dir" => {
            let _ = ctx.proxy.send_event(UserEvent::WindowCmd(WindowCommand::PickFolder {
                req_id,
                title: "Select download folder".to_string(),
                multi: false,
            }));
        }

        // --- Shell ---
        "shell:open-external" => {
            if let Some(url) = args.first().and_then(|v| v.as_str()) {
                let is_safe = url.starts_with("https://")
                    || url.starts_with("http://")
                    || url.starts_with("mailto:");
                if is_safe {
                    let _ = open::that(url);
                }
            }
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "shell:reveal-in-file-picker" => {
            if let Some(raw) = args.first().and_then(|v| v.as_str()) {
                reveal_in_file_explorer(raw);
            }
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }

        // --- Window Controls ---
        "window:minimize" => {
            let _ = ctx.proxy.send_event(UserEvent::WindowCmd(WindowCommand::Minimize));
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "window:maximize" => {
            let _ = ctx.proxy.send_event(UserEvent::WindowCmd(WindowCommand::Maximize));
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "window:unmaximize" => {
            let _ = ctx.proxy.send_event(UserEvent::WindowCmd(WindowCommand::Unmaximize));
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "window:is-maximized" => {
            let _ = ctx
                .proxy
                .send_event(UserEvent::WindowCmd(WindowCommand::QueryMaximized(req_id)));
        }
        "window:close" => {
            let _ = ctx.proxy.send_event(UserEvent::WindowCmd(WindowCommand::Close));
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "window:toggle-devtools" => {
            let _ = ctx
                .proxy
                .send_event(UserEvent::WindowCmd(WindowCommand::ToggleDevTools));
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "window:zoom-in" => {
            let _ = ctx
                .proxy
                .send_event(UserEvent::WindowCmd(WindowCommand::ZoomDelta(0.1)));
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "window:zoom-out" => {
            let _ = ctx
                .proxy
                .send_event(UserEvent::WindowCmd(WindowCommand::ZoomDelta(-0.1)));
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "window:reset-zoom" => {
            let _ = ctx
                .proxy
                .send_event(UserEvent::WindowCmd(WindowCommand::ZoomReset));
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "window:mini-player-open" => {
            let p = args.first().cloned().unwrap_or(Value::Null);
            let x = p.get("x").and_then(|v| v.as_i64()).unwrap_or(120) as i32;
            let y = p.get("y").and_then(|v| v.as_i64()).unwrap_or(120) as i32;
            let width = p.get("width").and_then(|v| v.as_u64()).unwrap_or(216) as u32;
            let height = p.get("height").and_then(|v| v.as_u64()).unwrap_or(216) as u32;
            let state = p.get("state").cloned().unwrap_or(Value::Null);
            let _ = ctx
                .proxy
                .send_event(UserEvent::WindowCmd(WindowCommand::MiniPlayerOpen {
                    x,
                    y,
                    width,
                    height,
                    state,
                }));
            reply_ok(&ctx.proxy, req_id, json!({ "ok": true, "native": true }));
        }
        "window:mini-player-close" => {
            let _ = ctx
                .proxy
                .send_event(UserEvent::WindowCmd(WindowCommand::MiniPlayerClose));
            reply_ok(&ctx.proxy, req_id, json!({ "ok": true }));
        }
        "window:mini-player-state" => {
            let st = args.first().cloned().unwrap_or(Value::Null);
            let _ = ctx
                .proxy
                .send_event(UserEvent::WindowCmd(WindowCommand::MiniPlayerState(st)));
            reply_ok(&ctx.proxy, req_id, json!({ "ok": true }));
        }
        "window:set-title-bar-overlay"
        | "window:show-context-menu"
        | "window:close-context-menu" => {
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }

        // --- Extensions / MCP App Views ---
        "extensions:send-authorities" => {
            if let Some(Value::Object(map)) = args.first() {
                let mut auths = HashMap::new();
                for (k, v) in map {
                    if let Some(s) = v.as_str() {
                        auths.insert(k.clone(), s.to_string());
                    }
                }
                ctx.protocols.set_extension_authorities(auths);
            }
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "mcp-app-view:create" => {
            let req = args.first().cloned().unwrap_or(Value::Null);
            let html = req
                .get("html")
                .and_then(|v| v.as_str())
                .unwrap_or("<!doctype html><html><body></body></html>")
                .to_string();
            let server_name = req
                .get("serverName")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let created = ctx.protocols.create_mcp_view(html, server_name);
            reply_ok(&ctx.proxy, req_id, created);
        }

        // --- Embedded WCV Browser Views ---
        "wcv:acquire" => {
            let tab_key = args
                .first()
                .and_then(|v| v.get("tabKey").or_else(|| v.get("id")))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let url = args
                .first()
                .and_then(|v| v.get("initialUrl").or_else(|| v.get("url")))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let _ = ctx
                .proxy
                .send_event(UserEvent::WcvCmd(WcvCommand::Acquire {
                    req_id,
                    tab_key,
                    url,
                }));
        }
        "wcv:show" => {
            let id = args.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
            let b = args.get(1).cloned().unwrap_or(Value::Null);
            let (x, y, width, height) = parse_bounds(&b);
            let _ = ctx.proxy.send_event(UserEvent::WcvCmd(WcvCommand::Show {
                id,
                x,
                y,
                width,
                height,
            }));
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "wcv:hide" => {
            let id = args.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
            let _ = ctx
                .proxy
                .send_event(UserEvent::WcvCmd(WcvCommand::Hide { id }));
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "wcv:set-bounds-sync" => {
            let id = args.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
            let b = args.get(1).cloned().unwrap_or(Value::Null);
            let (x, y, width, height) = parse_bounds(&b);
            let _ = ctx.proxy.send_event(UserEvent::WcvCmd(WcvCommand::SetBounds {
                id,
                x,
                y,
                width,
                height,
            }));
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "wcv:navigate" => {
            let id = args.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
            let url = args.get(1).and_then(|v| v.as_str()).unwrap_or("").to_string();
            let _ = ctx
                .proxy
                .send_event(UserEvent::WcvCmd(WcvCommand::Navigate { id, url }));
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "wcv:control" => {
            let id = args.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
            let action = args.get(1).and_then(|v| v.as_str()).unwrap_or("").to_string();
            let _ = ctx
                .proxy
                .send_event(UserEvent::WcvCmd(WcvCommand::Control { id, action }));
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "wcv:dispose" => {
            let id = args.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
            let _ = ctx
                .proxy
                .send_event(UserEvent::WcvCmd(WcvCommand::Dispose { id }));
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "wcv:focus-hub" => {
            let _ = ctx.proxy.send_event(UserEvent::WindowCmd(WindowCommand::FocusHub));
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "webview:execute-js-isolated-world" => {
            let id = args.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
            let code = args.get(2).and_then(|v| v.as_str()).unwrap_or("").to_string();
            let _ = ctx.proxy.send_event(UserEvent::WcvCmd(WcvCommand::EvalJs {
                req_id,
                id,
                code,
            }));
        }

        // --- System status / misc ---
        "ide:is-installed" => {
            let installed = check_ide_installed();
            reply_ok(&ctx.proxy, req_id, Value::Bool(installed));
        }
        "wsl:get-state" => {
            reply_ok(
                &ctx.proxy,
                req_id,
                json!({ "available": false, "activeDistro": null, "distros": [] }),
            );
        }
        "updater:get-state" | "updater:check-for-updates" | "updater:apply" => {
            reply_ok(&ctx.proxy, req_id, json!({ "type": "idle" }));
        }
        "agent:update-active-count" => {
            let count = args.first().and_then(|v| v.as_u64()).unwrap_or(0);
            let title = if count > 0 {
                format!("Antigravity ({count} active)")
            } else {
                "Antigravity".to_string()
            };
            let _ = ctx
                .proxy
                .send_event(UserEvent::WindowCmd(WindowCommand::SetTitle(title)));
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "logs:electron" => {
            let tail = std::fs::read_to_string(&ctx.ls_log_path)
                .map(|s| {
                    let len = s.len();
                    if len > 16384 {
                        let mut start = len - 16384;
                        while start < len && !s.is_char_boundary(start) {
                            start += 1;
                        }
                        s[start..].to_string()
                    } else {
                        s
                    }
                })
                .unwrap_or_default();
            reply_ok(&ctx.proxy, req_id, Value::String(tail));
        }
        "deep-link:get-stored" => {
            let stored = ctx
                .pending_deep_link
                .lock()
                .ok()
                .and_then(|mut g| g.take());
            reply_ok(
                &ctx.proxy,
                req_id,
                stored.map(Value::String).unwrap_or(Value::Null),
            );
        }
        "mic:get-access-status" => {
            reply_ok(&ctx.proxy, req_id, Value::String("granted".to_string()));
        }
        "mic:request-access" => {
            reply_ok(&ctx.proxy, req_id, Value::Bool(true));
        }
        "mic:open-system-preferences" => {
            #[cfg(windows)]
            {
                let _ = open::that("ms-settings:privacy-microphone");
            }
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "app:relaunch" | "updater:quit-and-install" | "computer-permissions:relaunch" => {
            if let Ok(exe) = std::env::current_exe() {
                #[cfg(windows)]
                {
                    let pid = std::process::id();
                    let exe_ps = exe.to_string_lossy().replace('\'', "''");
                    let ps = format!(
                        "try {{ Wait-Process -Id {pid} -Timeout 15 -ErrorAction SilentlyContinue }} catch {{}}; \
                         Start-Sleep -Milliseconds 350; \
                         Start-Process -FilePath '{exe_ps}'"
                    );
                    spawn_hidden_powershell(&ps);
                }
            }
            reply_ok(&ctx.proxy, req_id, Value::Null);
            let _ = ctx
                .proxy
                .send_event(UserEvent::WindowCmd(WindowCommand::Quit));
        }
        "ssh:get-state" => {
            reply_ok(
                &ctx.proxy,
                req_id,
                json!({ "connected": false, "hosts": [] }),
            );
        }
        "ssh:list-hosts" => {
            reply_ok(&ctx.proxy, req_id, json!([]));
        }
        "notification:send" => {
            if let Some(opts) = args.first() {
                let title = opts
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Antigravity")
                    .chars()
                    .take(120)
                    .collect::<String>();
                let body = opts
                    .get("body")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .chars()
                    .take(300)
                    .collect::<String>();
                send_os_notification(&title, &body);
            }
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        "notification:open-system-preferences" => {
            #[cfg(windows)]
            {
                let _ = open::that("ms-settings:notifications");
            }
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
        _ => {
            // Safe no-op fallback for optional/unimplemented channels so UI never throws
            reply_ok(&ctx.proxy, req_id, Value::Null);
        }
    }
}

fn parse_bounds(v: &Value) -> (f64, f64, f64, f64) {
    let x = v.get("x").and_then(|n| n.as_f64()).unwrap_or(0.0);
    let y = v.get("y").and_then(|n| n.as_f64()).unwrap_or(0.0);
    let w = v.get("width").and_then(|n| n.as_f64()).unwrap_or(800.0);
    let h = v.get("height").and_then(|n| n.as_f64()).unwrap_or(600.0);
    (x, y, w.max(1.0), h.max(1.0))
}

fn decode_file_uri_or_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed.starts_with("file://") {
        if let Ok(u) = url::Url::parse(trimmed) {
            if let Ok(fp) = u.to_file_path() {
                return fp;
            }
        }
        // Fallback manual decode for edge-case file:/// URIs (e.g. file:///c%3A/...)
        let stripped = trimmed
            .trim_start_matches("file:///")
            .trim_start_matches("file://");
        let decoded = percent_decode(stripped);
        let normalized = decoded.replace('/', "\\");
        return PathBuf::from(normalized);
    }
    PathBuf::from(trimmed.replace('/', "\\"))
}

fn percent_decode(input: &str) -> String {
    let mut bytes = Vec::with_capacity(input.len());
    let raw = input.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() {
            if let Ok(hex) = std::str::from_utf8(&raw[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    bytes.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        bytes.push(raw[i]);
        i += 1;
    }
    String::from_utf8_lossy(&bytes).to_string()
}

pub fn reveal_in_file_explorer(raw: &str) {
    let target = decode_file_uri_or_path(raw);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if target.exists() {
            let win_path = target.to_string_lossy().replace('/', "\\");
            let _ = Command::new("explorer.exe")
                .raw_arg(format!("/select,\"{win_path}\""))
                .spawn();
        } else if let Some(parent) = target.parent().filter(|p| p.exists()) {
            let win_path = parent.to_string_lossy().replace('/', "\\");
            let _ = Command::new("explorer.exe")
                .raw_arg(format!("\"{win_path}\""))
                .spawn();
        } else {
            let _ = Command::new("explorer.exe").spawn();
        }
    }
    #[cfg(not(windows))]
    {
        let open_target = if target.is_dir() {
            target
        } else {
            target.parent().map(|p| p.to_path_buf()).unwrap_or(target)
        };
        let _ = open::that(open_target);
    }
}

#[cfg(windows)]
fn base64_encode_bytes(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((input.len() + 2) / 3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if i + 1 < input.len() {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < input.len() {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

#[cfg(windows)]
fn spawn_hidden_powershell(script: &str) {
    use std::os::windows::process::CommandExt;
    let utf16_bytes: Vec<u8> = script
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let encoded = base64_encode_bytes(&utf16_bytes);
    let _ = Command::new("powershell.exe")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-EncodedCommand", &encoded])
        .creation_flags(0x08000000)
        .spawn();
}

fn send_os_notification(title: &str, body: &str) {
    #[cfg(windows)]
    {
        let esc_xml = |s: &str| {
            s.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
                .replace('\'', "&apos;")
                .replace('\r', " ")
                .replace('\n', " ")
        };
        let t = esc_xml(title).replace('\'', "''");
        let b = esc_xml(body).replace('\'', "''");
        let xml_str = format!(
            "<toast><visual><binding template=\"ToastText02\"><text id=\"1\">{t}</text><text id=\"2\">{b}</text></binding></visual></toast>"
        );
        let xml_ps = xml_str.replace('\'', "''");
        let ps = format!(
            "$ErrorActionPreference='SilentlyContinue'; \
             [Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]|Out-Null; \
             [Windows.Data.Xml.Dom.XmlDocument,Windows.Data.Xml.Dom.XmlDocument,ContentType=WindowsRuntime]|Out-Null; \
             $xml=New-Object Windows.Data.Xml.Dom.XmlDocument; \
             $xml.LoadXml('{xml_ps}'); \
             $toast=[Windows.UI.Notifications.ToastNotification]::new($xml); \
             [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Antigravity').Show($toast)"
        );
        spawn_hidden_powershell(&ps);
    }
    #[cfg(not(windows))]
    {
        let _ = (title, body);
    }
}

fn check_ide_installed() -> bool {
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        let p = PathBuf::from(local_app)
            .join("Programs")
            .join("Antigravity")
            .join("Antigravity.exe");
        if p.is_file() {
            return true;
        }
    }
    false
}
