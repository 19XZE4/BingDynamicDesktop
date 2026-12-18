//! User settings, saved as JSON.

use serde::{Deserialize, Serialize};

use crate::paths;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    // --- Location ---------------------------------------------------------
    /// "zip" (sun times from a postal code) or "manual" (fixed sunrise/sunset).
    pub location_mode: String,
    pub zipcode: String,
    /// ISO country code for the postal code lookup.
    pub country: String,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub place_name: String,
    /// Local "HH:MM", used in manual mode.
    pub manual_sunrise: String,
    pub manual_sunset: String,

    // --- Images -----------------------------------------------------------
    /// auto | basic | light | balanced | quality
    pub model_tier: String,
    /// auto | cuda | vulkan | cpu
    pub backend: String,
    pub bing_market: String,
    pub download_uhd: bool,
    /// Put the original's full-resolution detail back after the AI edit.
    pub detail_restore: bool,
    /// Use the untouched original for the time of day it already shows.
    pub keep_original_for_matching_phase: bool,
    pub keep_days: u32,
    /// Extra arguments passed to sd-cli, for tinkering.
    pub extra_engine_args: String,

    // --- General ----------------------------------------------------------
    pub run_at_startup: bool,
    pub paused: bool,
    pub setup_done: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            location_mode: "zip".into(),
            zipcode: String::new(),
            country: "US".into(),
            latitude: None,
            longitude: None,
            place_name: String::new(),
            manual_sunrise: "07:00".into(),
            manual_sunset: "17:30".into(),
            model_tier: "auto".into(),
            backend: "auto".into(),
            bing_market: "en-US".into(),
            download_uhd: true,
            detail_restore: true,
            keep_original_for_matching_phase: true,
            keep_days: 14,
            extra_engine_args: String::new(),
            run_at_startup: true,
            paused: false,
            setup_done: false,
        }
    }
}

impl Config {
    pub fn load() -> Self {
        match std::fs::read_to_string(paths::config_file()) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                log::warn!("config.json is invalid ({e}); using defaults");
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        paths::ensure_dirs();
        let file = paths::config_file();
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(tmp, file)?;
        Ok(())
    }
}
