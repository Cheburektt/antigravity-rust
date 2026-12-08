#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod addons;
mod host_bridge;
mod ipc;
mod language_server;
mod mcp_views;
mod preload;
mod storage;

use crate::addons::AddonManager;
use crate::host_bridge::{start_host_bridge, APP_VERSION};
use crate::ipc::{handle_ipc_message, reply_ok, IpcContext, UserEvent, WcvCommand, WindowCommand};
use crate::language_server::{
    discover_language_server, mint_bootstrap_token_with_retry, start_language_server,
};
use crate::mcp_views::ProtocolRegistry;
use crate::storage::{load_window_state, rust_host_data_dir, save_window_state, StorageManager, WindowState};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Icon, ResizeDirection, WindowBuilder};

const ICON_RGBA_64: &[u8] = include_bytes!("../assets/icon_64.rgba");
use wry::dpi::{LogicalPosition as WryLogicalPosition, LogicalSize as WryLogicalSize};
use wry::{Rect, WebContext, WebView, WebViewBuilder};

struct CliArgs {
    ls_path: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    devtools: bool,
    self_test: bool,
    show_version: bool,
}

fn parse_cli() -> CliArgs {
    let mut out = CliArgs {
        ls_path: None,
        data_dir: None,
        devtools: false,
        self_test: false,
        show_version: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--ls-path" => {
                if let Some(v) = it.next() {
                    out.ls_path = Some(PathBuf::from(v));
                }
            }
            "--data-dir" => {
                if let Some(v) = it.next() {
                    out.data_dir = Some(PathBuf::from(v));
                }
            }
            "--devtools" => out.devtools = true,
            "--self-test" => out.self_test = true,
            "--version" | "-V" => out.show_version = true,
            _ => {}
        }
    }
    out
}

#[cfg(windows)]
struct SingleInstanceGuard {
    handle: *mut core::ffi::c_void,
}

#[cfg(windows)]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(windows)]
fn acquire_single_instance_or_focus() -> Option<SingleInstanceGuard> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow,
        SW_RESTORE,
    };

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(
            lp_mutex_attributes: *const core::ffi::c_void,
            b_initial_owner: i32,
            lp_name: *const u16,
        ) -> *mut core::ffi::c_void;
    }

    unsafe extern "system" fn enum_cb(
        hwnd: windows_sys::Win32::Foundation::HWND,
        lparam: isize,
    ) -> i32 {
        if IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        let mut buf = [0u16; 128];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if n > 0 {
            let title = String::from_utf16_lossy(&buf[..n as usize]);
            if title == "Antigravity" || title.starts_with("Antigravity (") {
                let out_ptr = lparam as *mut windows_sys::Win32::Foundation::HWND;
                if !out_ptr.is_null() {
                    *out_ptr = hwnd;
                }
                return 0;
            }
        }
        1
    }

    let name_wide: Vec<u16> = "Local\\AntigravityRustSingleInstance\0".encode_utf16().collect();
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, name_wide.as_ptr());
        if h.is_null() {
            return None;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(h);
            let mut existing: windows_sys::Win32::Foundation::HWND = std::ptr::null_mut();
            let _ = EnumWindows(
                Some(enum_cb),
                (&mut existing as *mut windows_sys::Win32::Foundation::HWND) as isize,
            );
            if !existing.is_null() {
                if IsIconic(existing) != 0 {
                    ShowWindow(existing, SW_RESTORE);
                }
                SetForegroundWindow(existing);
            }
            return None;
        }
        Some(SingleInstanceGuard { handle: h })
    }
}

#[cfg(not(windows))]
struct SingleInstanceGuard;

#[cfg(not(windows))]
fn acquire_single_instance_or_focus() -> Option<SingleInstanceGuard> {
    Some(SingleInstanceGuard)
}

#[cfg(windows)]
fn window_hwnd_isize(window: &tao::window::Window) -> isize {
    use tao::platform::windows::WindowExtWindows;
    window.hwnd()
}

#[cfg(not(windows))]
fn window_hwnd_isize(_window: &tao::window::Window) -> isize {
    0
}

#[cfg(windows)]
fn configure_frameless_window_dwm(window: &tao::window::Window) {
    use tao::platform::windows::WindowExtWindows;
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
        DWMWCP_ROUND,
    };
    let hwnd = window.hwnd() as *mut core::ffi::c_void;
    let enabled: i32 = 1;
    let corner_pref: u32 = DWMWCP_ROUND as u32;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &enabled as *const i32 as *const core::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corner_pref as *const u32 as *const core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

