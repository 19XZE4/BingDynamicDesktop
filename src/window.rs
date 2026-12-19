//! The app's window: the overview (today's wallpaper and the timeline) and the Settings page.
//!
//! The window is a web view (Tauri: WebView2 on Windows, WKWebView on macOS, WebKitGTK on
//! Linux) showing the HTML/CSS in `ui/`, which is built into the exe. This Rust side only hands
//! the page data and carries out what it asks for. It runs as its own process (`--settings`) so
//! the background app stays tiny; the two talk through config.json, status.json and command.txt.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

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
use crate::{engine, geocode, paths, pipeline, solar, sources, winsys};

static HW: OnceLock<Hardware> = OnceLock::new();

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

#[tauri::command]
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
        cfg,
    }
}

#[tauri::command]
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

#[tauri::command]
fn open_folder(path: String) {
    let p = if path.is_empty() { paths::images_dir() } else { PathBuf::from(path) };
    winsys::open_folder(&p);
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
    std::thread::spawn(|| {
        let _ = HW.set(hardware::detect());
    });
    tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol("img", |_ctx, request, responder| {
            let uri = request.uri().clone();
            std::thread::spawn(move || responder.respond(serve_image(&uri)));
        })
        .invoke_handler(tauri::generate_handler![snapshot, save_config, command, lookup_zip, pick_folder, test_source, open_folder])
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
