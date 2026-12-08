use crate::host_bridge::generate_hex_token;
use crate::ipc::UserEvent;
use serde::Deserialize;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tao::event_loop::EventLoopProxy;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::oneshot;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonManifest {
    pub id: String,
    #[allow(dead_code)]
    pub name: String,
    #[allow(dead_code)]
    pub version: Option<String>,
    pub ipc_prefix: Option<String>,
    pub protocol: Option<String>,
    pub sidecar: Option<String>,
    pub preload: Option<String>,
    #[serde(default)]
    pub scripts: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

pub struct LoadedAddon {
    pub manifest: AddonManifest,
    pub dir: PathBuf,
    pub sidecar_port: Option<u16>,
    pub sidecar_token: Option<String>,
    child: Arc<Mutex<Option<Child>>>,
}

impl LoadedAddon {
    pub fn kill_sync(&self) {
        if let Ok(mut g) = self.child.lock() {
            if let Some(mut c) = g.take() {
                let _ = c.start_kill();
            }
        }
    }
}

#[derive(Clone, Default)]
pub struct AddonManager {
    addons: Arc<Vec<LoadedAddon>>,
    protocol_map: Arc<HashMap<String, (u16, String)>>,
}

impl AddonManager {
    pub fn addons_root() -> Option<PathBuf> {
        dirs::home_dir().map(|h| h.join(".gemini").join("antigravity").join("rust-addons"))
    }

    pub async fn load_all(parent_hwnd: isize) -> Self {
        let root = match Self::addons_root() {
            Some(r) if r.is_dir() => r,
            _ => return Self::default(),
        };

        let mut dirs_list: Vec<PathBuf> = std::fs::read_dir(&root)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && p.join("addon.json").is_file())
            .collect();
        dirs_list.sort();

        let mut loaded = Vec::new();
        let mut protocol_map = HashMap::new();

        for dir in dirs_list {
            let manifest_txt = match std::fs::read_to_string(dir.join("addon.json")) {
                Ok(s) => s,
                Err(_) => continue,
            };
            let manifest: AddonManifest = match serde_json::from_str(&manifest_txt) {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("[Addons] Invalid manifest in {}: {e}", dir.display());
                    continue;
                }
            };
            if !manifest.enabled {
                continue;
            }

            let mut sidecar_port = None;
            let mut sidecar_token = None;
            let child_arc = Arc::new(Mutex::new(None));

            if let Some(ref sidecar_rel) = manifest.sidecar {
                let bin_path = dir.join(sidecar_rel);
                if bin_path.is_file() {
                    let token = generate_hex_token(32);
                    match spawn_sidecar(&bin_path, &dir, &token, parent_hwnd).await {
                        Ok((port, child)) => {
                            sidecar_port = Some(port);
                            sidecar_token = Some(token.clone());
                            if let Ok(mut g) = child_arc.lock() {
                                *g = Some(child);
                            }
                            if let Some(ref proto) = manifest.protocol {
                                protocol_map.insert(proto.clone(), (port, token));
                            }
                        }
                        Err(e) => {
                            eprintln!("[Addons] Failed to start sidecar {}: {e}", manifest.id);
                        }
                    }
                }
            }

            loaded.push(LoadedAddon {
                manifest,
                dir,
                sidecar_port,
                sidecar_token,
                child: child_arc,
            });
        }

        Self {
            addons: Arc::new(loaded),
            protocol_map: Arc::new(protocol_map),
        }
    }

    pub fn protocol_names(&self) -> Vec<String> {
        self.protocol_map.keys().cloned().collect()
    }

    pub fn kill_all(&self) {
        for a in self.addons.iter() {
            a.kill_sync();
        }
    }

    /// Starts background event streams (`GET /events`) for any running sidecars so they can push
    /// events (e.g. download progress) into the main WebView2.
    pub fn spawn_event_listeners(&self, rt: &tokio::runtime::Handle, proxy: EventLoopProxy<UserEvent>) {
        for a in self.addons.iter() {
            if let (Some(port), Some(ref token)) = (a.sidecar_port, &a.sidecar_token) {
                let tok = token.clone();
                let prx = proxy.clone();
                let child_ref = Arc::clone(&a.child);
                rt.spawn(async move {
                    let url = format!("http://127.0.0.1:{port}/events");
                    let client = match reqwest::Client::builder().no_proxy().build() {
                        Ok(c) => c,
                        Err(_) => return,
                    };
                    loop {
                        // Stop polling once the sidecar child has been killed or exited
                        let alive = child_ref
                            .lock()
                            .ok()
                            .and_then(|mut g| {
                                g.as_mut().map(|c| matches!(c.try_wait(), Ok(None)))
                            })
                            .unwrap_or(false);
                        if !alive {
                            break;
                        }
                        let resp = client
                            .get(&url)
                            .header("Authorization", format!("Bearer {tok}"))
                            .send()
                            .await;
                        match resp {
                            Ok(mut r) if r.status().is_success() => {
                                let mut raw_buf: Vec<u8> = Vec::new();
                                while let Ok(Some(chunk)) = r.chunk().await {
                                    raw_buf.extend_from_slice(&chunk);
                                    while let Some(pos) = raw_buf.iter().position(|&b| b == b'\n') {
                                        let line_bytes: Vec<u8> = raw_buf.drain(..=pos).collect();
                                        let line = String::from_utf8_lossy(&line_bytes).trim().to_string();
                                        if let Some(json_str) = line.strip_prefix("data:") {
                                            if let Ok(val) = serde_json::from_str::<Value>(json_str.trim()) {
                                                if let Some(ch) = val.get("channel").and_then(|v| v.as_str()) {
                                                    let payload = val.get("payload").cloned().unwrap_or(Value::Null);
                                                    let _ = prx.send_event(UserEvent::EmitEvent {
                                                        channel: ch.to_string(),
                                                        payload,
                                                    });
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                });
            }
        }
    }

    /// Builds JS injected via `with_initialization_script`:
    /// 1) Each addon's `preload` runs immediately (exposes bridge objects on `window`).
    /// 2) Each addon's `scripts` run after `DOMContentLoaded` (fetches optional `/bootstrap` JS first).
    pub async fn build_init_script(&self) -> String {
        let mut out = String::new();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .ok();

        for addon in self.addons.iter() {
            if let Some(ref preload_rel) = addon.manifest.preload {
                let p = addon.dir.join(preload_rel);
                if let Ok(code) = std::fs::read_to_string(&p) {
                    out.push_str("\n// === Addon Preload: ");
                    out.push_str(&addon.manifest.id);
                    out.push_str(" ===\n");
                    out.push_str(&code);
                    out.push('\n');
                }
            }

            if !addon.manifest.scripts.is_empty() {
                let mut bootstrap_js = String::new();
                if let (Some(c), Some(port), Some(ref tok)) = (&client, addon.sidecar_port, &addon.sidecar_token) {
                    let url = format!("http://127.0.0.1:{port}/bootstrap");
                    if let Ok(resp) = c.get(&url).header("Authorization", format!("Bearer {tok}")).send().await {
                        if resp.status().is_success() {
                            if let Ok(txt) = resp.text().await {
                                bootstrap_js = txt;
                            }
                        }
                    }
                }

                let mut combined_scripts = String::new();
                combined_scripts.push_str(&bootstrap_js);
                combined_scripts.push('\n');
                for rel in &addon.manifest.scripts {
                    let p = addon.dir.join(rel);
                    if let Ok(code) = std::fs::read_to_string(&p) {
                        combined_scripts.push_str("\n// --- ");
                        combined_scripts.push_str(rel);
                        combined_scripts.push_str(" ---\n");
                        combined_scripts.push_str(&code);
                        combined_scripts.push('\n');
                    }
                }

                if !combined_scripts.trim().is_empty() {
                    let guard_key = format!(
                        "__agyAddonMounted_{}",
                        addon
                            .manifest
                            .id
                            .chars()
                            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                            .collect::<String>()
                    );
                    out.push_str("\n(function(){\n");
                    out.push_str("  function __mountAddon(){\n");
                    out.push_str(&format!("    if (window.{guard_key}) return;\n"));
                    out.push_str(&format!("    window.{guard_key} = true;\n"));
                    out.push_str("    try {\n");
                    out.push_str(&combined_scripts);
                    out.push_str("\n    } catch (e) { console.error('[Addon ");
                    out.push_str(&addon.manifest.id);
                    out.push_str("] init error:', e); }\n");
                    out.push_str("  }\n");
                    out.push_str("  if (document.readyState === 'loading') {\n");
                    out.push_str("    window.addEventListener('DOMContentLoaded', function(){ setTimeout(__mountAddon, 80); }, { once: true });\n");
                    out.push_str("  } else { setTimeout(__mountAddon, 80); }\n");
                    out.push_str("})();\n");
                }
            }
        }
        out
    }

    /// Forwards an IPC invoke to a matching addon sidecar (`POST /ipc`), returning `Some(Result<Value, String>)`
    /// if an addon owns `channel`, or `None` if no addon matches.
    pub async fn try_forward_ipc(&self, channel: &str, args: &[Value]) -> Option<Result<Value, String>> {
        for addon in self.addons.iter() {
            if let Some(ref prefix) = addon.manifest.ipc_prefix {
                if channel.starts_with(prefix.as_str()) {
                    let (port, token) = match (addon.sidecar_port, &addon.sidecar_token) {
                        (Some(p), Some(t)) => (p, t.clone()),
                        _ => return Some(Err(format!("Addon {} sidecar not running", addon.manifest.id))),
                    };
                    let url = format!("http://127.0.0.1:{port}/ipc");
                    let client = match reqwest::Client::builder()
                        .no_proxy()
                        .timeout(Duration::from_secs(60))
                        .build()
                    {
                        Ok(c) => c,
                        Err(e) => return Some(Err(e.to_string())),
                    };
                    let body = json!({ "channel": channel, "args": args });
                    match client
                        .post(&url)
                        .header("Authorization", format!("Bearer {token}"))
                        .json(&body)
                        .send()
                        .await
                    {
                        Ok(resp) => {
                            if resp.status().is_success() {
                                match resp.json::<Value>().await {
                                    Ok(v) => return Some(Ok(v)),
                                    Err(e) => return Some(Err(format!("Invalid JSON from addon: {e}"))),
                                }
                            } else {
                                let txt = resp.text().await.unwrap_or_default();
                                return Some(Err(format!("Addon IPC HTTP error: {txt}")));
                            }
                        }
                        Err(e) => return Some(Err(format!("Addon IPC request failed: {e}"))),
                    }
                }
            }
        }
        None
    }

    /// Proxies a custom protocol request (e.g. `agy-theme://local/1.jpg` or `agy-theme://audio/ym-123`)
    /// to the owning addon sidecar, preserving HTTP Range (206 Partial Content) headers.
    pub fn proxy_protocol_sync(
        &self,
        protocol: &str,
        req: &http::Request<Vec<u8>>,
        rt: &tokio::runtime::Handle,
    ) -> http::Response<Cow<'static, [u8]>> {
        let (port, token) = match self.protocol_map.get(protocol) {
            Some(pair) => pair.clone(),
            None => {
                return http::Response::builder()
                    .status(404)
                    .body(Cow::Borrowed(&[][..]))
                    .unwrap();
            }
        };

        let host = req.uri().host().unwrap_or("").to_string();
        let pq = req
            .uri()
            .path_and_query()
            .map(|p| p.as_str())
            .unwrap_or("/")
            .to_string();
        let range_hdr = req
            .headers()
            .get("range")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        let target = format!("http://127.0.0.1:{port}/protocol/{host}{pq}");
        let res = rt.block_on(async move {
            let client = reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(30))
                .build()
                .ok()?;
            let mut rb = client
                .get(&target)
                .header("Authorization", format!("Bearer {token}"));
            if let Some(r) = range_hdr {
                rb = rb.header("Range", r);
            }
            let resp = rb.send().await.ok()?;
            let status = resp.status().as_u16();
            let ct = resp
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("application/octet-stream")
                .to_string();
            let cr = resp
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            let ar = resp
                .headers()
                .get("accept-ranges")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            let bytes = resp.bytes().await.ok()?.to_vec();
            Some((status, ct, cr, ar, bytes))
        });

        match res {
            Some((status, ct, cr, ar, bytes)) => {
                let mut b = http::Response::builder()
                    .status(status)
                    .header("Content-Type", ct)
                    .header("Access-Control-Allow-Origin", "*")
                    .header("Cache-Control", "private, max-age=3600");
                if let Some(v) = cr {
                    b = b.header("Content-Range", v);
                }
                if let Some(v) = ar {
                    b = b.header("Accept-Ranges", v);
                }
                b.body(Cow::Owned(bytes))
                    .unwrap_or_else(|_| http::Response::new(Cow::Borrowed(&[][..])))
            }
            None => http::Response::builder()
                .status(502)
                .header("Access-Control-Allow-Origin", "*")
                .body(Cow::Borrowed(&[][..]))
                .unwrap(),
        }
    }
}

async fn spawn_sidecar(
    bin_path: &Path,
    addon_dir: &Path,
    token: &str,
    parent_hwnd: isize,
) -> Result<(u16, Child), String> {
    let mut cmd = Command::new(bin_path);
    cmd.args([
        "--port",
        "0",
        "--token",
        token,
        "--parent-hwnd",
        &parent_hwnd.to_string(),
        "--addon-dir",
    ])
    .arg(addon_dir)
    .current_dir(addon_dir)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());

    if let Ok(cur_exe) = std::env::current_exe() {
        cmd.env("ANTIGRAVITY_RUST_EXE", cur_exe);
    }
    cmd.env("ANTIGRAVITY_RUST_PID", std::process::id().to_string());

    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("spawn {} failed: {e}", bin_path.display()))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "missing sidecar stdout".to_string())?;

    let (tx, rx) = oneshot::channel::<u16>();
    let tx = Arc::new(Mutex::new(Some(tx)));

    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(rest) = line.trim().strip_prefix("SIDECAR_PORT=") {
                if let Ok(port) = rest.trim().parse::<u16>() {
                    if let Ok(mut g) = tx.lock() {
                        if let Some(sender) = g.take() {
                            let _ = sender.send(port);
                        }
                    }
                }
            }
        }
    });

    match tokio::time::timeout(Duration::from_secs(8), rx).await {
        Ok(Ok(port)) => Ok((port, child)),
        _ => {
            let _ = child.start_kill();
            Err("sidecar did not report SIDECAR_PORT in time".to_string())
        }
    }
}
