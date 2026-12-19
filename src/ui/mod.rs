//! The app's window: the overview (today's wallpaper and the timeline) and the Settings page.
//! Runs as its own process (`--settings`) so the background app stays tiny; the two talk
//! through config.json, status.json and command.txt.

mod draw;
mod images;
mod overview;
mod settings;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, FontFamily, FontId, Pos2, Rect, Response, Sense, Stroke};

use crate::bing::{self, DayInfo};
use crate::config::Config;
use crate::hardware::{self, Hardware};
use crate::status::{self, Status};

pub const WIDTH: f32 = 1280.0;
pub const HEIGHT: f32 = 800.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Overview,
    Settings,
}

pub struct DayEntry {
    pub folder: PathBuf,
    pub info: Option<DayInfo>,
}

pub struct App {
    pub cfg: Config,
    saved_cfg: Config,
    save_due: Option<Instant>,
    pub status: Status,
    status_at: Instant,
    pub page: Page,
    pub imgs: images::Cache,
    pub days: Vec<DayEntry>,
    days_at: Instant,
    pub hw: Arc<Mutex<Option<Hardware>>>,
    ov: overview::Overview,
    set: settings::SettingsPage,
    framed: bool,
}

pub fn run() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([WIDTH, HEIGHT])
            .with_min_inner_size([960.0, 640.0])
            .with_decorations(false)
            .with_title("Bing Dynamic Desktop")
            .with_icon(app_icon()),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Bing Dynamic Desktop",
        options,
        Box::new(|cc| {
            setup_fonts(&cc.egui_ctx);
            cc.egui_ctx.style_mut(|s| {
                s.spacing.scroll = egui::style::ScrollStyle::thin();
                s.visuals.window_shadow = egui::Shadow::NONE;
            });
            Ok(Box::new(App::new(&cc.egui_ctx)))
        }),
    )
}

fn app_icon() -> egui::IconData {
    let size = 64u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let c = (size as f32 - 1.0) / 2.0;
    for y in 0..size {
        for x in 0..size {
            let (dx, dy) = (x as f32 - c, y as f32 - c);
            let d = (dx * dx + dy * dy).sqrt();
            let ray = (dy.atan2(dx) * 8.0).cos() > 0.6 && d > 20.0 && d < 31.0;
            let i = ((y * size + x) * 4) as usize;
            let px: Option<[u8; 4]> = if d < 17.0 {
                Some([255, 190, 40, 255])
            } else if d < 19.0 {
                Some([240, 140, 20, 255])
            } else if ray {
                Some([255, 170, 30, 255])
            } else {
                None
            };
            if let Some(p) = px {
                rgba[i..i + 4].copy_from_slice(&p);
            }
        }
    }
    egui::IconData { rgba, width: size, height: size }
}

/// Segoe UI on Windows (the system font), egui's built-in font elsewhere.
fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut add = |name: &str, path: &str| -> bool {
        match std::fs::read(path) {
            Ok(bytes) => {
                fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
                true
            }
            Err(_) => false,
        }
    };
    let regular = add("segoe", r"C:\Windows\Fonts\segoeui.ttf");
    let semi = add("segoe-semi", r"C:\Windows\Fonts\seguisb.ttf");
    if regular {
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "segoe".into());
    }
    let mut semi_family = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    if semi {
        semi_family.insert(0, "segoe-semi".into());
    }
    fonts.families.insert(FontFamily::Name("semi".into()), semi_family);
    ctx.set_fonts(fonts);
}

pub fn overview_parse_time(text: &str) -> Option<u32> {
    overview::parse_time(text)
}

