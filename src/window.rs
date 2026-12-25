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
use crate::phases::PHASES;
use crate::status::{self, Status};
use crate::{engine, geocode, paths, pipeline, solar, sources, update, winsys};

static HW: OnceLock<Hardware> = OnceLock::new();

/// Whether the web view can draw with the GPU here (worked out once, before it starts). Without
/// one the page swaps its blurred glass for plain see-through panels (see `lowfx` in ui/).
static GPU: OnceLock<bool> = OnceLock::new();

/// Linux: pick WebKitGTK's renderer before the web view starts, and say whether there's a GPU.
///
/// WebKitGTK draws through DMA-BUF buffers shared with the GPU, which is fast but draws blank or
/// garbled windows with NVIDIA's own driver (above all on Wayland) and can't work without a GPU
/// render node at all (a VM, Xvfb). Only then is it switched off; a value the user set wins.
#[cfg(target_os = "linux")]
fn linux_render_setup() -> bool {
    let nvidia = Path::new("/proc/driver/nvidia").exists()
        || std::fs::read_to_string("/proc/modules")
            .map(|m| m.lines().any(|l| l.split_whitespace().next() == Some("nvidia")))
            .unwrap_or(false);
    let render_node = std::fs::read_dir("/dev/dri")
        .map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with("renderD")))
        .unwrap_or(false);
    let forced_software = std::env::var("LIBGL_ALWAYS_SOFTWARE").is_ok_and(|v| !v.is_empty() && v != "0");
    // NVIDIA's driver draws through GLX even without a render node (nvidia-drm not loaded).
    let gpu = (render_node || nvidia) && !forced_software;
    if (nvidia || !gpu) && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
    log::info!(
        "Window drawing: {} (NVIDIA driver: {nvidia}, DMA-BUF renderer {})",
        if gpu { "GPU" } else { "no GPU found, software" },
        if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_some_and(|v| v != "0") { "off" } else { "on" },
    );
    gpu
}

/// What the page should do about heavy effects: `BDD_EFFECTS=low|full` overrides the automatic
/// choice (handy for testing, or a slow PC the check doesn't catch).
fn effects_override() -> &'static str {
    match std::env::var("BDD_EFFECTS").unwrap_or_default().to_ascii_lowercase().as_str() {
        "low" => "low",
        "full" => "full",
        _ => "auto",
    }
}

/// The page's look: "mac" (Liquid Glass, `html.mac` in ui/) on macOS, "" (aero-style glass)
/// elsewhere. `BDD_LOOK=mac` shows the Mac look on another system, for testing.
fn look() -> &'static str {
    let forced = std::env::var("BDD_LOOK").unwrap_or_default().eq_ignore_ascii_case("mac");
    if cfg!(target_os = "macos") || forced { "mac" } else { "" }
}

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
    /// The models that have made pictures for this day.
    sets: Vec<String>,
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
    /// The model whose pictures are shown.
    shown_tier: &'static str,
    images_dir: String,
    tiers: Vec<TierRow>,
    hw: Option<HwInfo>,
    os: &'static str,
    update: UpdateState,
    /// The web view can draw with the GPU (false: the page uses its low-effects look).
    gpu: bool,
    /// "auto", or "low"/"full" when BDD_EFFECTS forces it.
    effects: &'static str,
}

