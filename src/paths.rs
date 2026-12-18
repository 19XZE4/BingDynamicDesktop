//! Where the app keeps its settings, images, AI engine, models and logs.
//!
//! Settings:   %APPDATA%\BingDynamicDesktop\config.json
//! Everything else: %LOCALAPPDATA%\BingDynamicDesktop\{images,engine,models,app.log,status.json}
//! Set BDD_HOME to put everything in one folder instead (used by tests).

use std::path::PathBuf;

pub const APP_NAME: &str = "BingDynamicDesktop";

fn home_override() -> Option<PathBuf> {
    std::env::var_os("BDD_HOME").map(PathBuf::from)
}

pub fn config_dir() -> PathBuf {
    home_override().unwrap_or_else(|| {
        dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join(APP_NAME)
    })
}

pub fn data_dir() -> PathBuf {
    home_override().unwrap_or_else(|| {
        dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join(APP_NAME)
    })
}

pub fn config_file() -> PathBuf {
    config_dir().join("config.json")
}
pub fn images_dir() -> PathBuf {
    data_dir().join("images")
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
