//! Where the app keeps its settings, pictures, AI engine, models and logs.
//!
//! The app is portable: everything lives in a `data` folder next to the exe, so the whole
//! thing can be moved or deleted as one folder. If that folder can't be written (for example
//! the exe sits in Program Files), it falls back to %LOCALAPPDATA%\BingDynamicDesktop.
//! Set BDD_HOME to put everything in another folder (used by tests).

use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

pub const APP_NAME: &str = "BingDynamicDesktop";

fn writable(dir: &std::path::Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".write-test");
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(probe);
    ok
}

/// The one folder that holds everything.
pub fn home() -> PathBuf {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        if let Some(h) = std::env::var_os("BDD_HOME") {
            return PathBuf::from(h);
        }
        let exe = std::env::current_exe().ok();
        // Inside a macOS .app the bundle must stay untouched (and may be read-only), so the
        // data goes to ~/Library/Application Support instead.
        let in_bundle = exe.as_ref().is_some_and(|e| e.to_string_lossy().contains(".app/Contents/MacOS/"));
        if let Some(dir) = exe.and_then(|e| e.parent().map(|p| p.join("data"))).filter(|_| !in_bundle) {
            if writable(&dir) {
                return dir;
            }
        }
        dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join(APP_NAME)
    })
    .clone()
}

pub fn config_dir() -> PathBuf {
    home()
}

pub fn data_dir() -> PathBuf {
    home()
}

pub fn config_file() -> PathBuf {
    config_dir().join("config.json")
}
static IMAGES_OVERRIDE: RwLock<Option<PathBuf>> = RwLock::new(None);

/// The user's chosen wallpaper folder (empty = default). Set whenever settings are loaded.
pub fn set_images_override(folder: &str) {
    let v = if folder.trim().is_empty() { None } else { Some(PathBuf::from(folder.trim())) };
    if let Ok(mut g) = IMAGES_OVERRIDE.write() {
        *g = v;
    }
}

pub fn default_images_dir() -> PathBuf {
    data_dir().join("images")
}

pub fn images_dir() -> PathBuf {
    IMAGES_OVERRIDE.read().ok().and_then(|g| g.clone()).unwrap_or_else(default_images_dir)
}
pub fn engine_dir() -> PathBuf {
    data_dir().join("engine")
}
pub fn models_dir() -> PathBuf {
    data_dir().join("models")
}
pub fn status_file() -> PathBuf {
    data_dir().join("status.json")
}
/// Requests from the settings window to the background app (e.g. "regenerate").
pub fn command_file() -> PathBuf {
    data_dir().join("command.txt")
}

pub fn ensure_dirs() {
    for d in [config_dir(), data_dir(), images_dir(), engine_dir(), models_dir()] {
        let _ = std::fs::create_dir_all(d);
    }
}
