#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod addons;
mod host_bridge;
mod ipc;
mod language_server;
mod mcp_views;
mod mini_player;
mod preload;
mod storage;
mod tray;

use crate::addons::AddonManager;
use crate::host_bridge::{start_host_bridge, HostBridgeHandle, APP_VERSION};
use crate::ipc::{handle_ipc_message, reply_ok, IpcContext, UserEvent, WcvCommand, WindowCommand};
use crate::language_server::{
    discover_language_server, mint_bootstrap_token_with_retry, start_language_server,
    LanguageServerHandle,
};
use crate::mcp_views::ProtocolRegistry;
use crate::storage::{load_window_state, rust_host_data_dir, save_window_state, StorageManager, WindowState};
use crate::tray::{spawn_tray, TrayGuard};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Icon, ResizeDirection, WindowBuilder};

const ICON_RGBA_64: &[u8] = include_bytes!("../assets/icon_64.rgba");
use wry::dpi::{LogicalPosition as WryLogicalPosition, LogicalSize as WryLogicalSize};
#[cfg(windows)]
use wry::{MemoryUsageLevel, WebViewBuilderExtWindows, WebViewExtWindows};
use wry::{PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

/// Balanced Chromium flags for WebView2: eliminates idle spare renderers, BackForwardCache,
/// and Edge consumer background bloat (SmartScreen/Translate/MediaRouter/OptimizationHints)
/// WITHOUT throttling V8 heap, disk bytecode cache, or renderer parallelism so UI stays snappy.
#[cfg(windows)]
const BALANCED_WEBVIEW_ARGS: &str = concat!(
    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,Translate,OptimizationHints,MediaRouter,DialMediaRouteProvider,LiveCaption,BackForwardCache,SpareRendererForSitePerProcess ",
    "--disable-background-networking ",
    "--disable-component-update ",
    "--disable-domain-reliability ",
    "--disable-sync ",
    "--no-first-run ",
    "--no-default-browser-check ",
    "--media-cache-size=16777216"
);

#[cfg(windows)]
fn trim_host_working_set() {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn SetProcessWorkingSetSize(
            hprocess: isize,
            min_size: usize,
            max_size: usize,
        ) -> i32;
    }
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

#[cfg(not(windows))]
fn trim_host_working_set() {}

#[cfg(windows)]
fn set_current_process_priority(above_normal: bool) {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn SetPriorityClass(hprocess: isize, priority_class: u32) -> i32;
    }
    const NORMAL_PRIORITY_CLASS: u32 = 0x0000_0020;
    const ABOVE_NORMAL_PRIORITY_CLASS: u32 = 0x0000_8000;
    let cls = if above_normal {
        ABOVE_NORMAL_PRIORITY_CLASS
    } else {
        NORMAL_PRIORITY_CLASS
    };
    unsafe {
        let _ = SetPriorityClass(GetCurrentProcess(), cls);
    }
}

#[cfg(not(windows))]
fn set_current_process_priority(_above_normal: bool) {}

/// Enables/disables Windows 11 EcoQoS (Efficiency Mode) for the lightweight event-driven Rust host
/// after startup finishes so it stays on efficiency cores with minimal power/CPU footprint.
#[cfg(windows)]
fn set_current_process_eco_qos(enable: bool) {
    #[repr(C)]
    struct ProcessPowerThrottlingState {
        version: u32,
        control_mask: u32,
        state_mask: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn SetProcessInformation(
            hprocess: isize,
            info_class: u32,
            info: *const core::ffi::c_void,
            info_size: u32,
        ) -> i32;
    }
    const PROCESS_POWER_THROTTLING: u32 = 4;
    const PROCESS_POWER_THROTTLING_CURRENT_VERSION: u32 = 1;
    const PROCESS_POWER_THROTTLING_EXECUTION_SPEED: u32 = 0x1;
    let state = ProcessPowerThrottlingState {
        version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        control_mask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        state_mask: if enable {
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED
        } else {
            0
        },
    };
    unsafe {
        let _ = SetProcessInformation(
            GetCurrentProcess(),
            PROCESS_POWER_THROTTLING,
            &state as *const ProcessPowerThrottlingState as *const core::ffi::c_void,
            std::mem::size_of::<ProcessPowerThrottlingState>() as u32,
        );
    }
}

#[cfg(not(windows))]
fn set_current_process_eco_qos(_enable: bool) {}

#[cfg(windows)]
fn set_webview_mem_low(wv: &WebView, low: bool) {
    let level = if low {
        MemoryUsageLevel::Low
    } else {
        MemoryUsageLevel::Normal
    };
    let _ = wv.set_memory_usage_level(level);
}

#[cfg(not(windows))]
fn set_webview_mem_low(_wv: &WebView, _low: bool) {}

struct CliArgs {
    ls_path: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    deep_link: Option<String>,
    devtools: bool,
    self_test: bool,
    show_version: bool,
}

fn parse_cli() -> CliArgs {
    let mut out = CliArgs {
        ls_path: None,
        data_dir: None,
        deep_link: None,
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
            other => {
                if other.len() > 14 && other[..14].eq_ignore_ascii_case("antigravity://") {
                    out.deep_link = Some(other.to_string());
                }
            }
        }
    }
    out
}

