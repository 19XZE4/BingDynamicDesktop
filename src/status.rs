//! What the background app is doing, shared with the tray tooltip and the settings window
//! (which runs as a separate process and reads status.json).

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::paths;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    /// One line for the tray and settings window, e.g. "Making Sunset (4 of 11)".
    pub activity: String,
    /// 0.0-1.0 for the current download or generation step, if known.
    pub progress: Option<f32>,
    pub busy: bool,
    pub current_phase: String,
    /// Local time of the next wallpaper change, "HH:MM".
    pub next_change: String,
    pub wallpaper: String,
    pub day_folder: String,
    pub image_title: String,
    pub scene: String,
    pub tier_used: String,
    pub last_error: String,
}

pub type Shared = Arc<Mutex<Status>>;

pub fn new_shared() -> Shared {
    Arc::new(Mutex::new(Status::default()))
}

pub fn update(shared: &Shared, f: impl FnOnce(&mut Status)) {
    let snapshot = {
        let mut s = shared.lock().unwrap();
        f(&mut s);
        s.clone()
    };
    if let Ok(text) = serde_json::to_string_pretty(&snapshot) {
        let file = paths::status_file();
        let tmp = file.with_extension("tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(tmp, file);
        }
    }
}

pub fn read_file() -> Status {
    std::fs::read_to_string(paths::status_file())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}
