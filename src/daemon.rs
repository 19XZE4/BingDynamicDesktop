//! The background app's brain: keeps the wallpaper matched to the time of day and runs the
//! daily download/generation job. The tray (Windows) or a plain loop (elsewhere) calls `tick`.

use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use chrono::{Local, Utc};

use crate::config::Config;
use crate::status::{self, Shared};
use crate::{bing, engine, hardware, paths, phases, pipeline, solar, sources, update, winsys};

const BING_CHECK_EVERY: Duration = Duration::from_secs(30 * 60);
const RETRY_AFTER_ERROR: Duration = Duration::from_secs(10 * 60);
const WALLPAPER_CHECK_EVERY: Duration = Duration::from_secs(20);
const UPDATE_CHECK_EVERY: Duration = Duration::from_secs(12 * 3600);
const FIRST_UPDATE_CHECK: Duration = Duration::from_secs(3 * 60);

pub struct Daemon {
    pub cfg: Config,
    pub status: Shared,
    config_mtime: Option<SystemTime>,
    worker: Option<JoinHandle<bool>>,
    next_bing_check: Instant,
    next_wallpaper_check: Instant,
    /// The wallpaper last set, with its file time (a remade picture at the same path counts as new).
    last_wallpaper: Option<(PathBuf, Option<SystemTime>)>,
    last_lock_screen: Option<PathBuf>,
    /// A wallpaper picked in the overview window; the sun is ignored until "live".
    held: Option<PathBuf>,
    installer: Option<JoinHandle<()>>,
    /// Automatic update: checks GitHub and downloads; hands back the staged new version.
    updater: Option<JoinHandle<Option<(String, PathBuf)>>>,
    next_update_check: Instant,
    /// A downloaded update waiting for a quiet moment to be installed.
    ready_update: Option<(String, PathBuf)>,
    /// "Check for new picture" is waiting for the worker: the newest day folder before it ran.
    check_pending: Option<Option<PathBuf>>,
    /// The running job was stopped for a settings change and should start again straight away.
    restart_after_stop: bool,
    /// Set when the background app should close (after an update, or the "quit" command).
    pub quit_requested: bool,
}

