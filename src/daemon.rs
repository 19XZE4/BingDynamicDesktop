//! The background app's brain: keeps the wallpaper matched to the time of day and runs the
//! daily download/generation job. The tray (Windows) or a plain loop (elsewhere) calls `tick`.

use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use chrono::{Local, Utc};

use crate::config::Config;
use crate::status::{self, Shared};
use crate::{paths, phases, pipeline, solar, winsys};

const BING_CHECK_EVERY: Duration = Duration::from_secs(30 * 60);
const RETRY_AFTER_ERROR: Duration = Duration::from_secs(10 * 60);
const WALLPAPER_CHECK_EVERY: Duration = Duration::from_secs(20);

pub struct Daemon {
    pub cfg: Config,
    pub status: Shared,
    config_mtime: Option<SystemTime>,
    worker: Option<JoinHandle<bool>>,
    next_bing_check: Instant,
    next_wallpaper_check: Instant,
    last_wallpaper: Option<PathBuf>,
}

fn mtime(p: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

impl Daemon {
    pub fn new() -> Self {
        let cfg = Config::load();
        winsys::set_run_at_startup(cfg.run_at_startup);
        Self {
            config_mtime: mtime(&paths::config_file()),
            cfg,
            status: status::new_shared(),
            worker: None,
            next_bing_check: Instant::now(),
            next_wallpaper_check: Instant::now(),
            last_wallpaper: None,
        }
    }

    pub fn busy(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| !w.is_finished())
    }

    /// Start the daily job in the background (no-op if it's already running).
    pub fn start_update(&mut self, force_regenerate: bool) {
        if self.busy() {
            return;
        }
        let cfg = self.cfg.clone();
        let shared = self.status.clone();
        self.worker = Some(std::thread::spawn(move || {
            match pipeline::run_daily(&cfg, &shared, force_regenerate) {
                Ok(()) => true,
                Err(e) => {
                    log::error!("Daily update failed: {e:#}");
                    false
                }
            }
        }));
        self.next_wallpaper_check = Instant::now() + Duration::from_secs(5);
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn set_paused(&mut self, paused: bool) {
        self.cfg.paused = paused;
        let _ = self.cfg.save();
        self.config_mtime = mtime(&paths::config_file());
        self.last_wallpaper = None;
    }

    fn reload_config_if_changed(&mut self) {
        let m = mtime(&paths::config_file());
        if m != self.config_mtime {
            self.config_mtime = m;
            let new = Config::load();
            let regenerate = new.model_tier != self.cfg.model_tier || new.backend != self.cfg.backend;
            let market_changed = new.bing_market != self.cfg.bing_market;
            winsys::set_run_at_startup(new.run_at_startup);
            self.cfg = new;
            self.last_wallpaper = None;
            self.next_wallpaper_check = Instant::now();
            if market_changed || regenerate {
                self.next_bing_check = Instant::now();
            }
            log::info!("Settings changed; reloaded");
        }
    }

    fn handle_commands(&mut self) {
        let file = paths::command_file();
        if let Ok(cmd) = std::fs::read_to_string(&file) {
            let _ = std::fs::remove_file(&file);
            match cmd.trim() {
                "regenerate" => self.start_update(true),
                "refresh" => self.start_update(false),
                other => log::warn!("Unknown command {other:?}"),
            }
        }
    }

    /// Call about once a second.
    pub fn tick(&mut self) {
        self.reload_config_if_changed();
        self.handle_commands();
        let now = Instant::now();

        // Collect a finished worker.
        if let Some(w) = &self.worker {
            if w.is_finished() {
                let ok = self.worker.take().unwrap().join().unwrap_or(false);
                self.next_bing_check = now + if ok { BING_CHECK_EVERY } else { RETRY_AFTER_ERROR };
                self.last_wallpaper = None;
                self.next_wallpaper_check = now;
            }
        }

        if self.cfg.setup_done && now >= self.next_bing_check && !self.busy() {
            self.next_bing_check = now + BING_CHECK_EVERY;
            self.check_bing();
        }

        if now >= self.next_wallpaper_check {
            self.next_wallpaper_check = now + WALLPAPER_CHECK_EVERY;
            self.apply_wallpaper();
        }
    }

    /// Ask Bing for today's image; the worker skips everything that's already done, so this
    /// costs one small request when nothing is new.
    fn check_bing(&mut self) {
        self.start_update(false);
    }

    fn apply_wallpaper(&mut self) {
        let (phase, next) = solar::current(&self.cfg, Utc::now());
        let label = phases::by_key(phase).map(|p| p.label).unwrap_or(phase);
        let next_txt = next.map(|n| n.with_timezone(&Local).format("%H:%M").to_string()).unwrap_or_default();
        status::update(&self.status, |s| {
            s.current_phase = label.to_string();
            s.next_change = next_txt.clone();
        });
        if self.cfg.paused {
            return;
        }
        let Some(img) = pipeline::image_for_phase(phase) else { return };
        if self.last_wallpaper.as_ref() == Some(&img) {
            return;
        }
        if winsys::set_wallpaper(&img) || !cfg!(windows) {
            log::info!("Wallpaper -> {} ({label})", img.display());
            status::update(&self.status, |s| s.wallpaper = img.display().to_string());
            self.last_wallpaper = Some(img);
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn tooltip(&self) -> String {
        let s = self.status.lock().unwrap().clone();
        let mut t = format!("Bing Dynamic Desktop\n{}", s.current_phase);
        if !s.next_change.is_empty() {
            t.push_str(&format!(" until {}", s.next_change));
        }
        if self.cfg.paused {
            t.push_str(" (paused)");
        }
        if s.busy {
            t.push('\n');
            t.push_str(&s.activity);
        }
        // Windows limits tray tooltips to 127 characters.
        t.chars().take(127).collect()
    }
}

pub fn open_settings() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--settings").spawn();
    }
}
