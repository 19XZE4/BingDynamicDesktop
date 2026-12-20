// No console window on Windows; it's a tray app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! Bing Dynamic Desktop: downloads Bing's image of the day, makes a version of it for each of
//! 11 times of day with a local AI model, and switches the wallpaper as the sun moves.
//!
//! Usage:
//!   bing-dynamic-desktop               start in the tray (or open settings if already running)
//!   bing-dynamic-desktop --background  start in the tray; do nothing if already running
//!   bing-dynamic-desktop --settings    open the window (overview and settings)
//!   bing-dynamic-desktop --once        run today's download + generation, then exit
//!   bing-dynamic-desktop --schedule    print today's schedule, then exit
//!   bing-dynamic-desktop --version     print the version, then exit

mod bing;
mod classify;
mod config;
mod daemon;
#[cfg(target_os = "linux")]
mod desktop_linux;
#[cfg(target_os = "macos")]
mod desktop_macos;
mod engine;
mod geocode;
mod grade;
mod hardware;
mod net;
mod paths;
mod phases;
mod pipeline;
mod solar;
mod sources;
mod status;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod sun_icon;
#[cfg(windows)]
mod tray;
#[cfg(target_os = "linux")]
mod tray_linux;
#[cfg(target_os = "macos")]
mod tray_macos;
mod update;
mod window;
mod winsys;

use simplelog::{ConfigBuilder, LevelFilter, WriteLogger};

fn init_logging(name: &str) {
    paths::ensure_dirs();
    let file = paths::data_dir().join(name);
    // Keep the log from growing forever.
    if std::fs::metadata(&file).map(|m| m.len() > 5_000_000).unwrap_or(false) {
        let _ = std::fs::rename(&file, file.with_extension("old.log"));
    }
    if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
        let cfg = ConfigBuilder::new().set_time_offset_to_local().unwrap_or_else(|b| b).build();
        let _ = WriteLogger::init(LevelFilter::Info, cfg, f);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);

    if has("--version") {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return;
    }
    // Troubleshooting: set a picture as the wallpaper (and lock screen) with this desktop's
    // method, and say whether it worked: --set-wallpaper <picture> [fill|fit|stretch|centre|span]
    if has("--set-wallpaper") {
        let args: Vec<String> = std::env::args().collect();
        let i = args.iter().position(|a| a == "--set-wallpaper").unwrap();
        let Some(pic) = args.get(i + 1) else {
            eprintln!("usage: --set-wallpaper <picture> [fill|fit|stretch|centre|span]");
            std::process::exit(2);
        };
        let fit = args.get(i + 2).map(String::as_str).unwrap_or("fill");
        let _ = simplelog::SimpleLogger::init(LevelFilter::Info, simplelog::Config::default());
        let ok = winsys::set_wallpaper(std::path::Path::new(pic), fit);
        winsys::set_lock_screen(std::path::Path::new(pic));
        println!("{}", if ok { "Wallpaper set" } else { "Couldn't set the wallpaper on this desktop" });
        std::process::exit(if ok { 0 } else { 1 });
    }
    // Packaging helper (macOS .app icon): --write-icon <png> <size>
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if has("--write-icon") {
        let args: Vec<String> = std::env::args().collect();
        let i = args.iter().position(|a| a == "--write-icon").unwrap();
        let (Some(path), Some(size)) = (args.get(i + 1), args.get(i + 2).and_then(|s| s.parse::<u32>().ok())) else {
            eprintln!("usage: --write-icon <png> <size>");
            std::process::exit(2);
        };
        let img = image::RgbaImage::from_raw(size, size, sun_icon::sun_rgba(size)).unwrap();
        if let Err(e) = img.save(path) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }

    if has("--settings") {
        init_logging("settings.log");
        let got = if has("--wait-instance") {
            winsys::acquire_waiting(winsys::acquire_window_instance, 20)
        } else {
            winsys::acquire_window_instance()
        };
        if !got {
            winsys::focus_existing_window();
            return;
        }
        // A crash while the window starts up can leave the process hanging (and holding the
        // window's single-instance lock): log it and exit instead.
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            log::error!("Window crashed: {info}");
            if std::thread::current().name() == Some("main") {
                std::process::exit(1);
            }
            default_hook(info);
        }));
        if let Err(e) = window::run() {
            log::error!("Window failed: {e}");
        }
        return;
    }
    if has("--schedule") {
        // Today's timeline as the wallpaper follows it (custom times and removals included).
        let cfg = config::Config::load();
        let b = solar::bounds(&cfg, chrono::Utc::now());
        let hm = |m: u32| format!("{:02}:{:02}", m / 60, m % 60);
        if b[0] > 0 {
            println!("00:00  {}", phases::PHASES[0].key);
        }
        for k in 0..10 {
            if b[k + 1] > b[k] {
                println!("{}  {}", hm(b[k]), phases::PHASES[k + 1].key);
            }
        }
        if b[10] < 1440 {
            println!("{}  {}", hm(b[10]), phases::PHASES[0].key);
        }
        return;
    }
    init_logging("app.log");
    if let Some(i) = args.iter().position(|a| a == "--process-folder") {
        // Testing aid: make the variants for an existing folder holding original.jpg.
        let folder = std::path::PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
        let cfg = config::Config::load();
        if let Err(e) = pipeline::process_day(&cfg, &folder, &status::new_shared()) {
            eprintln!("{e:#}");
            std::process::exit(1);
        }
        return;
    }
    if has("--once") {
        let cfg = config::Config::load();
        let shared = status::new_shared();
        if let Err(e) = pipeline::run_daily(&cfg, &shared, has("--force")) {
            eprintln!("{e:#}");
            std::process::exit(1);
        }
        return;
    }

    let got = if has("--wait-instance") {
        winsys::acquire_waiting(winsys::acquire_single_instance, 30)
    } else {
        winsys::acquire_single_instance()
    };
    if !got {
        if !has("--background") {
            daemon::open_settings();
        }
        return;
    }
    log::info!("Starting Bing Dynamic Desktop {}", env!("CARGO_PKG_VERSION"));
    update::cleanup();
    #[cfg(target_os = "linux")]
    if std::env::var_os("BDD_HOME").is_none() {
        desktop_linux::install_menu_entry();
    }
    let d = daemon::Daemon::new();
    #[cfg(windows)]
    tray::run(d);
    #[cfg(target_os = "linux")]
    tray_linux::run(d);
    #[cfg(target_os = "macos")]
    tray_macos::run(d, !has("--background"));
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        // No tray icon here yet: just keep ticking.
        let mut d = d;
        loop {
            d.tick();
            if d.quit_requested {
                engine::kill_running();
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
}