fn day_entry(folder: &Path, tier: &str) -> Day {
    let info = bing::read_info(folder);
    let images: Vec<PathBuf> = PHASES.iter().map(|p| pipeline::image_for_day(folder, p.key, tier)).collect();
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
        made: PHASES.iter().map(|p| pipeline::set_file(folder, tier, p.key).exists()).collect(),
        sets: pipeline::sets_of(folder)
            .into_iter()
            .filter(|t| PHASES.iter().any(|p| pipeline::set_file(folder, t, p.key).exists()))
            .collect(),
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
        days: bing::local_days().iter().map(|d| day_entry(d, pipeline::shown_tier(&cfg))).collect(),
        shown_tier: pipeline::shown_tier(&cfg),
        images_dir: paths::images_dir().display().to_string(),
        tiers: engine::TIERS
            .iter()
            // AI tiers wherever there's an engine build for this OS and processor.
            .filter(|t| engine::engine_supported() || t.key == "basic")
            .map(|t| TierRow { key: t.key, label: t.label, gb: engine::download_gb(t), installed: engine::tier_installed(t) })
            .collect(),
        hw: HW.get().map(|h| HwInfo { name: h.gpu_name.clone(), vram: h.vram_gb, recommended: hardware::recommend_tier(h) }),
        os: std::env::consts::OS,
        update: UPDATE.lock().unwrap().clone(),
        gpu: GPU.get().copied().unwrap_or(true),
        effects: effects_override(),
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

/// The bytes behind an `img://` address, for the Mac look's glass (it draws the wallpaper itself)
/// in case the web view won't let the page fetch() that address.
#[tauri::command(async)]
fn image_bytes(url: String) -> Result<tauri::ipc::Response, String> {
    let uri: tauri::http::Uri = url.parse().map_err(|_| "not an address".to_string())?;
    let answer = serve_image(&uri);
    if answer.status() != StatusCode::OK {
        return Err("no such picture".into());
    }
    Ok(tauri::ipc::Response::new(answer.into_body()))
}

pub fn run() -> anyhow::Result<()> {
    let mut cfg = Config::load();
    if !cfg.setup_done {
        cfg.setup_done = true;
        let _ = cfg.save();
    }
    // Before any other thread starts (it sets environment variables for WebKitGTK).
    #[cfg(target_os = "linux")]
    let _ = GPU.set(linux_render_setup());
    // WebView2 (Windows) and WKWebView (macOS) use the GPU whenever there is one; nothing here
    // turns that off.
    #[cfg(not(target_os = "linux"))]
    let _ = GPU.set(true);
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
    for day in bing::local_days() {
        pipeline::migrate_day(&day);
    }
    tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol("img", |_ctx, request, responder| {
            let uri = request.uri().clone();
            std::thread::spawn(move || responder.respond(serve_image(&uri)));
        })
        .invoke_handler(tauri::generate_handler![snapshot, save_config, command, lookup_zip, pick_folder, test_source, open_folder, image_bytes, update_start, update_cancel, open_url])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                save_geometry(window);
            }
        })
        .setup(|app| {
            let saved = load_geometry();
            let (w, h) = saved.as_ref().map(|g| (g.w.max(960.0), g.h.max(640.0))).unwrap_or((1280.0, 800.0));
            let win = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Bing Dynamic Desktop")
                .inner_size(w, h)
                .min_inner_size(960.0, 640.0)
                .background_color(tauri::window::Color(11, 13, 18, 255))
                // Keep the web view's cache with the app's other data (the app is portable).
                .data_directory(paths::data_dir().join("webview"))
                .initialization_script(format!("window.__BDD_LOOK__ = '{}';", look()))
                .resizable(true)
                .visible(true);
            // Frameless: the page draws its own window buttons. A Mac window keeps the system's
            // frame, rounded corners and traffic lights, with the page filling it to the top.
            #[cfg(not(target_os = "macos"))]
            let win = win.decorations(false);
            #[cfg(target_os = "macos")]
            let win = win
                .decorations(true)
                .title_bar_style(tauri::TitleBarStyle::Overlay)
                .hidden_title(true)
                .traffic_light_position(tauri::LogicalPosition::new(19.0, 30.0));
            let win = match &saved {
                Some(g) => win.position(g.x, g.y),
                None => win.center(),
            };
            // Windows 10/11 draws a thin border, rounded corners and a shadow round frameless
            // windows when asked to.
            #[cfg(any(windows, target_os = "macos"))]
            let win = win.shadow(true);
            let w = win.build()?;
            if let Some(g) = &saved {
                // Opened where it was last closed, unless that spot is off every screen now
                // (a monitor was unplugged).
                if !on_a_screen(&w) {
                    let _ = w.center();
                }
                if g.maximized {
                    let _ = w.maximize();
                }
            }
            // Ask WebKitGTK to composite on the GPU all the time when there is one (older
            // versions only switch it on for some pages, so the glass blurs repaint on the CPU).
            #[cfg(target_os = "linux")]
            if GPU.get().copied().unwrap_or(false) {
                let _ = w.with_webview(|wv| {
                    use webkit2gtk::{HardwareAccelerationPolicy, SettingsExt, WebViewExt};
                    if let Some(s) = WebViewExt::settings(&wv.inner()) {
                        s.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Always);
                    }
                });
            }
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

/// Where the window was when it was last closed (logical pixels), in data/window.json.
#[derive(Serialize, serde::Deserialize)]
struct Geometry {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    maximized: bool,
}

fn geometry_file() -> PathBuf {
    paths::data_dir().join("window.json")
}

fn load_geometry() -> Option<Geometry> {
    let g: Geometry = serde_json::from_str(&std::fs::read_to_string(geometry_file()).ok()?).ok()?;
    (g.w.is_finite() && g.h.is_finite() && g.x.is_finite() && g.y.is_finite() && g.w > 0.0 && g.h > 0.0).then_some(g)
}

fn save_geometry(win: &tauri::Window) {
    let maximized = win.is_maximized().unwrap_or(false);
    let scale = win.scale_factor().unwrap_or(1.0);
    let mut g = load_geometry().unwrap_or(Geometry { x: 0.0, y: 0.0, w: 1280.0, h: 800.0, maximized });
    g.maximized = maximized;
    // Keep the last normal size and place when it's closed maximised or minimised.
    if !maximized && !win.is_minimized().unwrap_or(false) {
        if let (Ok(p), Ok(s)) = (win.outer_position(), win.inner_size()) {
            g.x = p.x as f64 / scale;
            g.y = p.y as f64 / scale;
            g.w = s.width as f64 / scale;
            g.h = s.height as f64 / scale;
        }
    }
    if let Ok(text) = serde_json::to_string(&g) {
        let _ = std::fs::write(geometry_file(), text);
    }
}

/// True when the window's title area is on one of the connected screens.
fn on_a_screen(win: &tauri::WebviewWindow) -> bool {
    let (Ok(p), Ok(s)) = (win.outer_position(), win.outer_size()) else { return true };
    let (cx, cy) = (p.x + s.width as i32 / 2, p.y + 20);
    win.available_monitors().map(|ms| {
        ms.iter().any(|m| {
            let (mp, sz) = (m.position(), m.size());
            cx >= mp.x && cx < mp.x + sz.width as i32 && cy >= mp.y && cy < mp.y + sz.height as i32
        })
    }).unwrap_or(true)
}