#[cfg(not(windows))]
fn configure_frameless_window_dwm(_window: &tao::window::Window) {}

fn parse_resize_direction(s: &str) -> Option<ResizeDirection> {
    match s {
        "North" => Some(ResizeDirection::North),
        "South" => Some(ResizeDirection::South),
        "East" => Some(ResizeDirection::East),
        "West" => Some(ResizeDirection::West),
        "NorthEast" => Some(ResizeDirection::NorthEast),
        "NorthWest" => Some(ResizeDirection::NorthWest),
        "SouthEast" => Some(ResizeDirection::SouthEast),
        "SouthWest" => Some(ResizeDirection::SouthWest),
        _ => None,
    }
}

fn run_self_test(cli: &CliArgs) -> i32 {
    let rt = match tokio::runtime::Runtime::new() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("SELF_TEST=FAIL tokio init: {e}");
            return 1;
        }
    };

    let ls_bin = match discover_language_server(cli.ls_path.as_deref()) {
        Some(p) => {
            println!("LS_BINARY={}", p.display());
            p
        }
        None => {
            eprintln!("SELF_TEST=FAIL language_server binary not found");
            return 1;
        }
    };

    let storage = StorageManager::open_default();
    let item_count = storage.get_items().len();
    println!("STORAGE_PATH={}", storage.path().display());
    println!("STORAGE_ITEMS={item_count}");

    let res: Result<(), String> = rt.block_on(async {
        let mut hb = start_host_bridge().await?;
        println!("HOST_BRIDGE_URL={}", hb.url);

        // Verify HostBridgeService JSON + Protobuf + auth rejection
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|e| e.to_string())?;

        // 1) Unauthorized must return 401
        let unauth = client
            .post(format!("{}/exa.host_bridge_pb.HostBridgeService/GetUpdateStatus", hb.url))
            .header("Content-Type", "application/json")
            .body("{}")
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if unauth.status().as_u16() != 401 {
            return Err(format!("expected 401 without bearer, got {}", unauth.status()));
        }

        // 2) Authorized JSON must return 200 with version
        let ok_json = client
            .post(format!("{}/exa.host_bridge_pb.HostBridgeService/GetUpdateStatus", hb.url))
            .header("Authorization", format!("Bearer {}", hb.token))
            .header("Content-Type", "application/json")
            .body("{}")
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if ok_json.status().as_u16() != 200 {
            return Err(format!("expected 200 JSON, got {}", ok_json.status()));
        }
        let body = ok_json.text().await.map_err(|e| e.to_string())?;
        println!("HOST_BRIDGE_JSON={body}");

        // 3) Authorized Protobuf must return 200
        let ok_proto = client
            .post(format!("{}/exa.host_bridge_pb.HostBridgeService/GetUpdateStatus", hb.url))
            .header("Authorization", format!("Bearer {}", hb.token))
            .header("Content-Type", "application/proto")
            .body(Vec::<u8>::new())
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if ok_proto.status().as_u16() != 200 {
            return Err(format!("expected 200 proto, got {}", ok_proto.status()));
        }
        let proto_bytes = ok_proto.bytes().await.map_err(|e| e.to_string())?;
        println!("HOST_BRIDGE_PROTO_BYTES={}", proto_bytes.len());

        // 4) Spawn real language_server.exe, wait for HTTPS port, and mint real bootstrap token!
        let ls = start_language_server(ls_bin, &hb.url, &hb.token).await?;
        println!("LS_PORT={}", ls.port);
        let bootstrap = mint_bootstrap_token_with_retry(ls.port, &ls.csrf_token).await?;
        println!("BOOTSTRAP_TOKEN_LEN={}", bootstrap.len());

        // Clean shutdown
        ls.kill_sync();
        hb.shutdown();
        Ok(())
    });

    match res {
        Ok(()) => {
            println!("SELF_TEST=OK");
            0
        }
        Err(e) => {
            eprintln!("SELF_TEST=FAIL {e}");
            1
        }
    }
}

fn build_http_response(
    status: u16,
    content_type: &str,
    body: Vec<u8>,
) -> http::Response<Cow<'static, [u8]>> {
    http::Response::builder()
        .status(status)
        .header("Content-Type", content_type)
        .header("Cache-Control", "no-store")
        .body(Cow::Owned(body))
        .unwrap_or_else(|_| http::Response::new(Cow::Borrowed(&[][..])))
}

