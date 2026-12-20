//! User settings, saved as JSON.

use serde::{Deserialize, Serialize};

use crate::paths;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    // --- Location ---------------------------------------------------------
    pub zipcode: String,
    /// ISO country code for the postal code lookup.
    pub country: String,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub place_name: String,

    // --- Timeline ---------------------------------------------------------
    /// Hand-set start times (minutes after local midnight) from edit mode, in the timeline's
    /// layout: [0] = morning twilight starts ... [9] = night starts, [10] = midnight starts.
    /// Empty means "follow the sun".
    pub custom_times: Vec<u32>,
    /// Times of day the user removed from the timeline (indexes into `phases::PHASES`).
    pub removed: Vec<usize>,

    // --- When to make new wallpapers ---------------------------------------
    /// "asap" (as soon as the new picture is posted) or "time" (at `run_at`).
    pub run_mode: String,
    /// Local "HH:MM".
    pub run_at: String,
    /// While today's set is being made: "keep" (show yesterday's version of each time of day)
    /// or "quick" (show a quick colour-graded version of today's picture).
    pub interim: String,
    /// Set by the Pause button under the timeline; the AI waits until Resume.
    pub ai_paused: bool,

    // --- AI model -----------------------------------------------------------
    /// basic | light | balanced | quality ("auto" picks one for the hardware)
    pub model_tier: String,
    /// auto | cuda | vulkan | metal | cpu (one with no build for this OS falls back to the nearest)
    pub backend: String,
    /// Put the original's full-resolution detail back after the AI edit.
    pub detail_restore: bool,
    /// Use the untouched original for the time of day it already shows.
    pub keep_original_for_matching_phase: bool,
    /// Extra arguments passed to sd-cli, for tinkering.
    pub extra_engine_args: String,

    // --- Picture source -----------------------------------------------------
    /// bing | wikipedia | apod | custom
    pub source: String,
    /// A web address of an image or a folder of pictures, for `source = custom`.
    pub custom_source: String,
    /// If the chosen source has no picture today, try the next one.
    pub source_fallback: bool,
    pub bing_market: String,
    pub download_uhd: bool,

    // --- Saved wallpapers ---------------------------------------------------
    /// Empty = the default folder.
    pub images_folder: String,
    pub keep_days: u32,
    pub auto_delete: bool,

    // --- Desktop & Windows --------------------------------------------------
    pub clock_12h: bool,
    /// fill | fit | stretch | centre | span
    pub fit: String,
    pub lock_screen: bool,
    /// Only change the lock screen and leave the desktop wallpaper alone
    /// (for Wallpaper Engine users or people who keep their own wallpaper).
    pub lock_screen_only: bool,
    pub run_at_startup: bool,
    pub plugged_in_only: bool,
    /// Wallpaper changes paused (the desktop keeps its current picture).
    pub paused: bool,
    pub setup_done: bool,

    // --- Updates ------------------------------------------------------------
    /// Check GitHub for a new version about twice a day and install it.
    pub auto_update: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            zipcode: String::new(),
            country: "US".into(),
            latitude: None,
            longitude: None,
            place_name: String::new(),
            custom_times: Vec::new(),
            removed: Vec::new(),
            run_mode: "asap".into(),
            run_at: "04:00".into(),
            interim: "keep".into(),
            ai_paused: false,
            model_tier: "auto".into(),
            backend: "auto".into(),
            detail_restore: true,
            keep_original_for_matching_phase: true,
            extra_engine_args: String::new(),
            source: "bing".into(),
            custom_source: String::new(),
            source_fallback: true,
            bing_market: "en-US".into(),
            download_uhd: true,
            images_folder: String::new(),
            keep_days: 7,
            auto_delete: true,
            clock_12h: false,
            fit: "fill".into(),
            lock_screen: true,
            lock_screen_only: false,
            run_at_startup: false,
            plugged_in_only: false,
            paused: false,
            setup_done: false,
            auto_update: true,
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let cfg: Self = match std::fs::read_to_string(paths::config_file()) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                log::warn!("config.json is invalid ({e}); using defaults");
                Self::default()
            }),
            Err(_) => Self::default(),
        };
        paths::set_images_override(&cfg.images_folder);
        cfg
    }

    pub fn save(&self) -> anyhow::Result<()> {
        paths::ensure_dirs();
        paths::set_images_override(&self.images_folder);
        let file = paths::config_file();
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(tmp, file)?;
        Ok(())
    }

    pub fn is_removed(&self, phase_index: usize) -> bool {
        self.removed.contains(&phase_index)
    }

    /// Format "HH:MM" (or a time inside a longer text) for the chosen clock.
#[allow(dead_code)] // kept for the tray and tests
    pub fn clock(&self, minutes: u32) -> String {
        fmt_clock(minutes, self.clock_12h)
    }
}

#[allow(dead_code)] // kept for the tray and tests
pub fn fmt_clock(minutes: u32, twelve: bool) -> String {
    let m = minutes % 1440;
    let (h, mm) = (m / 60, m % 60);
    if twelve {
        let h12 = if h % 12 == 0 { 12 } else { h % 12 };
        format!("{h12}:{mm:02} {}", if h < 12 { "AM" } else { "PM" })
    } else {
        format!("{h:02}:{mm:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_formats() {
        assert_eq!(fmt_clock(0, true), "12:00 AM");
        assert_eq!(fmt_clock(13 * 60 + 5, true), "1:05 PM");
        assert_eq!(fmt_clock(13 * 60 + 5, false), "13:05");
        assert_eq!(fmt_clock(1440, false), "00:00");
    }

    #[test]
    fn old_config_still_loads() {
        let old = r#"{"location_mode":"zip","zipcode":"10001","keep_days":14,"model_tier":"balanced"}"#;
        let c: Config = serde_json::from_str(old).unwrap();
        assert_eq!(c.zipcode, "10001");
        assert_eq!(c.model_tier, "balanced");
        assert_eq!(c.source, "bing");
    }
}
