//! The app's window: the overview (today's wallpaper and the timeline) and the Settings page.
//!
//! The window is a web view (Tauri: WebView2 on Windows, WKWebView on macOS, WebKitGTK on
//! Linux) showing the HTML/CSS in `ui/`, which is built into the exe. This Rust side only hands
//! the page data and carries out what it asks for. It runs as its own process (`--settings`) so
//! the background app stays tiny; the two talk through config.json, status.json and command.txt.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use chrono::{Local, Timelike, Utc};
use serde::Serialize;
use tauri::http::{header, Response, StatusCode};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

use crate::bing;
use crate::config::Config;
use crate::daemon::send_command;
use crate::hardware::{self, Hardware};
use crate::phases::{self, PHASES};
use crate::status::{self, Status};
use crate::{engine, geocode, paths, pipeline, solar, sources, update, winsys};

static HW: OnceLock<Hardware> = OnceLock::new();

/// Where "Check for updates" has got to (shown in Settings).
#[derive(Clone, Default, Serialize)]
struct UpdateState {
    /// "" | checking | current | downloading | installing | restarting | error
    stage: String,
    version: String,
    url: String,
    progress: f32,
    text: String,
}
static UPDATE: Mutex<UpdateState> = Mutex::new(UpdateState {
    stage: String::new(),
    version: String::new(),
    url: String::new(),
    progress: 0.0,
    text: String::new(),
});
static UPDATE_CANCEL: AtomicBool = AtomicBool::new(false);

fn set_update(f: impl FnOnce(&mut UpdateState)) {
    f(&mut UPDATE.lock().unwrap());
}

#[derive(Serialize)]
struct Day {
    folder: String,
    date: String,
    title: String,
    source: String,
    /// Per time of day: the picture to show for it on this day.
    images: Vec<String>,
    /// Per time of day: the AI (or final colour) version exists.
    made: Vec<bool>,
    /// Per time of day: the picture's file time, so the page reloads a remade picture.
    versions: Vec<u64>,
}

#[derive(Serialize)]
struct TierRow {
    key: &'static str,
    label: &'static str,
    gb: f32,
    installed: bool,
}

#[derive(Serialize)]
struct HwInfo {
    name: Option<String>,
    vram: Option<f32>,
    recommended: &'static str,
}

#[derive(Serialize)]
struct Snapshot {
    version: &'static str,
    now_min: f32,
    cfg: Config,
    status: Status,
    bounds: [u32; 11],
    sun: [u32; 11],
    sun_raw: [u32; 11],
    days: Vec<Day>,
    images_dir: String,
    tiers: Vec<TierRow>,
    hw: Option<HwInfo>,
    os: &'static str,
    update: UpdateState,
}

fn day_entry(folder: &Path) -> Day {
    let info = bing::read_info(folder);
    let images: Vec<PathBuf> = PHASES.iter().map(|p| pipeline::image_for_day(folder, p.key)).collect();
    Day {
        folder: folder.display().to_string(),
        date: info.as_ref().map(|i| i.date.clone()).unwrap_or_else(|| {
            folder.file_name().map(|n| n.to_string_lossy().replace('-', "")).unwrap_or_default()
        }),
        title: info.as_ref().map(bing::short_title).unwrap_or_default(),
        source: info.as_ref().map(|i| i.source.clone()).unwrap_or_default(),
        images: images.iter().map(|p| p.display().to_string()).collect(),
        versions: images
            .iter()
            .map(|p| {
                std::fs::metadata(p)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0)
            })
            .collect(),
        made: PHASES.iter().map(|p| folder.join(phases::file_name(p.key)).exists()).collect(),
    }
}

// async: runs off the main thread, so reading files never stalls the window.
#[tauri::command(async)]
fn snapshot() -> Snapshot {
    let cfg = Config::load();
    let now = Utc::now();
    let local = now.with_timezone(&Local);
    Snapshot {
        version: env!("CARGO_PKG_VERSION"),
        now_min: (local.hour() * 60 + local.minute()) as f32 + local.second() as f32 / 60.0,
        status: status::read_file(),
        bounds: solar::bounds(&cfg, now),
        sun: solar::sun_bounds_with_removed(&cfg, now),
        sun_raw: solar::sun_bounds(&cfg, now),
        days: bing::local_days().iter().map(|d| day_entry(d)).collect(),
        images_dir: paths::images_dir().display().to_string(),
        tiers: engine::TIERS
            .iter()
            .map(|t| TierRow { key: t.key, label: t.label, gb: engine::download_gb(t), installed: engine::tier_installed(t) })
            .collect(),
        hw: HW.get().map(|h| HwInfo { name: h.gpu_name.clone(), vram: h.vram_gb, recommended: hardware::recommend_tier(h) }),
        os: std::env::consts::OS,
        update: UPDATE.lock().unwrap().clone(),
        cfg,
    }
}