fn main() {
    let cli = parse_cli();

    if cli.show_version {
        println!("antigravity-rust {APP_VERSION}");
        return;
    }

    if cli.self_test {
        let code = run_self_test(&cli);
        std::process::exit(code);
    }

    // Prevent duplicate instances from deadlocking on the shared WebView2 profile folder
    let _single_instance_guard = if cli.data_dir.is_none() {
        match acquire_single_instance_or_focus() {
            Some(g) => Some(g),
            None => std::process::exit(0),
        }
    } else {
        None
    };

    let ls_bin = match discover_language_server(cli.ls_path.as_deref()) {
        Some(p) => p,
        None => {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("Antigravity Rust")
                .set_description(
                    "Не найден language_server.exe.\nУстанови Antigravity или передай путь через --ls-path <путь>.",
                )
                .show();
            std::process::exit(1);
        }
    };

    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let rt_handle = rt.handle().clone();

    // Start HostBridge + Language Server + mint single-use UI bootstrap token
    let (host_bridge, ls_handle, start_url) = match rt.block_on(async {
        let hb = start_host_bridge().await?;
        let ls = start_language_server(ls_bin, &hb.url, &hb.token).await?;
        let token = mint_bootstrap_token_with_retry(ls.port, &ls.csrf_token).await?;
        let url = format!("{}/#t={token}", ls.base_url());
        Ok::<_, String>((hb, ls, url))
    }) {
        Ok(tuple) => tuple,
        Err(e) => {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("Antigravity Rust — Startup Error")
                .set_description(&format!("Ошибка запуска language_server:\n\n{e}"))
                .show();
            std::process::exit(1);
        }
    };

    let storage = StorageManager::open_default();
    let protocols = ProtocolRegistry::default();
    let win_state = load_window_state();

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window_icon = Icon::from_rgba(ICON_RGBA_64.to_vec(), 64, 64).ok();

    let mut wb = WindowBuilder::new()
        .with_title("Antigravity")
        .with_decorations(false)
        .with_window_icon(window_icon)
        .with_inner_size(LogicalSize::new(
            win_state.width.clamp(800, 3840),
            win_state.height.clamp(600, 2160),
        ))
        .with_maximized(win_state.maximized);

    if !win_state.maximized {
        if let (Some(x), Some(y)) = (win_state.x, win_state.y) {
            if x >= -32 && y >= -32 {
                wb = wb.with_position(PhysicalPosition::new(x, y));
            }
        }
    }

    let window = wb.build(&event_loop).expect("create tao window");
    configure_frameless_window_dwm(&window);

    // Load optional external addons from ~/.gemini/antigravity/rust-addons/*/addon.json
    let parent_hwnd = window_hwnd_isize(&window);
    let addons = rt.block_on(AddonManager::load_all(parent_hwnd));
    let addon_init_js = rt.block_on(addons.build_init_script());
    addons.spawn_event_listeners(&rt_handle, proxy.clone());

    // Start background crash auto-restart supervisor for language_server.exe
    ls_handle.spawn_crash_monitor(
        &rt_handle,
        host_bridge.url.clone(),
        host_bridge.token.clone(),
        proxy.clone(),
    );

    let host_data_root = cli.data_dir.clone().unwrap_or_else(rust_host_data_dir);
    let webview_data_dir = host_data_root.join("webview2");
    let _ = std::fs::create_dir_all(&webview_data_dir);
    let mut web_context = WebContext::new(Some(webview_data_dir));

    let ipc_ctx = Arc::new(IpcContext {
        storage,
        protocols: protocols.clone(),
        addons: addons.clone(),
        proxy: proxy.clone(),
        ls_log_path: ls_handle.log_path.clone(),
    });

    // Combine core preload with any installed external addon preload/scripts
    let mut init_script = String::from(preload::PRELOAD_JS);
    if !addon_init_js.is_empty() {
        init_script.push_str(&addon_init_js);
    }
    if let Some(home) = dirs::home_dir() {
        let addons_dir = home.join(".gemini").join("antigravity").join("rust-addons");
        if addons_dir.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&addons_dir) {
                let mut js_files: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("js"))
                    .collect();
                js_files.sort();
                for file in js_files {
                    if let Ok(code) = std::fs::read_to_string(&file) {
                        init_script.push_str("\n// --- Loose Addon Script: ");
                        init_script.push_str(&file.display().to_string());
                        init_script.push_str(" ---\n");
                        init_script.push_str(&code);
                        init_script.push('\n');
                    }
                }
            }
        }
    }

    let proto_mcp = protocols.clone();
    let proto_fav = protocols.clone();
    let proto_plugin = protocols.clone();
    let rt_plugin = rt_handle.clone();
    let ipc_ctx_handler = Arc::clone(&ipc_ctx);
    let rt_ipc = rt_handle.clone();

    let mut builder = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_url(&start_url)
        .with_background_color((18, 18, 22, 255))
        .with_initialization_script(&init_script)
        .with_devtools(true)
        .with_new_window_req_handler(|url| {
            if url.starts_with("https://") || url.starts_with("http://") {
                let _ = open::that(&url);
            }
            false
        })
        .with_custom_protocol("agy-mcp-app".into(), move |_id, req| {
            let host = req.uri().host().unwrap_or("");
            match proto_mcp.lookup_mcp_html(host) {
                Some(html) => build_http_response(200, "text/html; charset=utf-8", html.into_bytes()),
                None => build_http_response(404, "text/plain", b"Not Found".to_vec()),
            }
        })
        .with_custom_protocol("agy-favicon".into(), move |_id, req| {
            let host = req.uri().host().unwrap_or("");
            match proto_fav.lookup_favicon(host) {
                Some((mime, bytes)) => build_http_response(200, &mime, bytes),
                None => build_http_response(404, "text/plain", b"Not Found".to_vec()),
            }
        })
        .with_custom_protocol("plugin".into(), move |_id, req| {
            let host = req.uri().host().unwrap_or("").to_string();
            let path_and_q = req
                .uri()
                .path_and_query()
                .map(|pq| pq.as_str())
                .unwrap_or("/")
                .to_string();
            let origin = match proto_plugin.lookup_extension_origin(&host) {
                Some(o) => o,
                None => return build_http_response(404, "text/plain", b"Unknown plugin".to_vec()),
            };
            let target = format!("{}{}", origin.trim_end_matches('/'), path_and_q);
            let fetched = rt_plugin.block_on(async move {
                let client = reqwest::Client::builder()
                    .danger_accept_invalid_certs(true)
                    .no_proxy()
                    .build()
                    .ok()?;
                let resp = client.get(&target).send().await.ok()?;
                let status = resp.status().as_u16();
                let ct = resp
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("application/octet-stream")
                    .to_string();
                let bytes = resp.bytes().await.ok()?.to_vec();
                Some((status, ct, bytes))
            });
            match fetched {
                Some((status, ct, bytes)) => build_http_response(status, &ct, bytes),
                None => build_http_response(502, "text/plain", b"Plugin proxy error".to_vec()),
            }
        })
        .with_ipc_handler(move |req| {
            handle_ipc_message(req.body().clone(), Arc::clone(&ipc_ctx_handler), rt_ipc.clone());
        });

    // Register any custom protocols declared by installed addons (e.g. agy-theme://)
    for proto_name in addons.protocol_names() {
        let addons_proto = addons.clone();
        let rt_proto = rt_handle.clone();
        let p_key = proto_name.clone();
        builder = builder.with_custom_protocol(proto_name, move |_id, req| {
            addons_proto.proxy_protocol_sync(&p_key, &req, &rt_proto)
        });
    }

    // Loopback-only self-signed TLS is handled natively by ServerCertificateErrorDetected in vendor/wry
    let main_webview = builder.build(&window).expect("create main WebView2");
    if cli.devtools {
        main_webview.open_devtools();
    }

    let mut zoom_factor: f64 = 1.0;
    let mut child_wcvs: HashMap<String, WebView> = HashMap::new();
    let mut next_wcv_id: u64 = 1;
    let mut ls_guard = Some(ls_handle);
    let mut hb_guard = Some(host_bridge);
    let persist_window_state = cli.data_dir.is_none();
    let mut last_normal_state = WindowState {
        width: win_state.width.clamp(800, 3840),
        height: win_state.height.clamp(600, 2160),
        x: win_state.x.filter(|&v| v >= 0),
        y: win_state.y.filter(|&v| v >= 0),
        maximized: win_state.maximized,
    };

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::CloseRequested => {
                    if persist_window_state {
                        let is_max = window.is_maximized();
                        if !is_max {
                            let size = window.inner_size().to_logical::<u32>(window.scale_factor());
                            let pos = window.outer_position().ok();
                            last_normal_state.width = size.width.max(800);
                            last_normal_state.height = size.height.max(600);
                            last_normal_state.x = pos.map(|p| p.x);
                            last_normal_state.y = pos.map(|p| p.y);
                        }
                        last_normal_state.maximized = is_max;
                        save_window_state(&last_normal_state);
                    }
                    child_wcvs.clear();
                    addons.kill_all();
                    if let Some(ls) = ls_guard.take() {
                        ls.kill_sync();
                    }
                    if let Some(mut hb) = hb_guard.take() {
                        hb.shutdown();
                    }
                    *control_flow = ControlFlow::Exit;
                }
                WindowEvent::Resized(_) => {
                    let is_max = window.is_maximized();
                    let js = format!(
                        "window.__agyRustEmitEvent && window.__agyRustEmitEvent('window:maximized-changed', {});",
                        if is_max { "true" } else { "false" }
                    );
                    let _ = main_webview.evaluate_script(&js);
                }
                _ => {}
            },
            Event::UserEvent(user_ev) => match user_ev {
                UserEvent::EvalJs(js) => {
                    let _ = main_webview.evaluate_script(&js);
                }
                UserEvent::EmitEvent { channel, payload } => {
                    let ch = serde_json::to_string(&channel).unwrap_or_else(|_| "\"\"".to_string());
                    let pl = serde_json::to_string(&payload).unwrap_or_else(|_| "null".to_string());
                    let js = format!("window.__agyRustEmitEvent && window.__agyRustEmitEvent({ch}, {pl});");
                    let _ = main_webview.evaluate_script(&js);
                }
                UserEvent::NavigateMain(url) => {
                    let _ = main_webview.load_url(&url);
                }
                UserEvent::WindowCmd(cmd) => match cmd {
                    WindowCommand::Minimize => window.set_minimized(true),
                    WindowCommand::Maximize => {
                        window.set_maximized(true);
                        let _ = main_webview.evaluate_script(
                            "window.__agyRustEmitEvent && window.__agyRustEmitEvent('window:maximized-changed', true);",
                        );
                    }
                    WindowCommand::Unmaximize => {
                        window.set_maximized(false);
                        let _ = main_webview.evaluate_script(
                            "window.__agyRustEmitEvent && window.__agyRustEmitEvent('window:maximized-changed', false);",
                        );
                    }
                    WindowCommand::ToggleMaximize => {
                        let next = !window.is_maximized();
                        window.set_maximized(next);
                        let js = format!(
                            "window.__agyRustEmitEvent && window.__agyRustEmitEvent('window:maximized-changed', {});",
                            if next { "true" } else { "false" }
                        );
                        let _ = main_webview.evaluate_script(&js);
                    }
                    WindowCommand::StartDrag => {
                        let _ = window.drag_window();
                    }
                    WindowCommand::StartResize(dir_str) => {
                        if let Some(dir) = parse_resize_direction(&dir_str) {
                            let _ = window.drag_resize_window(dir);
                        }
                    }
                    WindowCommand::Close => {
                        if persist_window_state {
                            let is_max = window.is_maximized();
                            if !is_max {
                                let size = window.inner_size().to_logical::<u32>(window.scale_factor());
                                let pos = window.outer_position().ok();
                                last_normal_state.width = size.width.max(800);
                                last_normal_state.height = size.height.max(600);
                                last_normal_state.x = pos.map(|p| p.x);
                                last_normal_state.y = pos.map(|p| p.y);
                            }
                            last_normal_state.maximized = is_max;
                            save_window_state(&last_normal_state);
                        }
                        child_wcvs.clear();
                        addons.kill_all();
                        if let Some(ls) = ls_guard.take() {
                            ls.kill_sync();
                        }
                        if let Some(mut hb) = hb_guard.take() {
                            hb.shutdown();
                        }
                        *control_flow = ControlFlow::Exit;
                    }
                    WindowCommand::ToggleDevTools => {
                        if main_webview.is_devtools_open() {
                            main_webview.close_devtools();
                        } else {
                            main_webview.open_devtools();
                        }
                    }
                    WindowCommand::ZoomDelta(delta) => {
                        zoom_factor = (zoom_factor + delta).clamp(0.5, 2.5);
                        let _ = main_webview.zoom(zoom_factor);
                        let js = format!("window.__agyRustEmitEvent && window.__agyRustEmitEvent('window:zoom-changed', {zoom_factor});");
                        let _ = main_webview.evaluate_script(&js);
                    }
                    WindowCommand::ZoomReset => {
                        zoom_factor = 1.0;
                        let _ = main_webview.zoom(1.0);
                        let _ = main_webview.evaluate_script(
                            "window.__agyRustEmitEvent && window.__agyRustEmitEvent('window:zoom-changed', 1.0);",
                        );
                    }
                    WindowCommand::FocusHub => {
                        let _ = main_webview.focus();
                    }
                    WindowCommand::SetTitle(title) => {
                        window.set_title(&title);
                    }
                    WindowCommand::QueryMaximized(req_id) => {
                        reply_ok(&proxy, req_id, serde_json::Value::Bool(window.is_maximized()));
                    }
                    WindowCommand::PickFolder { req_id, title, multi } => {
                        let dlg = rfd::AsyncFileDialog::new()
                            .set_title(&title)
                            .set_parent(&window);
                        let proxy_dlg = proxy.clone();
                        rt_handle.spawn(async move {
                            if multi {
                                let picked = dlg
                                    .pick_folders()
                                    .await
                                    .map(|list| {
                                        list.into_iter()
                                            .map(|h| h.path().to_string_lossy().to_string())
                                            .collect::<Vec<_>>()
                                    })
                                    .unwrap_or_default();
                                reply_ok(&proxy_dlg, req_id, serde_json::json!(picked));
                            } else {
                                let picked = dlg
                                    .pick_folder()
                                    .await
                                    .map(|h| serde_json::Value::String(h.path().to_string_lossy().to_string()))
                                    .unwrap_or(serde_json::Value::Null);
                                reply_ok(&proxy_dlg, req_id, picked);
                            }
                        });
                    }
                },
                UserEvent::WcvCmd(cmd) => match cmd {
                    WcvCommand::Acquire { req_id, url } => {
                        let id = format!("wcv-{}", next_wcv_id);
                        next_wcv_id += 1;
                        let initial = url.unwrap_or_else(|| "about:blank".to_string());
                        let child_res = WebViewBuilder::new()
                            .with_url(&initial)
                            .with_visible(false)
                            .with_bounds(Rect {
                                position: WryLogicalPosition::new(0.0, 0.0).into(),
                                size: WryLogicalSize::new(1.0, 1.0).into(),
                            })
                            .build_as_child(&window);
                        match child_res {
                            Ok(wv) => {
                                child_wcvs.insert(id.clone(), wv);
                                reply_ok(
                                    &proxy,
                                    req_id,
                                    serde_json::json!({ "id": id, "webContentsId": next_wcv_id }),
                                );
                            }
                            Err(e) => {
                                ipc::reply_err(&proxy, req_id, &format!("wcv acquire failed: {e}"));
                            }
                        }
                    }
                    WcvCommand::Show { id, x, y, width, height } => {
                        if let Some(wv) = child_wcvs.get(&id) {
                            let _ = wv.set_bounds(Rect {
                                position: WryLogicalPosition::new(x, y).into(),
                                size: WryLogicalSize::new(width, height).into(),
                            });
                            let _ = wv.set_visible(true);
                        }
                    }
                    WcvCommand::Hide { id } => {
                        if let Some(wv) = child_wcvs.get(&id) {
                            let _ = wv.set_visible(false);
                        }
                    }
                    WcvCommand::SetBounds { id, x, y, width, height } => {
                        if let Some(wv) = child_wcvs.get(&id) {
                            let _ = wv.set_bounds(Rect {
                                position: WryLogicalPosition::new(x, y).into(),
                                size: WryLogicalSize::new(width, height).into(),
                            });
                        }
                    }
                    WcvCommand::Navigate { id, url } => {
                        if let Some(wv) = child_wcvs.get(&id) {
                            let _ = wv.load_url(&url);
                        }
                    }
                    WcvCommand::Control { id, action } => {
                        if let Some(wv) = child_wcvs.get(&id) {
                            match action.as_str() {
                                "back" => { let _ = wv.evaluate_script("history.back()"); }
                                "forward" => { let _ = wv.evaluate_script("history.forward()"); }
                                "reload" => { let _ = wv.evaluate_script("location.reload()"); }
                                "stop" => { let _ = wv.evaluate_script("window.stop()"); }
                                _ => {}
                            }
                        }
                    }
                    WcvCommand::Dispose { id } => {
                        child_wcvs.remove(&id);
                    }
                    WcvCommand::EvalJs { req_id, id, code } => {
                        if let Some(wv) = child_wcvs.get(&id) {
                            let _ = wv.evaluate_script(&code);
                        }
                        reply_ok(&proxy, req_id, serde_json::Value::Null);
                    }
                },
            },
            _ => {}
        }
    });
}