pub fn font(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn semi(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semi".into()))
}

impl App {
    fn new(ctx: &egui::Context) -> Self {
        let mut cfg = Config::load();
        if !cfg.setup_done {
            cfg.setup_done = true;
            let _ = cfg.save();
        }
        let hw = Arc::new(Mutex::new(None));
        {
            let hw = hw.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                *hw.lock().unwrap() = Some(hardware::detect());
                ctx.request_repaint();
            });
        }
        let status = status::read_file();
        let mut app = Self {
            saved_cfg: cfg.clone(),
            set: settings::SettingsPage::new(&cfg),
            cfg,
            save_due: None,
            status,
            status_at: Instant::now(),
            page: Page::Overview,
            imgs: images::Cache::new(ctx),
            days: Vec::new(),
            days_at: Instant::now() - Duration::from_secs(60),
            hw,
            ov: overview::Overview::default(),
            framed: false,
        };
        app.refresh_days();
        app.ov.init_from_status(&app.status, &app.days);
        app
    }

    fn refresh_days(&mut self) {
        self.days = bing::local_days()
            .into_iter()
            .map(|folder| DayEntry { info: bing::read_info(&folder), folder })
            .collect();
        self.days_at = Instant::now();
    }

    /// The hardware's recommended tier, once detection has finished.
    pub fn recommended_tier(&self) -> Option<&'static str> {
        self.hw.lock().unwrap().as_ref().map(hardware::recommend_tier)
    }

    /// The tier really in use ("auto" resolved).
    pub fn tier_in_use(&self) -> &str {
        if self.cfg.model_tier == "auto" {
            self.recommended_tier().unwrap_or("basic")
        } else {
            &self.cfg.model_tier
        }
    }

    fn housekeeping(&mut self, ctx: &egui::Context) {
        if self.status_at.elapsed() > Duration::from_millis(500) {
            self.status = status::read_file();
            self.status_at = Instant::now();
        }
        if self.days_at.elapsed() > Duration::from_secs(3) {
            self.refresh_days();
        }
        // Save settings a moment after the last change; the background app picks them up.
        if self.cfg != self.saved_cfg {
            let due = *self.save_due.get_or_insert(Instant::now() + Duration::from_millis(350));
            if Instant::now() >= due {
                if let Err(e) = self.cfg.save() {
                    log::error!("Saving settings failed: {e:#}");
                }
                self.saved_cfg = self.cfg.clone();
                self.save_due = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        self.imgs.pump(ctx);
        // Keep clocks and progress moving even when nothing is touched.
        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if !self.framed {
            self.framed = true;
            #[cfg(windows)]
            {
                use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                if let Ok(h) = frame.window_handle() {
                    if let RawWindowHandle::Win32(w) = h.as_raw() {
                        crate::winsys::native_window_frame(w.hwnd.get());
                    }
                }
            }
            #[cfg(not(windows))]
            let _ = &frame;
        }
        self.housekeeping(ctx);
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(Color32::from_rgb(10, 14, 26))).show(ctx, |ui| {
            let full = ui.max_rect();
            // Drag the window by any empty part of the top strip; double-click to maximise.
            let strip = Rect::from_min_max(full.min, egui::pos2(full.max.x - 150.0, full.min.y + 40.0));
            let drag = ui.interact(strip, egui::Id::new("window-drag"), Sense::click_and_drag());
            if drag.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if drag.double_clicked() {
                let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
            }
            match self.page {
                Page::Overview => overview::show(self, ui),
                Page::Settings => settings::show(self, ui),
            }
            let dark = self.page == Page::Overview || settings::is_dark(&self.cfg);
            window_buttons(ui, full, dark);
            // A thin border so the window doesn't melt into what's behind it (Windows adds its
            // own border, corners and shadow on top where it can).
            if !ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
                let p = ui.painter();
                p.rect_stroke(full, 0.0, Stroke::new(1.0_f32, Color32::from_black_alpha(200)), egui::StrokeKind::Inside);
                p.rect_stroke(full.shrink(1.0), 0.0, Stroke::new(1.0_f32, if dark { draw::white(0.07) } else { draw::white(0.5) }), egui::StrokeKind::Inside);
            }
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.cfg != self.saved_cfg {
            let _ = self.cfg.save();
        }
    }
}

// ----------------------------------------------------------------------------------------------
// Shared widgets
// ----------------------------------------------------------------------------------------------

/// Minimise, maximise and close, drawn over the window's top-right corner.
fn window_buttons(ui: &mut egui::Ui, full: Rect, dark_bg: bool) {
    let ctx = ui.ctx().clone();
    let w = 46.0;
    let h = 32.0;
    let fg = if dark_bg { Color32::from_gray(235) } else { Color32::from_gray(40) };
    for (i, kind) in ["min", "max", "close"].iter().enumerate() {
        let r = Rect::from_min_size(egui::pos2(full.max.x - w * (3 - i) as f32, full.min.y), egui::vec2(w, h));
        let resp = ui.interact(r, egui::Id::new(("winbtn", *kind)), Sense::click());
        let hover = ctx.animate_bool_with_time(resp.id, resp.hovered(), 0.12);
        let p = ui.painter();
        let bg = if *kind == "close" {
            draw::with_alpha(Color32::from_rgb(232, 17, 35), hover)
        } else if dark_bg {
            draw::white(0.16 * hover)
        } else {
            draw::black(0.08 * hover)
        };
        p.rect_filled(r, 0.0, bg);
        let c = r.center();
        let col = if *kind == "close" && hover > 0.5 { Color32::WHITE } else { fg };
        let st = Stroke::new(1.1_f32, col);
        match *kind {
            "min" => {
                p.line_segment([c + egui::vec2(-5.0, 0.0), c + egui::vec2(5.0, 0.0)], st);
            }
            "max" => {
                p.rect_stroke(Rect::from_center_size(c, egui::vec2(10.0, 10.0)), 1.0, st, egui::StrokeKind::Inside);
            }
            _ => {
                p.line_segment([c + egui::vec2(-5.0, -5.0), c + egui::vec2(5.0, 5.0)], st);
                p.line_segment([c + egui::vec2(-5.0, 5.0), c + egui::vec2(5.0, -5.0)], st);
            }
        }
        if resp.clicked() {
            match *kind {
                "min" => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
                "max" => {
                    let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
                }
                _ => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            }
        }
    }
}

/// A rounded button drawn by hand. `fill` None = glass (for use over the wallpaper).
pub struct Btn<'a> {
    pub text: &'a str,
    pub fill: Option<Color32>,
    pub text_color: Color32,
    pub font: FontId,
    pub height: f32,
    pub pad: f32,
    pub stroke: Option<Color32>,
}

