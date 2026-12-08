use crate::host_bridge::{generate_hex_token, APP_VERSION};
use crate::storage::rust_host_data_dir;
use regex::Regex;
use serde::Deserialize;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tao::event_loop::EventLoopProxy;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::oneshot;

use crate::ipc::UserEvent;

const LS_API_SERVER_URL: &str = "https://generativelanguage.googleapis.com";
const LS_CLOUD_CODE_ENDPOINT: &str = "https://daily-cloudcode-pa.googleapis.com";
const LS_STARTUP_TIMEOUT_SECS: u64 = 60;
const MINT_MAX_WAIT_SECS: u64 = 30;
const MINT_ATTEMPT_TIMEOUT_SECS: u64 = 5;
const MINT_RETRY_DELAY_MS: u64 = 150;

pub struct LanguageServerHandle {
    pub port: u16,
    pub csrf_token: String,
    pub binary_path: PathBuf,
    pub log_path: PathBuf,
    child: Arc<Mutex<Option<Child>>>,
    intentional_shutdown: Arc<AtomicBool>,
}

impl LanguageServerHandle {
    pub fn base_url(&self) -> String {
        format!("https://127.0.0.1:{}", self.port)
    }

    pub fn mark_intentional_shutdown(&self) {
        self.intentional_shutdown.store(true, Ordering::SeqCst);
    }

    pub fn kill_sync(&self) {
        self.mark_intentional_shutdown();
        if let Ok(mut guard) = self.child.lock() {
            if let Some(mut c) = guard.take() {
                let _ = c.start_kill();
            }
        }
    }

    /// Background supervisor: if `language_server.exe` exits unexpectedly (not intentional shutdown),
    /// restarts it (up to 3 times per 60s window, 2s cooldown), mints a fresh bootstrap token,
    /// and navigates the main WebView2 to the new local URL.
    pub fn spawn_crash_monitor(
        &self,
        rt: &tokio::runtime::Handle,
        host_bridge_url: String,
        host_bridge_token: String,
        proxy: EventLoopProxy<UserEvent>,
    ) {
        let child_arc = Arc::clone(&self.child);
        let intentional = Arc::clone(&self.intentional_shutdown);
        let ls_binary = self.binary_path.clone();

        rt.spawn(async move {
            let mut restart_times: Vec<Instant> = Vec::new();
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                if intentional.load(Ordering::SeqCst) {
                    break;
                }
                let exited = {
                    let mut g = match child_arc.lock() {
                        Ok(g) => g,
                        Err(_) => break,
                    };
                    match g.as_mut() {
                        Some(c) => match c.try_wait() {
                            Ok(Some(_status)) => {
                                *g = None;
                                true
                            }
                            Ok(None) => false,
                            Err(_) => false,
                        },
                        None => false,
                    }
                };
                if !exited || intentional.load(Ordering::SeqCst) {
                    continue;
                }

                let now = Instant::now();
                restart_times.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
                if restart_times.len() >= 3 {
                    eprintln!("[LS Monitor] Too many restarts in 60s; stopping auto-restart.");
                    break;
                }
                restart_times.push(now);
                eprintln!("[LS Monitor] language_server exited unexpectedly; restarting in 2s...");
                tokio::time::sleep(Duration::from_secs(2)).await;
                if intentional.load(Ordering::SeqCst) {
                    break;
                }

                match start_language_server(ls_binary.clone(), &host_bridge_url, &host_bridge_token).await {
                    Ok(new_ls) => {
                        let new_port = new_ls.port;
                        let new_csrf = new_ls.csrf_token.clone();
                        // Move child into shared slot so Drop of `new_ls` won't kill it
                        let taken_child = new_ls.child.lock().ok().and_then(|mut g| g.take());
                        new_ls.mark_intentional_shutdown();
                        if let Ok(mut g) = child_arc.lock() {
                            *g = taken_child;
                        }
                        if let Ok(tok) = mint_bootstrap_token_with_retry(new_port, &new_csrf).await {
                            let new_url = format!("https://127.0.0.1:{new_port}/#t={tok}");
                            let _ = proxy.send_event(UserEvent::NavigateMain(new_url));
                        }
                    }
                    Err(e) => {
                        eprintln!("[LS Monitor] Restart failed: {e}");
                    }
                }
            }
        });
    }
}

impl Drop for LanguageServerHandle {
    fn drop(&mut self) {
        self.kill_sync();
    }
}