fn pending_deeplink_file() -> PathBuf {
    rust_host_data_dir().join("pending_deeplink.txt")
}

#[cfg(windows)]
fn register_antigravity_protocol_handler() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe_str = exe.to_string_lossy().to_string();
    let cmd_value = format!("\"{exe_str}\" \"%1\"");

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(
            hkey: isize,
            sub_key: *const u16,
            reserved: u32,
            class: *const u16,
            options: u32,
            sam_desired: u32,
            security_attrs: *const core::ffi::c_void,
            phk_result: *mut isize,
            disposition: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            hkey: isize,
            value_name: *const u16,
            reserved: u32,
            val_type: u32,
            data: *const u8,
            cb_data: u32,
        ) -> i32;
        fn RegCloseKey(hkey: isize) -> i32;
    }

    const HKEY_CURRENT_USER: isize = -2147483647isize; // 0x80000001
    const KEY_WRITE: u32 = 0x20006;
    const REG_SZ: u32 = 1;

    let set_reg_sz = |sub_key: &str, name: Option<&str>, val: &str| {
        let sub_w: Vec<u16> = sub_key.encode_utf16().chain(std::iter::once(0)).collect();
        let val_w: Vec<u16> = val.encode_utf16().chain(std::iter::once(0)).collect();
        let name_w: Option<Vec<u16>> =
            name.map(|n| n.encode_utf16().chain(std::iter::once(0)).collect());
        let mut hkey: isize = 0;
        let mut disp: u32 = 0;
        unsafe {
            if RegCreateKeyExW(
                HKEY_CURRENT_USER,
                sub_w.as_ptr(),
                0,
                std::ptr::null(),
                0,
                KEY_WRITE,
                std::ptr::null(),
                &mut hkey,
                &mut disp,
            ) == 0
            {
                let _ = RegSetValueExW(
                    hkey,
                    name_w.as_ref().map_or(std::ptr::null(), |w| w.as_ptr()),
                    0,
                    REG_SZ,
                    val_w.as_ptr() as *const u8,
                    (val_w.len() * 2) as u32,
                );
                let _ = RegCloseKey(hkey);
            }
        }
    };

    set_reg_sz(r"Software\Classes\antigravity", None, "URL:Antigravity Protocol");
    set_reg_sz(r"Software\Classes\antigravity", Some("URL Protocol"), "");
    set_reg_sz(
        r"Software\Classes\antigravity\DefaultIcon",
        None,
        &format!("\"{exe_str}\",0"),
    );
    set_reg_sz(
        r"Software\Classes\antigravity\shell\open\command",
        None,
        &cmd_value,
    );
}

#[cfg(not(windows))]
fn register_antigravity_protocol_handler() {}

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
fn acquire_single_instance_or_focus(deep_link: Option<&str>) -> Option<SingleInstanceGuard> {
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
        fn OpenEventW(desired_access: u32, inherit_handle: i32, lp_name: *const u16) -> isize;
        fn SetEvent(h_event: isize) -> i32;
    }
    const EVENT_MODIFY_STATE: u32 = 0x0002;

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
            if let Some(url) = deep_link {
                let dl_path = pending_deeplink_file();
                if let Some(parent) = dl_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let tmp = dl_path.with_extension(format!("tmp.{}", std::process::id()));
                if std::fs::write(&tmp, url).is_ok() {
                    if std::fs::rename(&tmp, &dl_path).is_err() {
                        let _ = std::fs::write(&dl_path, url);
                        let _ = std::fs::remove_file(&tmp);
                    }
                }
            }
            // Instantly wake the primary instance (including when hidden in system tray)
            let wake_name: Vec<u16> = "Local\\AntigravityRustWakeEvent\0".encode_utf16().collect();
            let wake_ev = OpenEventW(EVENT_MODIFY_STATE, 0, wake_name.as_ptr());
            if wake_ev != 0 {
                let _ = SetEvent(wake_ev);
                let _ = CloseHandle(wake_ev as *mut core::ffi::c_void);
            }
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
fn acquire_single_instance_or_focus(_deep_link: Option<&str>) -> Option<SingleInstanceGuard> {
    Some(SingleInstanceGuard)
}

#[cfg(windows)]
fn spawn_wake_event_listener(
    proxy: tao::event_loop::EventLoopProxy<UserEvent>,
    pending_deep_link: Arc<Mutex<Option<String>>>,
) {
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateEventW(
            attrs: *const core::ffi::c_void,
            manual_reset: i32,
            initial_state: i32,
            lp_name: *const u16,
        ) -> isize;
        fn WaitForSingleObject(handle: isize, millis: u32) -> u32;
    }
    const INFINITE: u32 = 0xFFFF_FFFF;
    const WAIT_OBJECT_0: u32 = 0;

    std::thread::spawn(move || unsafe {
        let name: Vec<u16> = "Local\\AntigravityRustWakeEvent\0".encode_utf16().collect();
        let ev = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
        if ev == 0 {
            return;
        }
        let dl_file = pending_deeplink_file();
        loop {
            if WaitForSingleObject(ev, INFINITE) != WAIT_OBJECT_0 {
                break;
            }
            if let Ok(raw) = std::fs::read_to_string(&dl_file) {
                let _ = std::fs::remove_file(&dl_file);
                let url = raw.trim().to_string();
                if !url.is_empty() {
                    if let Ok(mut g) = pending_deep_link.lock() {
                        *g = Some(url.clone());
                    }
                    let _ = proxy.send_event(UserEvent::EmitEvent {
                        channel: "deep-link".to_string(),
                        payload: serde_json::Value::String(url),
                    });
                }
            }
            let _ = proxy.send_event(UserEvent::WindowCmd(WindowCommand::FocusHub));
        }
    });
}

