use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowState {
    pub width: u32,
    pub height: u32,
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub maximized: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            width: 1360,
            height: 860,
            x: None,
            y: None,
            maximized: false,
        }
    }
}

pub fn antigravity_appdata_dir() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("Antigravity")
}

pub fn rust_host_data_dir() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("AntigravityRust")
}

enum FlushMsg {
    Snapshot(HashMap<String, String>),
    Sync(mpsc::Sender<()>),
}

#[derive(Clone)]
pub struct StorageManager {
    path: PathBuf,
    cache: Arc<RwLock<HashMap<String, String>>>,
    flush_tx: Arc<Mutex<mpsc::Sender<FlushMsg>>>,
}

impl StorageManager {
    pub fn open_default() -> Self {
        let dir = antigravity_appdata_dir();
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("app_storage.json");
        let initial = Self::load_from_disk(&path);
        let (tx, rx) = mpsc::channel::<FlushMsg>();
        let writer_path = path.clone();
        thread::spawn(move || {
            while let Ok(msg) = rx.recv() {
                match msg {
                    FlushMsg::Snapshot(mut latest) => {
                        // Coalesce any rapid burst of updates into a single atomic disk write
                        let mut sync_waiters = Vec::new();
                        while let Ok(next) = rx.try_recv() {
                            match next {
                                FlushMsg::Snapshot(snap) => latest = snap,
                                FlushMsg::Sync(done) => sync_waiters.push(done),
                            }
                        }
                        let _ = Self::write_atomic(&writer_path, &latest);
                        for w in sync_waiters {
                            let _ = w.send(());
                        }
                    }
                    FlushMsg::Sync(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
        Self {
            path,
            cache: Arc::new(RwLock::new(initial)),
            flush_tx: Arc::new(Mutex::new(tx)),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn flush_sync(&self) {
        let (done_tx, done_rx) = mpsc::channel();
        if let Ok(tx) = self.flush_tx.lock() {
            if tx.send(FlushMsg::Sync(done_tx)).is_ok() {
                let _ = done_rx.recv_timeout(Duration::from_secs(2));
            }
        }
    }

    fn load_from_disk(path: &Path) -> HashMap<String, String> {
        let content = match fs::read_to_string(path) {
            Ok(c) if !c.trim().is_empty() => c,
            _ => return HashMap::new(),
        };
        match serde_json::from_str::<serde_json::Value>(&content) {
            Ok(serde_json::Value::Object(map)) => {
                let mut out = HashMap::with_capacity(map.len());
                for (k, v) in map {
                    if let Some(s) = v.as_str() {
                        out.insert(k, s.to_string());
                    } else if !v.is_null() {
                        out.insert(k, v.to_string());
                    }
                }
                out
            }
            _ => HashMap::new(),
        }
    }

    pub fn get_items(&self) -> HashMap<String, String> {
        self.cache.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn update_items(
        &self,
        changes: HashMap<String, Option<String>>,
    ) -> Result<HashMap<String, Option<String>>, String> {
        let mut applied = HashMap::new();
        let snapshot = {
            let mut guard = self
                .cache
                .write()
                .map_err(|_| "storage lock poisoned".to_string())?;
            for (k, v) in changes {
                match v {
                    Some(val) => {
                        guard.insert(k.clone(), val.clone());
                        applied.insert(k, Some(val));
                    }
                    None => {
                        guard.remove(&k);
                        applied.insert(k, None);
                    }
                }
            }
            guard.clone()
        };

        if let Ok(tx) = self.flush_tx.lock() {
            let _ = tx.send(FlushMsg::Snapshot(snapshot));
        }
        Ok(applied)
    }

    fn write_atomic(path: &Path, items: &HashMap<String, String>) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
        }
        let json = serde_json::to_string_pretty(items)
            .map_err(|e| format!("serialize storage failed: {e}"))?;
        let tmp = path.with_extension("json.rust.tmp");
        fs::write(&tmp, json).map_err(|e| format!("write temp storage failed: {e}"))?;

        let delays = [50u64, 100, 150, 200];
        let mut last_err = None;
        for delay in delays {
            match fs::rename(&tmp, path) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last_err = Some(e);
                    thread::sleep(Duration::from_millis(delay));
                }
            }
        }
        // Fallback direct write if rename was blocked on Windows
        fs::write(path, fs::read(&tmp).unwrap_or_default())
            .map_err(|e| format!("atomic replace failed ({:?}) and fallback failed: {e}", last_err))?;
        let _ = fs::remove_file(&tmp);
        Ok(())
    }
}

pub fn load_window_state() -> WindowState {
    let p = rust_host_data_dir().join("window_state.json");
    match fs::read_to_string(p) {
        Ok(s) => serde_json::from_str(&s).unwrap_or_default(),
        Err(_) => WindowState::default(),
    }
}

pub fn save_window_state(state: &WindowState) {
    let dir = rust_host_data_dir();
    let _ = fs::create_dir_all(&dir);
    if let Ok(json) = serde_json::to_string_pretty(state) {
        let _ = fs::write(dir.join("window_state.json"), json);
    }
}
