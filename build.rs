use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(path) = Command::new("where").arg("rc.exe").output() {
        if path.status.success() {
            let s = String::from_utf8_lossy(&path.stdout);
            if let Some(first) = s.lines().next() {
                let p = PathBuf::from(first.trim());
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }

    let kits_root = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(kits_root) {
        let mut versions: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path().join("x64").join("rc.exe"))
            .filter(|p| p.is_file())
            .collect();
        versions.sort();
        if let Some(latest) = versions.pop() {
            return Some(latest);
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/icon_64.rgba");

    #[cfg(windows)]
    {
        let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
        let res_path = out_dir.join("app.res");
        if let Some(rc_exe) = find_rc_exe() {
            let status = Command::new(&rc_exe)
                .args(["/nologo", "/fo"])
                .arg(&res_path)
                .arg("app.rc")
                .status();
            match status {
                Ok(s) if s.success() && res_path.is_file() => {
                    println!("cargo:rustc-link-arg-bins={}", res_path.display());
                }
                _ => {
                    println!("cargo:warning=rc.exe failed to compile app.rc");
                }
            }
        } else {
            println!("cargo:warning=rc.exe not found; executable PE icon will not be embedded");
        }
    }
}