#[tauri::command(async)]
fn save_config(cfg: Config) -> Result<(), String> {
    let old = Config::load();
    cfg.save().map_err(|e| format!("{e:#}"))?;
    if old.run_at_startup != cfg.run_at_startup {
        winsys::set_run_at_startup(cfg.run_at_startup);
    }
    Ok(())
}

#[tauri::command]
fn command(cmd: String) {
    // One command per line in command.txt, so a line break can't smuggle in a second one.
    if cmd.contains(['\r', '\n']) {
        return;
    }
    send_command(&cmd);
}

#[derive(Serialize)]
struct PlaceOut {
    latitude: f64,
    longitude: f64,
    name: String,
}

#[tauri::command]
async fn lookup_zip(zip: String, country: String) -> Result<PlaceOut, String> {
    tauri::async_runtime::spawn_blocking(move || geocode::lookup(zip.trim(), &country))
        .await
        .map_err(|e| e.to_string())?
        .map(|p| PlaceOut { latitude: p.latitude, longitude: p.longitude, name: p.name })
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn pick_folder(start: String) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || winsys::pick_folder(&start)).await.ok().flatten()
}

#[tauri::command]
async fn test_source() -> String {
    tauri::async_runtime::spawn_blocking(|| match sources::test(&Config::load(), "custom") {
        Ok(m) => m,
        Err(e) => format!("Didn't work: {e:#}"),
    })
    .await
    .unwrap_or_default()
}

/// Check GitHub for a newer version; if there is one, download it, swap it in and restart
/// into it (the background app too). Progress shows up in the snapshot's `update`.
#[tauri::command]
fn update_start(app: tauri::AppHandle) {
    {
        let mut u = UPDATE.lock().unwrap();
        if matches!(u.stage.as_str(), "checking" | "downloading" | "installing" | "restarting") {
            return;
        }
        *u = UpdateState { stage: "checking".into(), ..Default::default() };
    }
    UPDATE_CANCEL.store(false, Ordering::SeqCst);
    std::thread::spawn(move || {
        let fail = |text: String| set_update(|u| { u.stage = "error".into(); u.text = text; });
        let rel = match update::check() {
            Ok(Some(r)) => r,
            Ok(None) => return set_update(|u| u.stage = "current".into()),
            Err(e) => return fail(format!("Couldn't reach GitHub ({})", first_line(&e))),
        };
        set_update(|u| {
            u.stage = "downloading".into();
            u.version = rel.version.clone();
            u.url = rel.url.clone();
        });
        let staged = match update::download(
            &rel,
            |done, total| {
                let t = total.unwrap_or(rel.size).max(1);
                set_update(|u| {
                    u.progress = done as f32 / t as f32;
                    u.text = format!("{:.1} of {:.1} MB", done as f32 / 1_048_576.0, t as f32 / 1_048_576.0);
                });
            },
            &UPDATE_CANCEL,
        ) {
            Ok(d) => d,
            Err(_) if UPDATE_CANCEL.load(Ordering::SeqCst) => return set_update(|u| *u = UpdateState::default()),
            Err(e) => return fail(format!("Download failed ({})", first_line(&e))),
        };
        set_update(|u| { u.stage = "installing".into(); u.progress = 1.0; });
        // The program's path from before the swap (afterwards Linux reports the moved-aside copy).
        let Ok(exe) = std::env::current_exe() else { return fail("Couldn't find the program file".into()) };
        let installed = match update::install(&staged) {
            Ok(i) => i,
            Err(e) => return fail(format!("Couldn't install it ({})", first_line(&e))),
        };
        // Start the new copies first (they wait for these to close), then ask the old
        // background app to close. If the new one can't start, put the old files back.
        if let Err(e) = update::relaunch(&exe, true) {
            update::rollback(&installed);
            return fail(format!("The new version wouldn't start ({e}); kept this one"));
        }
        log::info!("Updated to {}; restarting", rel.version);
        set_update(|u| u.stage = "restarting".into());
        send_command(&format!("quit {}", rel.version));
        std::thread::sleep(std::time::Duration::from_millis(700));
        app.exit(0);
    });
}

#[tauri::command]
fn update_cancel() {
    UPDATE_CANCEL.store(true, Ordering::SeqCst);
}

fn first_line(e: &anyhow::Error) -> String {
    format!("{e:#}").lines().next().unwrap_or("").chars().take(120).collect()
}

#[tauri::command]
fn open_url(url: String) {
    // Only GitHub pages of this app (the release notes link).
    if !url.starts_with(&format!("https://github.com/{}/", update::REPO)) {
        return;
    }
    winsys::open_url(&url);
}