pub fn discover_language_server(override_path: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = override_path {
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    if let Ok(env_p) = std::env::var("ANTIGRAVITY_LS_BIN") {
        let p = PathBuf::from(env_p.trim());
        if p.is_file() {
            return Some(p);
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("resources").join("bin").join("language_server.exe"));
            candidates.push(dir.join("bin").join("language_server.exe"));
            candidates.push(dir.join("language_server.exe"));
        }
    }
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        let base = PathBuf::from(local_app).join("Programs");
        candidates.push(base.join("Antigravity").join("resources").join("bin").join("language_server.exe"));
        candidates.push(base.join("antigravity").join("resources").join("bin").join("language_server.exe"));
    }
    if let Ok(pf) = std::env::var("ProgramFiles") {
        candidates.push(PathBuf::from(pf).join("Antigravity").join("resources").join("bin").join("language_server.exe"));
    }

    // Linux / macOS fallbacks
    #[cfg(not(windows))]
    {
        candidates.push(PathBuf::from("/usr/share/antigravity/resources/bin/language_server"));
        candidates.push(PathBuf::from("/opt/Antigravity/resources/bin/language_server"));
        candidates.push(PathBuf::from("/opt/antigravity/resources/bin/language_server"));
    }

    candidates.into_iter().find(|p| p.is_file())
}

