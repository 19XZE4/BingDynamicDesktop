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
    /// Key of the time of day being made right now, and the model making it.
    pub making: String,
    pub making_tier: String,
    pub eta_minutes: Option<u32>,
    /// Model install started from Settings: tier key, 0-1 progress, one-line text.
    pub install_tier: String,
    pub install_progress: f32,
    pub install_text: String,
    pub install_error: String,
    /// The wallpaper the user picked in the overview (empty when following the sun).
    pub held: String,
    /// Waiting for the charger (only when "Only run the AI while plugged in" is on).
    pub waiting_for_power: bool,
    /// The background app's version (the window compares it with its own).
    pub version: String,
    /// A downloaded update waiting for the window to close before it's installed.
    pub update_ready: String,
    /// Answer to "Check for new picture" (e.g. "Got a new picture"), and when it came (Unix secs).
    pub check_result: String,
    pub check_at: u64,
    /// Process id of the background app, so others (the GNOME Shell extension) can tell it's
    /// running: status.json is rewritten at least every 20 seconds while it is.
    pub pid: u32,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pid_is_written_and_old_files_still_read() {
        let s = Status { pid: 4242, image_title: "Fjord".into(), ..Default::default() };
        let text = serde_json::to_string(&s).unwrap();
        assert!(text.contains("\"pid\":4242"), "{text}");
        let old: Status = serde_json::from_str(r#"{"activity":"Idle","busy":false}"#).unwrap();
        assert_eq!(old.pid, 0);
        assert_eq!(old.activity, "Idle");
    }
}