fn mtime(p: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

impl Daemon {
    pub fn new() -> Self {
        let cfg = Config::load();
        winsys::set_run_at_startup(cfg.run_at_startup);
        for day in crate::bing::local_days() {
            pipeline::migrate_day(&day);
        }
        let status = status::new_shared();
        status::update(&status, |s| {
            s.version = env!("CARGO_PKG_VERSION").into();
            s.pid = std::process::id();
        });
        Self {
            config_mtime: mtime(&paths::config_file()),
            cfg,
            status,
            worker: None,
            next_bing_check: Instant::now(),
            next_wallpaper_check: Instant::now(),
            last_wallpaper: None,
            last_lock_screen: None,
            held: None,
            installer: None,
            updater: None,
            ready_update: None,
            // With a local test server set, check almost straight away.
            next_update_check: Instant::now()
                + if update::test_url().is_some() { Duration::from_secs(5) } else { FIRST_UPDATE_CHECK },
            quit_requested: false,
            check_pending: None,
            restart_after_stop: false,
        }
    }

    pub fn busy(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| !w.is_finished())
    }

    /// Why the AI shouldn't run right now, if there's a reason.
    fn blocked(&self) -> Option<&'static str> {
        if self.cfg.ai_paused {
            return Some("Paused");
        }
        if self.cfg.plugged_in_only && winsys::on_battery() {
            return Some("Waiting for the charger");
        }
        None
    }

    /// In "at a set time" mode, whether today's time has come.
    fn run_time_reached(&self) -> bool {
        if self.cfg.run_mode != "time" {
            return true;
        }
        let Some(at) = solar::parse_hhmm(&self.cfg.run_at) else { return true };
        Local::now().time() >= at
    }

    /// Start the daily job in the background (no-op if it's already running).
    pub fn start_update(&mut self, force_regenerate: bool) {
        if self.busy() {
            return;
        }
        if let Some(why) = self.blocked() {
            status::update(&self.status, |s| {
                s.activity = why.into();
                s.waiting_for_power = why.starts_with("Waiting");
            });
            return;
        }
        status::update(&self.status, |s| s.waiting_for_power = false);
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

    fn reload_config_if_changed(&mut self) {
        let m = mtime(&paths::config_file());
        if m != self.config_mtime {
            self.config_mtime = m;
            let new = Config::load();
            let recheck = new.model_tier != self.cfg.model_tier
                || new.backend != self.cfg.backend
                || new.bing_market != self.cfg.bing_market
                || new.source != self.cfg.source
                || new.custom_source != self.cfg.custom_source
                || new.removed != self.cfg.removed
                || new.run_mode != self.cfg.run_mode
                || new.run_at != self.cfg.run_at
                || (self.cfg.ai_paused && !new.ai_paused);
            let pause_now = new.ai_paused && !self.cfg.ai_paused;
            let model_changed = new.model_tier != self.cfg.model_tier;
            // A new picture source shouldn't wait for the old picture's set to finish.
            let source_changed = new.source != self.cfg.source || new.custom_source != self.cfg.custom_source;
            let fit_changed = new.fit != self.cfg.fit;
            let lock_turned_on = (new.lock_screen && !self.cfg.lock_screen) || new.lock_screen_only != self.cfg.lock_screen_only;
            let desktop_back = self.cfg.lock_screen_only && !new.lock_screen_only;
            winsys::set_run_at_startup(new.run_at_startup);
            self.cfg = new;
            if fit_changed || desktop_back {
                self.last_wallpaper = None;
            }
            if lock_turned_on {
                self.last_lock_screen = None;
                self.last_wallpaper = None;
            }
            self.next_wallpaper_check = Instant::now();
            if pause_now || ((model_changed || source_changed) && self.busy()) {
                self.restart_after_stop = !pause_now;
                // Stop the running job; it restarts with the new model or picture source.
                engine::kill_running();
            }
            if recheck {
                self.next_bing_check = Instant::now();
            }
            log::info!("Settings changed; reloaded");
        }
    }

    fn handle_commands(&mut self) {
        let file = paths::command_file();
        let Ok(text) = std::fs::read_to_string(&file) else { return };
        let _ = std::fs::remove_file(&file);
        // Arrow keys in the window can queue many picks; only the last hold/live matters.
        let lines: Vec<&str> = text.lines().collect();
        let last_pick = lines.iter().rposition(|l| {
            let l = l.trim();
            l == "live" || l.starts_with("hold ")
        });
        for (i, line) in lines.iter().enumerate() {
            let line = line.trim();
            if (line == "live" || line.starts_with("hold ")) && Some(i) != last_pick {
                continue;
            }
            let (cmd, arg) = line.split_once(' ').map(|(c, a)| (c, a.trim())).unwrap_or((line, ""));
            match cmd {
                "" => {}
                "regenerate" => {
                    if self.busy() {
                        engine::kill_running();
                        if let Some(w) = self.worker.take() {
                            let _ = w.join();
                        }
                    }
                    self.start_update(true)
                }
                "refresh" => self.start_update(false),
                // Remake today's set with one model only (Settings, the model's remake button).
                "regenerate-tier" => {
                    let tier = engine::tier(arg).key;
                    if let Some(day) = bing::local_days().into_iter().next() {
                        let _ = std::fs::remove_dir_all(pipeline::set_dir(&day, tier));
                        self.start_remake(day, Some(tier), None, format!("Remaking today's set with {}", engine::tier(tier).label));
                    }
                }
                // Remake one time of day of one day, with the shown model ("<key> <day folder>").
                "regenerate-phase" => {
                    let (key, folder) = arg.split_once(' ').unwrap_or((arg, ""));
                    let day = bing::local_days().into_iter().find(|d| d.display().to_string() == folder.trim());
                    if let (Some(phase), Some(day)) = (phases::by_key(key), day) {
                        let tier = pipeline::shown_tier(&self.cfg);
                        for name in [phases::file_name(phase.key), pipeline::thumb_name(phase.key)] {
                            let _ = std::fs::remove_file(pipeline::set_dir(&day, tier).join(name));
                        }
                        self.start_remake(day, None, Some(phase.key), format!("Remaking {}", phase.label));
                    }
                }
                "check" => self.check_now(),
                "hold" => {
                    let p = PathBuf::from(arg);
                    if p.exists() {
                        self.held = Some(p);
                        self.apply_wallpaper();
                    }
                }
                "live" => {
                    self.held = None;
                    self.apply_wallpaper();
                }
                "install" => self.start_install(arg),
                // "quit <version>" comes from a copy that just installed <version>: every older
                // copy closes, but the new one (which may already be running) stays.
                "quit" => {
                    if arg.is_empty() || arg != env!("CARGO_PKG_VERSION") {
                        log::info!("Closing for an update to {arg}");
                        self.quit_requested = true;
                    }
                }
                "cancel-install" => engine::INSTALL_CANCEL.store(true, std::sync::atomic::Ordering::SeqCst),
                "uninstall" => {
                    let t = engine::tier(arg);
                    if self.installing() && self.status.lock().unwrap().install_tier == t.key {
                        engine::INSTALL_CANCEL.store(true, std::sync::atomic::Ordering::SeqCst);
                    } else {
                        engine::uninstall(t);
                    }
                }
                other => log::warn!("Unknown command {other:?}"),
            }
        }
    }

    fn installing(&self) -> bool {
        self.installer.as_ref().is_some_and(|w| !w.is_finished())
    }

    /// Download a model tier from Settings, with progress for its row.
    fn start_install(&mut self, key: &str) {
        if self.installing() {
            return;
        }
        let tier = engine::tier(key);
        if tier.kontext.is_none() {
            return;
        }
        engine::INSTALL_CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
        let shared = self.status.clone();
        let cfg = self.cfg.clone();
        status::update(&shared, |s| {
            s.install_tier = tier.key.into();
            s.install_progress = 0.0;
            s.install_text = "Starting download".into();
            s.install_error.clear();
        });
        self.installer = Some(std::thread::spawn(move || {
            let hw = hardware::detect();
            let (_, backend) = pipeline::resolve(&cfg, &hw);
            let total = engine::download_gb(tier) as f64 * 1e9;
            let mut done_before = 0f64;
            let mut last_total: Option<u64> = None;
            let mut last_done = 0u64;
            let started = Instant::now();
            let mut prog = |_what: &str, d: u64, t: Option<u64>| {
                if t != last_total || d < last_done {
                    done_before += last_done as f64;
                    last_total = t;
                }
                last_done = d;
                let got = done_before + d as f64;
                let frac = (got / total.max(1.0)).clamp(0.0, 0.99) as f32;
                let secs = started.elapsed().as_secs_f64();
                let rate = if secs > 2.0 { got / secs } else { 0.0 };
                let left = if rate > 0.0 { ((total - got).max(0.0) / rate / 60.0).ceil() as u32 } else { 0 };
                let eta = if left > 0 { format!(" · about {left} min left") } else { String::new() };
                status::update(&shared, |s| {
                    s.install_progress = frac;
                    s.install_text = format!("Downloading · {:.1} of {:.0} GB · {}%{eta}", got / 1e9, total / 1e9, (frac * 100.0).round());
                });
            };
            let cancel = &engine::INSTALL_CANCEL;
            let result = engine::ensure_engine(backend, &mut prog, cancel)
                .or_else(|e| if cfg!(windows) { Err(e) } else { Ok(PathBuf::new()) })
                .and_then(|_| engine::ensure_models(tier, &mut prog, cancel));
            status::update(&shared, |s| {
                s.install_tier.clear();
                s.install_progress = 0.0;
                s.install_text.clear();
                match &result {
                    Ok(_) => log::info!("Installed {}", tier.key),
                    Err(e) if format!("{e:#}").contains("cancelled") => log::info!("Install of {} cancelled", tier.key),
                    Err(e) => s.install_error = format!("{}: {e:#}", tier.label),
                }
            });
        }));
    }

    /// Call about once a second.
    pub fn tick(&mut self) {
        self.reload_config_if_changed();
        self.handle_commands();
        if self.quit_requested {
            return;
        }
        let now = Instant::now();

        // Collect a finished worker.
        if let Some(w) = &self.worker {
            if w.is_finished() {
                let ok = self.worker.take().unwrap().join().unwrap_or(false);
                self.next_bing_check = now + if ok { BING_CHECK_EVERY } else { RETRY_AFTER_ERROR };
                if std::mem::take(&mut self.restart_after_stop) {
                    self.next_bing_check = now; // stopped for a new model or source: go again now
                }
                self.next_wallpaper_check = now;
                if let Some(before) = self.check_pending.take() {
                    let after = bing::local_days().into_iter().next();
                    let text = if !ok && after == before {
                        let err = self.status.lock().unwrap().last_error.clone();
                        if err.is_empty() { "Couldn't check right now".to_string() } else { err }
                    } else if after != before {
                        "Got a new picture".to_string()
                    } else {
                        "No new picture yet".to_string()
                    };
                    let at = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                    status::update(&self.status, |s| {
                        s.check_result = text;
                        s.check_at = at;
                    });
                }
            }
        }

        if self.cfg.setup_done && now >= self.next_bing_check && !self.busy() && self.run_time_reached() {
            self.next_bing_check = now + BING_CHECK_EVERY;
            self.check_bing();
        }
        // Unplugged with "only while plugged in" on: stop and wait for the charger.
        if self.busy() && self.cfg.plugged_in_only && now >= self.next_wallpaper_check && winsys::on_battery() {
            log::info!("On battery; pausing the AI until the charger is back");
            engine::kill_running();
            self.next_bing_check = now + Duration::from_secs(60);
        }

        if now >= self.next_wallpaper_check {
            self.next_wallpaper_check = now + WALLPAPER_CHECK_EVERY;
            self.apply_wallpaper();
        }
        self.auto_update(now);
    }

    /// About twice a day: look for a new version on GitHub and download it. It's installed (and
    /// the app restarts into it) once nothing is being made and the window is closed; until then
    /// Settings says it's waiting.
    fn auto_update(&mut self, now: Instant) {
        if let Some(u) = &self.updater {
            if !u.is_finished() {
                return;
            }
            if let Some((version, staged)) = self.updater.take().and_then(|u| u.join().ok().flatten()) {
                status::update(&self.status, |s| s.update_ready = version.clone());
                self.ready_update = Some((version, staged));
            }
        }
        if let Some((version, staged)) = &self.ready_update {
            if self.busy() || self.installing() || winsys::window_open() {
                return;
            }
            let (version, staged) = (version.clone(), staged.clone());
            self.ready_update = None;
            status::update(&self.status, |s| s.update_ready.clear());
            if !staged.exists() {
                return; // already installed by the window, or cleaned up
            }
            let Ok(exe) = std::env::current_exe() else { return };
            log::info!("Installing update {version}");
            match update::install(&staged) {
                Ok(installed) => match update::relaunch(&exe, false) {
                    Ok(()) => {
                        log::info!("Updated to {version}; restarting");
                        self.quit_requested = true;
                    }
                    Err(e) => {
                        log::warn!("The new version {version} couldn't be started ({e}); keeping this one");
                        update::rollback(&installed);
                    }
                },
                Err(e) => log::warn!("Update {version} couldn't be installed: {e:#}"),
            }
            return;
        }
        if !self.cfg.auto_update || now < self.next_update_check {
            return;
        }
        self.next_update_check = now + UPDATE_CHECK_EVERY;
        self.updater = Some(std::thread::spawn(|| {
            let rel = match update::check() {
                Ok(Some(r)) => r,
                Ok(None) => return None,
                Err(e) => {
                    log::info!("Update check failed: {e:#}");
                    return None;
                }
            };
            log::info!("Downloading update {}", rel.version);
            let cancel = std::sync::atomic::AtomicBool::new(false);
            match update::download(&rel, |_, _| {}, &cancel) {
                Ok(dir) => Some((rel.version, dir)),
                Err(e) => {
                    log::warn!("Update download failed: {e:#}");
                    None
                }
            }
        }));
    }

    /// Remake part of a day's set in the background, stopping whatever is being made first (that
    /// job starts again afterwards).
    fn start_remake(&mut self, day: PathBuf, tier: Option<&'static str>, only: Option<&'static str>, what: String) {
        if self.busy() {
            engine::kill_running();
            if let Some(w) = self.worker.take() {
                let _ = w.join();
            }
            self.restart_after_stop = true;
        }
        let cfg = Config { ai_paused: false, ..self.cfg.clone() };
        let shared = self.status.clone();
        log::info!("{what}");
        self.worker = Some(std::thread::spawn(move || {
            engine::CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
            status::update(&shared, |s| {
                s.busy = true;
                s.activity = what;
            });
            let r = pipeline::process_day_as(&cfg, &day, &shared, tier, Some(pipeline::fresh_seed()), only);
            status::update(&shared, |s| {
                s.busy = false;
                s.making.clear();
                s.making_tier.clear();
                s.progress = None;
                s.eta_minutes = None;
                s.activity = match &r {
                    Ok(()) => "All wallpapers ready for today".into(),
                    Err(e) if format!("{e:#}").contains("cancelled") => "Stopped".into(),
                    Err(e) => {
                        s.last_error = format!("{e:#}");
                        "Couldn't remake it".into()
                    }
                };
            });
            r.is_ok()
        }));
        self.next_wallpaper_check = Instant::now() + Duration::from_secs(3);
    }

    /// "Check for new picture": look for today's picture now. With the AI running that's the
    /// normal daily job; while it's paused (or waiting for the charger) only the download runs.
    fn check_now(&mut self) {
        if self.busy() {
            return;
        }
        let before = bing::local_days().into_iter().next();
        if self.blocked().is_none() {
            self.start_update(false);
        } else {
            let cfg = self.cfg.clone();
            let shared = self.status.clone();
            self.worker = Some(std::thread::spawn(move || {
                status::update(&shared, |s| {
                    s.busy = true;
                    s.activity = format!("Checking {} for today's picture", sources::label(&cfg.source));
                });
                let ok = match sources::fetch_today(&cfg) {
                    Ok(_) => true,
                    Err(e) => {
                        log::warn!("Check for a new picture failed: {e:#}");
                        status::update(&shared, |s| s.last_error = format!("{e:#}"));
                        false
                    }
                };
                status::update(&shared, |s| {
                    s.busy = false;
                    s.activity = if cfg.ai_paused { "Paused".into() } else { "Waiting for the charger".into() };
                });
                ok
            }));
        }
        if self.worker.is_some() {
            self.check_pending = Some(before);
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
        let held = self.held.clone();
        status::update(&self.status, |s| s.held = held.as_ref().map(|p| p.display().to_string()).unwrap_or_default());
        if self.cfg.paused && held.is_none() {
            return;
        }
        let Some(img) = held.or_else(|| pipeline::image_for_phase(phase, pipeline::shown_tier(&self.cfg))) else { return };
        let stamp = (img.clone(), mtime(&img));
        if self.last_wallpaper.as_ref() == Some(&stamp) {
            return;
        }
        if self.cfg.lock_screen_only {
            // Leave the desktop alone; only the lock screen follows the day.
            self.last_wallpaper = Some(stamp);
            if self.last_lock_screen.as_ref() != Some(&img) {
                log::info!("Lock screen only -> {} ({label})", img.display());
                status::update(&self.status, |s| s.wallpaper = img.display().to_string());
                self.last_lock_screen = Some(img.clone());
                std::thread::spawn(move || winsys::set_lock_screen(&img));
            }
            return;
        }
        if winsys::set_wallpaper(&img, &self.cfg.fit) || !cfg!(windows) {
            log::info!("Wallpaper -> {} ({label})", img.display());
            status::update(&self.status, |s| s.wallpaper = img.display().to_string());
            self.last_wallpaper = Some(stamp);
            if self.cfg.lock_screen && self.last_lock_screen.as_ref() != Some(&img) {
                self.last_lock_screen = Some(img.clone());
                std::thread::spawn(move || winsys::set_lock_screen(&img));
            }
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

/// Open the main window (a separate process, so the background app stays small).
pub fn open_settings() {
    if let Ok(exe) = std::env::current_exe() {
        if let Ok(mut child) = std::process::Command::new(exe).arg("--settings").spawn() {
            // Wait for it in the background so it doesn't linger as a zombie on Linux/macOS.
            std::thread::spawn(move || child.wait());
        }
    }
}

/// Send a request to the background app (used by the window process).
pub fn send_command(cmd: &str) {
    use std::io::Write;
    paths::ensure_dirs();
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(paths::command_file()) {
        let _ = writeln!(f, "{cmd}");
    }
}