pub async fn start_language_server(
    ls_binary: PathBuf,
    host_bridge_url: &str,
    host_bridge_token: &str,
) -> Result<LanguageServerHandle, String> {
    let csrf_token = generate_hex_token(32);

    let log_dir = rust_host_data_dir();
    let _ = fs::create_dir_all(&log_dir);
    let log_path = log_dir.join("language_server.log");
    let log_file = Arc::new(Mutex::new(
        OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&log_path)
            .ok(),
    ));

    let mut cmd = Command::new(&ls_binary);
    cmd.args([
        "--standalone",
        "--override_ide_name",
        "antigravity",
        "--subclient_type",
        "hub",
        "--override_ide_version",
        APP_VERSION,
        "--override_user_agent_name",
        "antigravity",
        "--https_server_port",
        "0",
        "--app_data_dir",
        "antigravity",
        "--api_server_url",
        LS_API_SERVER_URL,
        "--cloud_code_endpoint",
        LS_CLOUD_CODE_ENDPOINT,
        "--enable_sidecars",
        &format!("--host_bridge_url={host_bridge_url}"),
        "--read_host_bridge_token_from_stdin",
    ]);

    cmd.env("ANTIGRAVITY_SERVER_CSRF_TOKEN", &csrf_token);
    cmd.env("AGY_REQUIRE_AUTHENTICATED_UI_BOOTSTRAP", "1");
    cmd.env("CHROME_DEVTOOLS_MCP_NO_CONFIG_DISCOVERY", "1");
    cmd.env("CHROME_DEVTOOLS_MCP_NO_USAGE_STATISTICS", "1");
    cmd.env("CHROME_DEVTOOLS_MCP_NO_UPDATE_CHECKS", "1");

    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn {}: {e}", ls_binary.display()))?;

    // Send host_bridge_token + empty line 2 and close stdin (exact desktop protocol)
    if let Some(mut stdin) = child.stdin.take() {
        let payload = format!("{host_bridge_token}\n\n");
        let _ = stdin.write_all(payload.as_bytes()).await;
        let _ = stdin.flush().await;
        drop(stdin);
    }

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let port_re = Arc::new(
        Regex::new(r"(?i)listening on \w+ port at (\d+) for HTTP(S)?\b")
            .expect("valid port regex"),
    );
    let auth_re = Arc::new(
        Regex::new(r"https://accounts\.google\.com/o/oauth2/auth\S+")
            .expect("valid auth regex"),
    );

    let (port_tx, port_rx) = oneshot::channel::<u16>();
    let port_tx = Arc::new(Mutex::new(Some(port_tx)));

    let spawn_reader = |stream_opt: Option<_>,
                        is_err: bool,
                        port_re: Arc<Regex>,
                        auth_re: Arc<Regex>,
                        port_tx: Arc<Mutex<Option<oneshot::Sender<u16>>>>,
                        log_file: Arc<Mutex<Option<fs::File>>>| {
        if let Some(stream) = stream_opt {
            tokio::spawn(async move {
                let mut reader = BufReader::new(stream).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    if let Ok(mut guard) = log_file.lock() {
                        if let Some(f) = guard.as_mut() {
                            let prefix = if is_err { "[ERR] " } else { "[OUT] " };
                            let _ = writeln!(f, "{prefix}{line}");
                        }
                    }
                    if let Some(caps) = port_re.captures(&line) {
                        if let Some(m) = caps.get(1) {
                            if let Ok(p) = m.as_str().parse::<u16>() {
                                if let Ok(mut tx_guard) = port_tx.lock() {
                                    if let Some(tx) = tx_guard.take() {
                                        let _ = tx.send(p);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(m) = auth_re.find(&line) {
                        let _ = open::that(m.as_str());
                    }
                }
            });
        }
    };

    if let Some(out) = stdout {
        spawn_reader(
            Some(out),
            false,
            Arc::clone(&port_re),
            Arc::clone(&auth_re),
            Arc::clone(&port_tx),
            Arc::clone(&log_file),
        );
    }
    if let Some(err) = stderr {
        let port_re2 = Arc::clone(&port_re);
        let auth_re2 = Arc::clone(&auth_re);
        let port_tx2 = Arc::clone(&port_tx);
        let log_file2 = Arc::clone(&log_file);
        tokio::spawn(async move {
            let mut reader = BufReader::new(err).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                if let Ok(mut guard) = log_file2.lock() {
                    if let Some(f) = guard.as_mut() {
                        let _ = writeln!(f, "[ERR] {line}");
                    }
                }
                if let Some(caps) = port_re2.captures(&line) {
                    if let Some(m) = caps.get(1) {
                        if let Ok(p) = m.as_str().parse::<u16>() {
                            if let Ok(mut tx_guard) = port_tx2.lock() {
                                if let Some(tx) = tx_guard.take() {
                                    let _ = tx.send(p);
                                }
                            }
                        }
                    }
                }
                if let Some(m) = auth_re2.find(&line) {
                    let _ = open::that(m.as_str());
                }
            }
        });
    }

    let child_arc = Arc::new(Mutex::new(Some(child)));
    let port = match tokio::time::timeout(Duration::from_secs(LS_STARTUP_TIMEOUT_SECS), port_rx).await {
        Ok(Ok(p)) => p,
        Ok(Err(_)) => {
            if let Ok(mut g) = child_arc.lock() {
                if let Some(mut c) = g.take() {
                    let _ = c.start_kill();
                }
            }
            return Err(format!(
                "language_server exited before reporting its port. Check log: {}",
                log_path.display()
            ));
        }
        Err(_) => {
            if let Ok(mut g) = child_arc.lock() {
                if let Some(mut c) = g.take() {
                    let _ = c.start_kill();
                }
            }
            return Err(format!(
                "Timeout waiting for language_server port ({LS_STARTUP_TIMEOUT_SECS}s). Check log: {}",
                log_path.display()
            ));
        }
    };

    Ok(LanguageServerHandle {
        port,
        csrf_token,
        binary_path: ls_binary,
        log_path,
        child: child_arc,
        intentional_shutdown: Arc::new(AtomicBool::new(false)),
    })
}

#[derive(Deserialize)]
struct MintResponse {
    #[serde(rename = "bootstrapToken")]
    bootstrap_token: String,
}

pub async fn mint_bootstrap_token_with_retry(port: u16, csrf_token: &str) -> Result<String, String> {
    let url = format!("https://127.0.0.1:{port}/auth/mint");
    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(MINT_ATTEMPT_TIMEOUT_SECS))
        .no_proxy()
        .build()
        .map_err(|e| format!("reqwest client init failed: {e}"))?;

    let deadline = Instant::now() + Duration::from_secs(MINT_MAX_WAIT_SECS);
    let mut last_err = String::from("no attempts completed");

    while Instant::now() < deadline {
        match client
            .post(&url)
            .header("Content-Type", "application/json")
            .header("x-codeium-csrf-token", csrf_token)
            .body("{}")
            .send()
            .await
        {
            Ok(resp) => {
                let status = resp.status().as_u16();
                if status == 200 {
                    match resp.json::<MintResponse>().await {
                        Ok(parsed) if !parsed.bootstrap_token.is_empty() => {
                            return Ok(parsed.bootstrap_token);
                        }
                        Ok(_) => return Err("empty bootstrapToken in /auth/mint response".into()),
                        Err(e) => return Err(format!("invalid JSON from /auth/mint: {e}")),
                    }
                } else if status == 502 || status == 503 || status == 504 {
                    last_err = format!("HTTP {status}");
                } else {
                    let body = resp.text().await.unwrap_or_default();
                    return Err(format!("/auth/mint failed with HTTP {status}: {body}"));
                }
            }
            Err(e) => {
                last_err = e.to_string();
            }
        }
        tokio::time::sleep(Duration::from_millis(MINT_RETRY_DELAY_MS)).await;
    }

    Err(format!(
        "Timed out minting bootstrap token after {MINT_MAX_WAIT_SECS}s: {last_err}"
    ))
}