impl<'a> Btn<'a> {
    pub fn glass(text: &'a str) -> Self {
        Self { text, fill: None, text_color: Color32::WHITE, font: font(14.0), height: 34.0, pad: 16.0, stroke: None }
    }
    pub fn filled(text: &'a str, fill: Color32, text_color: Color32) -> Self {
        Self { text, fill: Some(fill), text_color, font: semi(14.0), height: 34.0, pad: 16.0, stroke: None }
    }
    pub fn width(&self, ui: &egui::Ui) -> f32 {
        let g = ui.painter().layout_no_wrap(self.text.to_string(), self.font.clone(), self.text_color);
        g.size().x + self.pad * 2.0
    }
    /// Draw at `pos` (left-centre) and return the response.
    pub fn show_at(self, ui: &mut egui::Ui, id: impl std::hash::Hash, left_center: Pos2, alpha: f32) -> Response {
        let w = self.width(ui);
        let r = Rect::from_min_size(left_center - egui::vec2(0.0, self.height / 2.0), egui::vec2(w, self.height));
        self.show_in(ui, id, r, alpha)
    }
    pub fn show_in(self, ui: &mut egui::Ui, id: impl std::hash::Hash, r: Rect, alpha: f32) -> Response {
        let resp = ui.interact(r, egui::Id::new(id), Sense::click());
        let hover = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.15);
        let pressed = resp.is_pointer_button_down_on();
        let r2 = if pressed { r.shrink(1.0) } else { r };
        let p = ui.painter();
        let radius = draw::rounded(self.height / 2.0);
        match self.fill {
            Some(f) => {
                draw::soft(p, r2.translate(egui::vec2(0.0, 2.0)), radius.nw, draw::black(0.18 * alpha), 8.0);
                let f2 = draw::lerp_color(f, Color32::WHITE, 0.12 * hover);
                p.rect_filled(r2, radius, draw::with_alpha(f2, alpha));
            }
            None => {
                // smoked glass: darkens what's behind, a faint edge, a little lift on hover
                p.rect_filled(r2, radius, draw::black((0.34 - 0.10 * hover) * alpha));
                p.rect_stroke(r2, radius, Stroke::new(1.0_f32, draw::white((0.12 + 0.06 * hover) * alpha)), egui::StrokeKind::Inside);
            }
        }
        if let Some(s) = self.stroke {
            p.rect_stroke(r2, radius, Stroke::new(1.0_f32, draw::with_alpha(s, alpha)), egui::StrokeKind::Inside);
        }
        p.text(r2.center(), egui::Align2::CENTER_CENTER, self.text, self.font, draw::with_alpha(self.text_color, alpha));
        resp
    }
}