#[cfg(not(windows))]
fn spawn_wake_event_listener(
    _proxy: tao::event_loop::EventLoopProxy<UserEvent>,
    _pending_deep_link: Arc<Mutex<Option<String>>>,
) {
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
        let bootstrap = mint_bootstrap_token_with_retry(ls.port, ls.use_https, &ls.csrf_token).await?;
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
    // and forward incoming `antigravity://` OAuth deep links to the running Rust instance.
    let _single_instance_guard = if cli.data_dir.is_none() {
        match acquire_single_instance_or_focus(cli.deep_link.as_deref()) {
            Some(g) => {
                register_antigravity_protocol_handler();
                Some(g)
            }
            None => std::process::exit(0),
        }
    } else {
        None
    };

    let boot_t0 = Instant::now();
    // Phase 1 (Startup Boost): maximum safe responsiveness during initial load
    set_current_process_priority(true);
    set_current_process_eco_qos(false);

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

    // Balanced 4-thread Tokio runtime: tiny footprint with zero IPC/plugin/HostBridge queueing
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("tokio runtime");
    let rt_handle = rt.handle().clone();

    let storage = StorageManager::open_default();
    let storage_shutdown = storage.clone();
    let protocols = ProtocolRegistry::default();
    let win_state = load_window_state();

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    // Launch HostBridge + Language Server + /auth/mint IN PARALLEL with window & WebView2 creation
    type BackendInitResult = Result<(HostBridgeHandle, LanguageServerHandle, String, u128), String>;
    let backend_slot: Arc<Mutex<Option<BackendInitResult>>> = Arc::new(Mutex::new(None));
    {
        let slot = Arc::clone(&backend_slot);
        let boot_proxy = proxy.clone();
        let ls_bin_bg = ls_bin.clone();
        rt_handle.spawn(async move {
            let res: Result<(HostBridgeHandle, LanguageServerHandle, String), String> = async {
                let hb = start_host_bridge().await?;
                let ls = start_language_server(ls_bin_bg, &hb.url, &hb.token).await?;
                let token = mint_bootstrap_token_with_retry(ls.port, ls.use_https, &ls.csrf_token).await?;
                let url = format!("{}/#t={token}", ls.base_url());
                Ok((hb, ls, url))
            }
            .await;

            match res {
                Ok((hb, ls, url)) => {
                    let ms = boot_t0.elapsed().as_millis();
                    if let Ok(mut g) = slot.lock() {
                        *g = Some(Ok((hb, ls, url, ms)));
                    }
                    let _ = boot_proxy.send_event(UserEvent::BackendReady);
                }
                Err(e) => {
                    if let Ok(mut g) = slot.lock() {
                        *g = Some(Err(e.clone()));
                    }
                    let _ = boot_proxy.send_event(UserEvent::BackendError(e));
                }
            }
        });
    }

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
    let window_ms = boot_t0.elapsed().as_millis();

    // Load optional external addons from ~/.gemini/antigravity/rust-addons/*/addon.json
    let parent_hwnd = window_hwnd_isize(&window);
    let addons = rt.block_on(AddonManager::load_all(parent_hwnd));
    let addon_init_js = rt.block_on(addons.build_init_script());
    addons.spawn_event_listeners(&rt_handle, proxy.clone());

    let host_data_root = cli.data_dir.clone().unwrap_or_else(rust_host_data_dir);
    let webview_data_dir = host_data_root.join("webview2");
    let _ = std::fs::create_dir_all(&webview_data_dir);
    let mut web_context = WebContext::new(Some(webview_data_dir));
    // Lazily initialized only if the user actually opens an embedded WCV browser tab or Mini-Player
    let mut wcv_web_context: Option<WebContext> = None;
    let mut mini_web_context: Option<WebContext> = None;

    let pending_deep_link = Arc::new(std::sync::Mutex::new(cli.deep_link.clone()));
    let ls_log_path = rust_host_data_dir().join("language_server.log");

    let ipc_ctx = Arc::new(IpcContext {
        storage,
        protocols: protocols.clone(),
        addons: addons.clone(),
        proxy: proxy.clone(),
        ls_log_path,
        pending_deep_link: Arc::clone(&pending_deep_link),
    });

    // On Windows, `Local\AntigravityRustWakeEvent` delivers forwarded `antigravity://` deep links
    // instantaneously at 0% CPU; only fall back to file polling on non-Windows.
    #[cfg(not(windows))]
    {
        let dl_proxy = proxy.clone();
        let dl_store = Arc::clone(&pending_deep_link);
        let dl_file = pending_deeplink_file();
        rt_handle.spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                if let Ok(raw) = std::fs::read_to_string(&dl_file) {
                    let _ = std::fs::remove_file(&dl_file);
                    let url = raw.trim().to_string();
                    if !url.is_empty() {
                        if let Ok(mut g) = dl_store.lock() {
                            *g = Some(url.clone());
                        }
                        let _ = dl_proxy.send_event(UserEvent::EmitEvent {
                            channel: "deep-link".to_string(),
                            payload: serde_json::Value::String(url),
                        });
                        let _ = dl_proxy.send_event(UserEvent::WindowCmd(WindowCommand::FocusHub));
                    }
                }
            }
        });
    }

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

    let plugin_http_client = Arc::new(
        reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("create plugin proxy HTTP client"),
    );

    // Check if background backend already completed before WebView2 creation
    let mut ls_guard: Option<LanguageServerHandle> = None;
    let mut hb_guard: Option<HostBridgeHandle> = None;
    let mut backend_ms_opt: Option<u128> = None;
    let initial_start_url: Option<String> = {
        if let Ok(mut g) = backend_slot.lock() {
            match g.take() {
                Some(Ok((hb, ls, url, ms))) => {
                    ls.spawn_crash_monitor(&rt_handle, hb.url.clone(), hb.token.clone(), proxy.clone());
                    ls_guard = Some(ls);
                    hb_guard = Some(hb);
                    backend_ms_opt = Some(ms);
                    Some(url)
                }
                Some(Err(e)) => {
                    rfd::MessageDialog::new()
                        .set_level(rfd::MessageLevel::Error)
                        .set_title("Antigravity Rust — Startup Error")
                        .set_description(&format!("Ошибка запуска language_server:\n\n{e}"))
                        .show();
                    std::process::exit(1);
                }
                None => None,
            }
        } else {
            None
        }
    };

    let mut builder = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_background_color((18, 18, 22, 255))
        .with_initialization_script(&init_script)
        .with_devtools(true);

    #[cfg(windows)]
    {
        builder = builder.with_additional_browser_args(BALANCED_WEBVIEW_ARGS);
    }

    // Do NOT load a dummy `with_html(...)` page when backend is still booting:
    // native `with_background_color((18, 18, 22, 255))` already paints dark immediately,
    // avoiding a double cross-origin navigation & renderer swap when `BackendReady` fires.
    if let Some(ref url) = initial_start_url {
        builder = builder.with_url(url);
    }

    // Trigger Phase 2 (Low-Consumption Steady State) 12s after main UI page load finishes,
    // with a 25s fallback in case the initial load event is skipped.
    let boot_settle_scheduled = Arc::new(AtomicBool::new(false));
    {
        let fallback_proxy = proxy.clone();
        rt_handle.spawn(async move {
            tokio::time::sleep(Duration::from_secs(25)).await;
            let _ = fallback_proxy.send_event(UserEvent::StartupPhaseFinished);
        });
    }

    let load_settle_flag = Arc::clone(&boot_settle_scheduled);
    let load_settle_rt = rt_handle.clone();
    let load_settle_proxy = proxy.clone();

    builder = builder
        .with_on_page_load_handler(move |event, url| {
            if matches!(event, PageLoadEvent::Finished)
                && (url.starts_with("http://127.0.0.1:") || url.starts_with("https://127.0.0.1:"))
                && !load_settle_flag.swap(true, Ordering::SeqCst)
            {
                let p = load_settle_proxy.clone();
                load_settle_rt.spawn(async move {
                    tokio::time::sleep(Duration::from_secs(12)).await;
                    let _ = p.send_event(UserEvent::StartupPhaseFinished);
                });
            }
        })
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
        .with_asynchronous_custom_protocol("plugin".into(), move |_id, req, responder| {
            let host = req.uri().host().unwrap_or("").to_string();
            let path_and_q = req
                .uri()
                .path_and_query()
                .map(|pq| pq.as_str())
                .unwrap_or("/")
                .to_string();
            let origin = match proto_plugin.lookup_extension_origin(&host) {
                Some(o) => o,
                None => {
                    responder.respond(build_http_response(404, "text/plain", b"Unknown plugin".to_vec()));
                    return;
                }
            };
            // `extensions:send-authorities` sends `K.baseUrl` which ALREADY includes `/?token=...`!
            // Strip path/query down to pure `scheme://host[:port]` (exact match to Electron `sidecar.origin`),
            // otherwise concatenating `path_and_q` produces `/?token=X/?token=X` -> 401 unauthorized!
            let origin_trimmed = match reqwest::Url::parse(&origin) {
                Ok(u) => {
                    let scheme = u.scheme();
                    let h = u.host_str().unwrap_or("127.0.0.1");
                    match u.port() {
                        Some(p) => format!("{scheme}://{h}:{p}"),
                        None => format!("{scheme}://{h}"),
                    }
                }
                Err(_) => origin.trim_end_matches('/').to_string(),
            };
            let target = format!("{origin_trimmed}{path_and_q}");
            let method = reqwest::Method::from_bytes(req.method().as_str().as_bytes())
                .unwrap_or(reqwest::Method::GET);
            let body = req.body().to_vec();
            let mut req_headers: Vec<(String, String)> = Vec::new();
            let mut incoming_cookie: Option<String> = None;
            for (k, v) in req.headers() {
                let name = k.as_str();
                if name.eq_ignore_ascii_case("host")
                    || name.eq_ignore_ascii_case("content-length")
                    || name.eq_ignore_ascii_case("origin")
                {
                    continue;
                }
                if name.eq_ignore_ascii_case("cookie") {
                    if let Ok(val) = v.to_str() {
                        incoming_cookie = Some(val.to_string());
                    }
                    continue;
                }
                if let Ok(val) = v.to_str() {
                    req_headers.push((name.to_string(), val.to_string()));
                }
            }
            let stored_cookie = proto_plugin.get_extension_cookie_header(&host);
            let merged_cookie = match (stored_cookie, incoming_cookie) {
                (Some(a), Some(b)) if !b.is_empty() => Some(format!("{a}; {b}")),
                (Some(a), _) => Some(a),
                (None, Some(b)) if !b.is_empty() => Some(b),
                _ => None,
            };

            let client = Arc::clone(&plugin_http_client);
            let proto = proto_plugin.clone();
            rt_plugin.spawn(async move {
                let mut rb = client.request(method, &target);
                for (k, v) in req_headers {
                    rb = rb.header(&k, &v);
                }
                if let Some(cookie_hdr) = merged_cookie {
                    rb = rb.header("cookie", cookie_hdr);
                }
                if !body.is_empty() {
                    rb = rb.body(body);
                }
                let resp = match rb.send().await {
                    Ok(r) => r,
                    Err(_) => {
                        responder.respond(build_http_response(
                            502,
                            "text/plain",
                            b"Plugin proxy error".to_vec(),
                        ));
                        return;
                    }
                };

                let status = resp.status().as_u16();
                let mut set_cookies = Vec::new();
                for val in resp.headers().get_all("set-cookie") {
                    if let Ok(s) = val.to_str() {
                        set_cookies.push(s.to_string());
                    }
                }
                if !set_cookies.is_empty() {
                    proto.store_extension_cookies(&host, &set_cookies);
                }

                let mut out_builder = http::Response::builder().status(status);
                let is_redirect = matches!(status, 301 | 302 | 303 | 307 | 308);
                for (k, v) in resp.headers() {
                    let name = k.as_str();
                    if name.eq_ignore_ascii_case("transfer-encoding")
                        || name.eq_ignore_ascii_case("connection")
                        || name.eq_ignore_ascii_case("content-length")
                        || name.eq_ignore_ascii_case("set-cookie")
                    {
                        continue;
                    }
                    if is_redirect && name.eq_ignore_ascii_case("location") {
                        if let Ok(loc) = v.to_str() {
                            let rewritten = if loc.starts_with(&origin_trimmed) {
                                let suffix = &loc[origin_trimmed.len()..];
                                let suffix = if suffix.is_empty() { "/" } else { suffix };
                                format!("plugin://{host}{suffix}")
                            } else if loc.starts_with('/') && !loc.starts_with("//") {
                                format!("plugin://{host}{loc}")
                            } else {
                                loc.to_string()
                            };
                            out_builder = out_builder.header("location", rewritten);
                            continue;
                        }
                    }
                    if let Ok(val) = v.to_str() {
                        out_builder = out_builder.header(name, val);
                    }
                }

                let bytes = resp.bytes().await.map(|b| b.to_vec()).unwrap_or_default();
                let http_resp = out_builder
                    .body(Cow::Owned(bytes))
                    .unwrap_or_else(|_| build_http_response(500, "text/plain", b"Response build error".to_vec()));
                responder.respond(http_resp);
            });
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
    let webview_ms = boot_t0.elapsed().as_millis();
    if cli.devtools {
        main_webview.open_devtools();
    }

    let mut navigated_to_backend = initial_start_url.is_some();
    // Re-check backend_slot right after builder.build() in case BackendReady arrived
    // while webview2_com::wait_with_pump was pumping Win32 messages before event_loop.run().
    if !navigated_to_backend {
        if let Ok(mut g) = backend_slot.lock() {
            match g.take() {
                Some(Ok((hb, ls, url, backend_ms))) => {
                    ls.spawn_crash_monitor(&rt_handle, hb.url.clone(), hb.token.clone(), proxy.clone());
                    ls_guard = Some(ls);
                    hb_guard = Some(hb);
                    backend_ms_opt = Some(backend_ms);
                    navigated_to_backend = true;
                    let _ = main_webview.load_url(&url);
                }
                Some(Err(e)) => {
                    rfd::MessageDialog::new()
                        .set_level(rfd::MessageLevel::Error)
                        .set_title("Antigravity Rust — Startup Error")
                        .set_description(&format!("Ошибка запуска language_server:\n\n{e}"))
                        .show();
                    std::process::exit(1);
                }
                None => {}
            }
        }
    }
    if navigated_to_backend {
        let nav_ms = boot_t0.elapsed().as_millis();
        let _ = std::fs::write(
            host_data_root.join("startup_timings.txt"),
            format!(
                "window_ms={window_ms}\nbackend_ms={}\nwebview_ms={webview_ms}\nnavigate_ms={nav_ms}\n",
                backend_ms_opt.unwrap_or(0)
            ),
        );
        trim_host_working_set();
    }

    let mut zoom_factor: f64 = 1.0;
    let mut child_wcvs: HashMap<String, WebView> = HashMap::new();
    let mut next_wcv_id: u64 = 1;
    let mut startup_phase_done = false;
    let mut hidden_in_tray = false;
    let persist_window_state = cli.data_dir.is_none();
    let mut tray_guard: Option<TrayGuard> = if persist_window_state {
        spawn_wake_event_listener(proxy.clone(), Arc::clone(&pending_deep_link));
        Some(spawn_tray(proxy.clone()))
    } else {
        None
    };
    let mut last_normal_state = WindowState {
        width: win_state.width.clamp(800, 3840),
        height: win_state.height.clamp(600, 2160),
        x: win_state.x.filter(|&v| v >= 0),
        y: win_state.y.filter(|&v| v >= 0),
        maximized: win_state.maximized,
    };

    let mut mini_player: Option<(tao::window::Window, WebView)> = None;
    let mut mini_pending_state: Option<serde_json::Value> = None;

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent { window_id, event, .. } => {
                let is_mini_win = mini_player
                    .as_ref()
                    .map(|(w, _)| w.id() == window_id)
                    .unwrap_or(false);
                if is_mini_win {
                    if matches!(event, WindowEvent::CloseRequested) {
                        if let Some((ref mw, _)) = mini_player {
                            mw.set_visible(false);
                        }
                        let _ = main_webview.evaluate_script(
                            "window.__agyRustEmitEvent && window.__agyRustEmitEvent('window:mini-player-closed', true);",
                        );
                    }
                    return;
                }
                match event {
                WindowEvent::Focused(true) => {
                    // Always run at full responsiveness while visible/focused (no EcoQoS throttling!)
                    set_current_process_eco_qos(false);
                    set_webview_mem_low(&main_webview, false);
                }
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
                    storage_shutdown.flush_sync();
                    if tray_guard.is_some() {
                        // Hide to system tray: keeps language_server warm for instant (<0.2s) reopen
                        hidden_in_tray = true;
                        window.set_visible(false);
                        set_webview_mem_low(&main_webview, true);
                        for wv in child_wcvs.values() {
                            set_webview_mem_low(wv, true);
                        }
                        set_current_process_priority(false);
                        set_current_process_eco_qos(true);
                        if let Some(ref ls) = ls_guard {
                            ls.set_process_priority(false);
                        }
                        trim_host_working_set();
                    } else {
                        child_wcvs.clear();
                        addons.kill_all();
                        if let Some(ls) = ls_guard.take() {
                            ls.kill_sync();
                        }
                        if let Some(mut hb) = hb_guard.take() {
                            hb.shutdown();
                        }
                        if let Ok(mut g) = backend_slot.lock() {
                            if let Some(Ok((mut hb, ls, _, _))) = g.take() {
                                ls.kill_sync();
                                hb.shutdown();
                            }
                        }
                        *control_flow = ControlFlow::Exit;
                    }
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
            }
            }
            Event::UserEvent(user_ev) => match user_ev {
                UserEvent::BackendReady => {
                    if !navigated_to_backend {
                        if let Ok(mut g) = backend_slot.lock() {
                            if let Some(Ok((hb, ls, url, backend_ms))) = g.take() {
                                ls.spawn_crash_monitor(
                                    &rt_handle,
                                    hb.url.clone(),
                                    hb.token.clone(),
                                    proxy.clone(),
                                );
                                ls_guard = Some(ls);
                                hb_guard = Some(hb);
                                navigated_to_backend = true;
                                let _ = main_webview.load_url(&url);
                                let nav_ms = boot_t0.elapsed().as_millis();
                                let _ = std::fs::write(
                                    host_data_root.join("startup_timings.txt"),
                                    format!(
                                        "window_ms={window_ms}\nbackend_ms={backend_ms}\nwebview_ms={webview_ms}\nnavigate_ms={nav_ms}\n"
                                    ),
                                );
                                trim_host_working_set();
                            }
                        }
                    }
                }
                UserEvent::BackendError(e) => {
                    rfd::MessageDialog::new()
                        .set_level(rfd::MessageLevel::Error)
                        .set_title("Antigravity Rust — Startup Error")
                        .set_description(&format!("Ошибка запуска language_server:\n\n{e}"))
                        .show();
                    *control_flow = ControlFlow::Exit;
                }
                UserEvent::StartupPhaseFinished => {
                    if !startup_phase_done {
                        startup_phase_done = true;
                        // Phase 2: drop startup AboveNormal boost back to Normal.
                        // Only engage EcoQoS + Low WebView2 memory when hidden in tray or minimized
                        // so an open visible window never stutters or throttles Win32/IPC.
                        set_current_process_priority(false);
                        if let Some(ref ls) = ls_guard {
                            ls.set_process_priority(false);
                        }
                        if hidden_in_tray || window.is_minimized() {
                            set_current_process_eco_qos(true);
                            set_webview_mem_low(&main_webview, true);
                            trim_host_working_set();
                        }
                    }
                }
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
                    WindowCommand::Minimize => {
                        set_current_process_eco_qos(true);
                        set_webview_mem_low(&main_webview, true);
                        trim_host_working_set();
                        window.set_minimized(true);
                    }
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
                        storage_shutdown.flush_sync();
                        if tray_guard.is_some() {
                            // Hide to system tray: keeps language_server warm for instant (<0.2s) reopen
                            hidden_in_tray = true;
                            window.set_visible(false);
                            set_webview_mem_low(&main_webview, true);
                            for wv in child_wcvs.values() {
                                set_webview_mem_low(wv, true);
                            }
                            set_current_process_priority(false);
                            set_current_process_eco_qos(true);
                            if let Some(ref ls) = ls_guard {
                                ls.set_process_priority(false);
                            }
                            trim_host_working_set();
                        } else {
                            child_wcvs.clear();
                            addons.kill_all();
                            if let Some(ls) = ls_guard.take() {
                                ls.kill_sync();
                            }
                            if let Some(mut hb) = hb_guard.take() {
                                hb.shutdown();
                            }
                            if let Ok(mut g) = backend_slot.lock() {
                                if let Some(Ok((mut hb, ls, _, _))) = g.take() {
                                    ls.kill_sync();
                                    hb.shutdown();
                                }
                            }
                            *control_flow = ControlFlow::Exit;
                        }
                    }
                    WindowCommand::Quit => {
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
                        storage_shutdown.flush_sync();
                        tray_guard = None;
                        mini_player = None;
                        child_wcvs.clear();
                        addons.kill_all();
                        if let Some(ls) = ls_guard.take() {
                            ls.kill_sync();
                        }
                        if let Some(mut hb) = hb_guard.take() {
                            hb.shutdown();
                        }
                        if let Ok(mut g) = backend_slot.lock() {
                            if let Some(Ok((mut hb, ls, _, _))) = g.take() {
                                ls.kill_sync();
                                hb.shutdown();
                            }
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
                        hidden_in_tray = false;
                        set_current_process_eco_qos(false);
                        window.set_visible(true);
                        if window.is_minimized() {
                            window.set_minimized(false);
                        }
                        set_webview_mem_low(&main_webview, false);
                        window.set_focus();
                        let _ = main_webview.focus();
                    }
                    WindowCommand::SetTitle(title) => {
                        window.set_title(&title);
                    }
                    WindowCommand::MiniPlayerOpen { x, y, width, height, state } => {
                        mini_pending_state = Some(state.clone());
                        if let Some((ref mw, ref mwv)) = mini_player {
                            mw.set_outer_position(PhysicalPosition::new(x.max(0), y.max(0)));
                            mw.set_inner_size(LogicalSize::new(width.clamp(150, 620) as f64, height.clamp(150, 460) as f64));
                            mw.set_always_on_top(true);
                            mw.set_visible(true);
                            if let Ok(js_val) = serde_json::to_string(&state) {
                                let _ = mwv.evaluate_script(&format!(
                                    "window.__applyMiniState && window.__applyMiniState({js_val});"
                                ));
                            }
                        } else {
                            // Dedicated WebView2 data directory so EnvironmentOptions never conflict
                            // with main_webview's custom_protocols (fixes ERROR_INVALID_STATE 0x8007139F!).
                            let mini_ctx = mini_web_context.get_or_insert_with(|| {
                                let mini_data_dir = host_data_root.join("webview2-mini");
                                let _ = std::fs::create_dir_all(&mini_data_dir);
                                WebContext::new(Some(mini_data_dir))
                            });
                            if let Some((mw, mwv)) = mini_player::create_mini_player_window(
                                target,
                                mini_ctx,
                                proxy.clone(),
                                x,
                                y,
                                width,
                                height,
                                BALANCED_WEBVIEW_ARGS,
                            ) {
                                mini_player = Some((mw, mwv));
                                let st_clone = mini_pending_state.clone();
                                let p_delay = proxy.clone();
                                rt_handle.spawn(async move {
                                    for ms in [180u64, 520] {
                                        tokio::time::sleep(Duration::from_millis(ms)).await;
                                        if let Some(ref s) = st_clone {
                                            let _ = p_delay.send_event(UserEvent::WindowCmd(
                                                WindowCommand::MiniPlayerState(s.clone()),
                                            ));
                                        }
                                    }
                                });
                            }
                        }
                    }
                    WindowCommand::MiniPlayerReady => {
                        if let (Some((_, ref mwv)), Some(ref st)) = (&mini_player, &mini_pending_state) {
                            if let Ok(js_val) = serde_json::to_string(st) {
                                let _ = mwv.evaluate_script(&format!(
                                    "window.__applyMiniState && window.__applyMiniState({js_val});"
                                ));
                            }
                        }
                    }
                    WindowCommand::MiniPlayerClose => {
                        if let Some((ref mw, _)) = mini_player {
                            mw.set_visible(false);
                        }
                    }
                    WindowCommand::MiniPlayerClosedByUser => {
                        if let Some((ref mw, _)) = mini_player {
                            mw.set_visible(false);
                        }
                        let _ = main_webview.evaluate_script(
                            "window.__agyRustEmitEvent && window.__agyRustEmitEvent('window:mini-player-closed', true);",
                        );
                    }
                    WindowCommand::MiniPlayerState(st) => {
                        mini_pending_state = Some(st.clone());
                        if let Some((_, ref mwv)) = mini_player {
                            if let Ok(js_val) = serde_json::to_string(&st) {
                                let _ = mwv.evaluate_script(&format!(
                                    "window.__applyMiniState && window.__applyMiniState({js_val});"
                                ));
                            }
                        }
                    }
                    WindowCommand::MiniPlayerStartDrag => {
                        if let Some((ref mw, _)) = mini_player {
                            let _ = mw.drag_window();
                        }
                    }
                    WindowCommand::MiniPlayerStartResize(dir_s) => {
                        if let (Some((ref mw, _)), Some(dir)) = (&mini_player, parse_resize_direction(&dir_s)) {
                            let _ = mw.drag_resize_window(dir);
                        }
                    }
                    WindowCommand::MiniPlayerControl(act) => {
                        if let Ok(s) = serde_json::to_string(&act) {
                            let _ = main_webview.evaluate_script(&format!(
                                "window.__agyRustEmitEvent && window.__agyRustEmitEvent('window:mini-player-control', {s});"
                            ));
                        }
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
                    WcvCommand::Acquire { req_id, tab_key, url } => {
                        let wc_id = next_wcv_id;
                        next_wcv_id += 1;
                        let id = tab_key
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| format!("wcv-{wc_id}"));
                        let initial = url.unwrap_or_else(|| "about:blank".to_string());
                        if let Some(existing) = child_wcvs.get(&id) {
                            if initial != "about:blank" {
                                let _ = existing.load_url(&initial);
                            }
                            reply_ok(
                                &proxy,
                                req_id,
                                serde_json::json!({
                                    "tabKey": id,
                                    "id": id,
                                    "webContentsId": wc_id,
                                    "url": initial,
                                    "title": "",
                                    "isLoading": false,
                                    "canGoBack": false,
                                    "canGoForward": false
                                }),
                            );
                        } else {
                            let wcv_ctx = wcv_web_context.get_or_insert_with(|| {
                                let wcv_data_dir = host_data_root.join("webview2-wcv");
                                let _ = std::fs::create_dir_all(&wcv_data_dir);
                                WebContext::new(Some(wcv_data_dir))
                            });
                            let load_proxy = proxy.clone();
                            let load_tab_key = id.clone();
                            let mut child_builder = WebViewBuilder::new_with_web_context(wcv_ctx)
                                .with_url(&initial)
                                .with_visible(false)
                                .with_bounds(Rect {
                                    position: WryLogicalPosition::new(0.0, 0.0).into(),
                                    size: WryLogicalSize::new(1.0, 1.0).into(),
                                });
                            #[cfg(windows)]
                            {
                                child_builder = child_builder.with_additional_browser_args(BALANCED_WEBVIEW_ARGS);
                            }
                            let child_res = child_builder
                                .with_on_page_load_handler(move |event, loaded_url| {
                                    let emit_ev = |ev_type: &str, is_loading: bool| {
                                        let _ = load_proxy.send_event(UserEvent::EmitEvent {
                                            channel: "wcv:guest-event".to_string(),
                                            payload: serde_json::json!({
                                                "type": ev_type,
                                                "tabKey": load_tab_key,
                                                "webContentsId": wc_id,
                                                "url": loaded_url,
                                                "title": "",
                                                "isLoading": is_loading,
                                                "canGoBack": true,
                                                "canGoForward": true
                                            }),
                                        });
                                    };
                                    match event {
                                        PageLoadEvent::Started => emit_ev("did-start-loading", true),
                                        PageLoadEvent::Finished => {
                                            emit_ev("did-navigate", false);
                                            emit_ev("dom-ready", false);
                                            emit_ev("did-finish-load", false);
                                            emit_ev("did-stop-loading", false);
                                        }
                                    }
                                })
                                .build_as_child(&window);
                            match child_res {
                                Ok(wv) => {
                                    child_wcvs.insert(id.clone(), wv);
                                    reply_ok(
                                        &proxy,
                                        req_id,
                                        serde_json::json!({
                                            "tabKey": id,
                                            "id": id,
                                            "webContentsId": wc_id,
                                            "url": initial,
                                            "title": "",
                                            "isLoading": false,
                                            "canGoBack": false,
                                            "canGoForward": false
                                        }),
                                    );
                                }
                                Err(e) => {
                                    ipc::reply_err(&proxy, req_id, &format!("wcv acquire failed: {e}"));
                                }
                            }
                        }
                    }
                    WcvCommand::Show { id, x, y, width, height } => {
                        if let Some(wv) = child_wcvs.get(&id) {
                            set_webview_mem_low(wv, false);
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
                            set_webview_mem_low(wv, true);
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