/// Opens the saved wallpapers folder (whatever the page passes: it can't open anything else).
#[tauri::command]
fn open_folder(path: String) {
    let _ = path;
    winsys::open_folder(&paths::images_dir());
}

/// Serves wallpapers to the page: `img://localhost/<percent-encoded path>[?w=360]`.
/// Only files inside the images folder are served.
fn serve_image(uri: &tauri::http::Uri) -> Response<Vec<u8>> {
    let not_found = || Response::builder().status(StatusCode::NOT_FOUND).body(Vec::new()).unwrap();
    let raw = uri.path().trim_start_matches('/');
    let decoded = percent_encoding::percent_decode_str(raw).decode_utf8_lossy().to_string();
    let path = PathBuf::from(&decoded);
    let (Ok(real), Ok(root)) = (path.canonicalize(), paths::images_dir().canonicalize()) else { return not_found() };
    if !real.starts_with(&root) {
        return not_found();
    }
    let small = uri.query().unwrap_or("").contains("w=");
    let mut file = real.clone();
    if small {
        // The pipeline keeps a small copy of each made picture; use it for the past-week strip.
        if let Some(name) = real.file_name().map(|n| n.to_string_lossy().to_string()) {
            let thumb = real.with_file_name(format!("thumb_{name}"));
            if thumb.exists() {
                file = thumb;
            }
        }
    }
    let bytes = if small && file == real {
        match image::open(&real) {
            Ok(img) => {
                let img = img.thumbnail(480, 480).to_rgb8();
                let mut out = Vec::new();
                let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85);
                if img.write_with_encoder(enc).is_err() {
                    return not_found();
                }
                out
            }
            Err(_) => return not_found(),
        }
    } else {
        match std::fs::read(&file) {
            Ok(b) => b,
            Err(_) => return not_found(),
        }
    };
    let mime = if file.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) { "image/png" } else { "image/jpeg" };
    Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "max-age=86400")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(bytes)
        .unwrap()
}

pub fn run() -> anyhow::Result<()> {
    let mut cfg = Config::load();
    if !cfg.setup_done {
        cfg.setup_done = true;
        let _ = cfg.save();
    }
    // WebKitGTK's DMA-BUF renderer draws blank text or windows on some Linux GPU drivers.
    #[cfg(target_os = "linux")]
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
    // Windows needs Microsoft's WebView2 runtime to draw the window (built into Windows 11 and
    // most Windows 10 PCs). Without it Tauri would crash, so explain instead.
    #[cfg(windows)]
    if tauri::webview_version().is_err() {
        missing_webview2();
        anyhow::bail!("the Microsoft Edge WebView2 Runtime isn't installed");
    }
    std::thread::spawn(|| {
        let _ = HW.set(hardware::detect());
    });
    tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol("img", |_ctx, request, responder| {
            let uri = request.uri().clone();
            std::thread::spawn(move || responder.respond(serve_image(&uri)));
        })
        .invoke_handler(tauri::generate_handler![snapshot, save_config, command, lookup_zip, pick_folder, test_source, open_folder, update_start, update_cancel, open_url])
        .setup(|app| {
            let win = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Bing Dynamic Desktop")
                .inner_size(1280.0, 800.0)
                .min_inner_size(960.0, 640.0)
                .decorations(false)
                .background_color(tauri::window::Color(11, 13, 18, 255))
                // Keep the web view's cache with the app's other data (the app is portable).
                .data_directory(paths::data_dir().join("webview"))
                .resizable(true)
                .center()
                .visible(true);
            // Windows 10/11 draws a thin border, rounded corners and a shadow round frameless
            // windows when asked to.
            #[cfg(any(windows, target_os = "macos"))]
            let win = win.shadow(true);
            let w = win.build()?;
            let _ = w.set_focus();
            let _ = app.get_webview_window("main");
            Ok(())
        })
        .run(tauri::generate_context!())
        .map_err(|e| anyhow::anyhow!("{e}"))
}

#[cfg(windows)]
fn missing_webview2() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONINFORMATION, MB_YESNO};
    let wide = |t: &str| t.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let text = wide(
        "Bing Dynamic Desktop needs the Microsoft Edge WebView2 Runtime to show its window.\n\n\
         The wallpapers keep changing in the background without it.\n\n\
         Open Microsoft's download page now?",
    );
    let title = wide("Bing Dynamic Desktop");
    let answer = unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_YESNO | MB_ICONINFORMATION) };
    if answer == IDYES {
        winsys::open_url("https://developer.microsoft.com/microsoft-edge/webview2/");
    }
}
