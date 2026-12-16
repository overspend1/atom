//! Paired computers, kept in the app's data folder.
use crate::client::{Conn, unhex};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;

static DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Android hands us its internal data path at start; elsewhere it's derived.
pub fn set_dir(p: PathBuf) {
    *DIR.lock().unwrap() = Some(p);
}

pub fn dir() -> PathBuf {
    if let Some(d) = DIR.lock().unwrap().clone() {
        return d;
    }
    let env = |v: &str| std::env::var_os(v).filter(|x| !x.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        env("APPDATA").unwrap_or_else(|| PathBuf::from("."))
    } else if cfg!(any(target_os = "macos", target_os = "ios")) {
        env("HOME").map(|h| h.join("Library/Application Support")).unwrap_or_else(|| PathBuf::from("."))
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config"))).unwrap_or_else(|| PathBuf::from("."))
    };
    base.join("atom-app")
}

#[derive(Clone, Debug)]
pub struct Computer {
    pub name: String,
    pub conn: Conn,
}

fn file() -> PathBuf {
    dir().join("computers.json")
}

pub fn load() -> Vec<Computer> {
    let v: Value = std::fs::read_to_string(file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    v["computers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            Some(Computer {
                name: c["name"].as_str()?.into(),
                conn: Conn { url: c["url"].as_str()?.into(), peer: c["peer"].as_str()?.into(), secret: unhex(c["secret"].as_str()?)? },
            })
        })
        .collect()
}

pub fn save(list: &[Computer]) -> Result<(), String> {
    let v = json!({"computers": list.iter().map(|c| json!({
        "name": c.name, "url": c.conn.url, "peer": c.conn.peer,
        "secret": c.conn.secret.iter().map(|b| format!("{b:02x}")).collect::<String>(),
    })).collect::<Vec<_>>()});
    let d = dir();
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let tmp = d.join("computers.json.tmp");
    std::fs::write(&tmp, v.to_string()).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, file()).map_err(|e| e.to_string())
}

fn settings_file() -> PathBuf {
    dir().join("settings.json")
}

/// App settings (text size, defaults); an empty object when there are none yet.
pub fn settings() -> Value {
    std::fs::read_to_string(settings_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| json!({}))
}

pub fn save_settings(v: &Value) {
    let d = dir();
    let _ = std::fs::create_dir_all(&d);
    let tmp = d.join("settings.json.tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, settings_file());
    }
}

/// A stable name this device pairs under, e.g. "pixel-3f2a".
pub fn device_name() -> String {
    let f = dir().join("device");
    if let Ok(n) = std::fs::read_to_string(&f) {
        if !n.trim().is_empty() {
            return n.trim().into();
        }
    }
    let base = if cfg!(target_os = "android") {
        "android".to_string()
    } else if cfg!(target_os = "ios") {
        "iphone".to_string()
    } else {
        std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "desktop".into()).to_lowercase()
    };
    let mut b = [0u8; 2];
    let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b);
    let n = format!("{base}-app-{:02x}{:02x}", b[0], b[1]);
    let _ = std::fs::create_dir_all(dir());
    let _ = std::fs::write(&f, &n);
    n
}
