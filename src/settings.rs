//! The settings window. Runs as its own process (`--settings`) so the background app stays tiny;
//! the two talk through config.json, status.json and command.txt.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{Local, Utc};
use eframe::egui::{self, Color32, RichText};

use crate::config::Config;
use crate::hardware::{self, Hardware};
use crate::status::{self, Status};
use crate::{bing, engine, geocode, paths, phases, pipeline, solar, winsys};

const MARKETS: &[(&str, &str)] = &[
    ("en-US", "United States"), ("en-CA", "Canada (English)"), ("fr-CA", "Canada (French)"),
    ("en-GB", "United Kingdom"), ("en-AU", "Australia"), ("en-IN", "India"), ("de-DE", "Germany"),
    ("fr-FR", "France"), ("es-ES", "Spain"), ("it-IT", "Italy"), ("pt-BR", "Brazil"),
    ("ja-JP", "Japan"), ("zh-CN", "China"),
];

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Location,
    Images,
    General,
    Today,
}

struct App {
    cfg: Config,
    saved: Config,
    tab: Tab,
    hw: Arc<Mutex<Option<Hardware>>>,
    lookup: Arc<Mutex<Option<Result<geocode::Place, String>>>>,
    lookup_running: bool,
    message: String,
    status: Status,
    status_read: Instant,
}

pub fn run() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([780.0, 680.0])
            .with_min_inner_size([620.0, 520.0])
            .with_title("Bing Dynamic Desktop"),
        ..Default::default()
    };
    eframe::run_native(
        "Bing Dynamic Desktop",
        options,
        Box::new(|cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            Ok(Box::new(App::new()))
        }),
    )
}

impl App {
    fn new() -> Self {
        let cfg = Config::load();
        let hw = Arc::new(Mutex::new(None));
        let hw2 = hw.clone();
        std::thread::spawn(move || *hw2.lock().unwrap() = Some(hardware::detect()));
        Self {
            saved: cfg.clone(),
            tab: if cfg.setup_done { Tab::Today } else { Tab::Location },
            cfg,
            hw,
            lookup: Arc::new(Mutex::new(None)),
            lookup_running: false,
            message: String::new(),
            status: status::read_file(),
            status_read: Instant::now(),
        }
    }

    fn save(&mut self) {
        if self.cfg.location_mode == "zip" && self.cfg.latitude.is_none() {
            self.message = "Look up your zipcode first, or switch to fixed sunrise/sunset times.".into();
            self.tab = Tab::Location;
            return;
        }
        if self.cfg.location_mode == "manual"
            && (solar::parse_hhmm(&self.cfg.manual_sunrise).is_none() || solar::parse_hhmm(&self.cfg.manual_sunset).is_none())
        {
            self.message = "Sunrise and sunset must look like 07:15 (24-hour time).".into();
            self.tab = Tab::Location;
            return;
        }
        let first_setup = !self.cfg.setup_done;
        self.cfg.setup_done = true;
        match self.cfg.save() {
            Ok(()) => {
                winsys::set_run_at_startup(self.cfg.run_at_startup);
                self.saved = self.cfg.clone();
                self.message = if first_setup {
                    "Saved. Today's images are being made in the background; this window can be closed.".into()
                } else {
                    "Saved.".into()
                };
                // Make sure the background app is running (it exits at once if it already is).
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).arg("--background").spawn();
                }
            }
            Err(e) => self.message = format!("Couldn't save settings: {e:#}"),
        }
    }

    fn send_command(&mut self, cmd: &str, msg: &str) {
        paths::ensure_dirs();
        match std::fs::write(paths::command_file(), cmd) {
            Ok(()) => self.message = msg.into(),
            Err(e) => self.message = format!("Couldn't reach the background app: {e}"),
        }
    }

    fn status_panel(&mut self, ui: &mut egui::Ui) {
        let s = &self.status;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(if s.current_phase.is_empty() { "Not running yet" } else { &s.current_phase }).heading());
                if !s.next_change.is_empty() {
                    ui.label(format!("until {}", s.next_change));
                }
                if self.saved.paused {
                    ui.label(RichText::new("(paused)").color(Color32::GRAY));
                }
            });
            if !s.image_title.is_empty() {
                ui.label(format!("Today's image: {}", s.image_title));
            }
            if !s.scene.is_empty() || !s.tier_used.is_empty() {
                ui.label(RichText::new(format!("Detected: {} · Model: {}", s.scene, s.tier_used)).small());
            }
            if s.busy || !s.activity.is_empty() {
                ui.horizontal(|ui| {
                    if s.busy {
                        ui.spinner();
                    }
                    ui.label(&s.activity);
                });
                if let (true, Some(p)) = (s.busy, s.progress) {
                    ui.add(egui::ProgressBar::new(p).show_percentage());
                }
            }
            if !s.last_error.is_empty() {
                ui.label(RichText::new(&s.last_error).color(Color32::from_rgb(220, 90, 70)).small());
            }
        });
    }

    fn location_tab(&mut self, ui: &mut egui::Ui) {
        ui.radio_value(&mut self.cfg.location_mode, "zip".into(),
            "Use my zipcode (follows the real sunrise and sunset all year)");
        ui.radio_value(&mut self.cfg.location_mode, "manual".into(), "Use fixed sunrise and sunset times");
        ui.add_space(8.0);
        if self.cfg.location_mode == "zip" {
            ui.horizontal(|ui| {
                ui.label("Zipcode");
                ui.add(egui::TextEdit::singleline(&mut self.cfg.zipcode).desired_width(110.0));
                ui.label("Country");
                ui.add(egui::TextEdit::singleline(&mut self.cfg.country).desired_width(40.0))
                    .on_hover_text("Two-letter country code, e.g. US, CA, GB, DE");
                let can = !self.lookup_running && !self.cfg.zipcode.trim().is_empty();
                if ui.add_enabled(can, egui::Button::new("Look up")).clicked() {
                    self.lookup_running = true;
                    let (zip, country, slot) = (self.cfg.zipcode.clone(), self.cfg.country.clone(), self.lookup.clone());
                    std::thread::spawn(move || {
                        let r = geocode::lookup(&zip, &country).map_err(|e| format!("{e:#}"));
                        *slot.lock().unwrap() = Some(r);
                    });
                }
                if self.lookup_running {
                    ui.spinner();
                }
            });
            if let Some(r) = self.lookup.lock().unwrap().take() {
                self.lookup_running = false;
                match r {
                    Ok(p) => {
                        self.cfg.latitude = Some(p.latitude);
                        self.cfg.longitude = Some(p.longitude);
                        self.cfg.place_name = p.name;
                        self.message.clear();
                    }
                    Err(e) => self.message = e,
                }
            }
            match (self.cfg.latitude, self.cfg.longitude) {
                (Some(lat), Some(lon)) => {
                    ui.label(format!("📍 {} ({lat:.3}, {lon:.3})", self.cfg.place_name));
                }
                _ => {
                    ui.label(RichText::new("Enter your zipcode and press Look up.").color(Color32::GRAY));
                }
            }
        } else {
            egui::Grid::new("manual").num_columns(2).show(ui, |ui| {
                ui.label("Sunrise");
                ui.add(egui::TextEdit::singleline(&mut self.cfg.manual_sunrise).desired_width(70.0).hint_text("07:00"));
                ui.end_row();
                ui.label("Sunset");
                ui.add(egui::TextEdit::singleline(&mut self.cfg.manual_sunset).desired_width(70.0).hint_text("17:30"));
                ui.end_row();
            });
            ui.label(RichText::new("24-hour time. These stay the same all year.").small().color(Color32::GRAY));
        }

        ui.add_space(12.0);
        ui.label(RichText::new("Today's schedule").strong());
        let now = Utc::now();
        let mut preview = self.cfg.clone();
        if preview.location_mode == "manual"
            && (solar::parse_hhmm(&preview.manual_sunrise).is_none() || solar::parse_hhmm(&preview.manual_sunset).is_none())
        {
            ui.label("Enter valid times to see the schedule.");
            return;
        }
        if preview.location_mode == "zip" && preview.latitude.is_none() {
            preview.location_mode = "manual".into();
        }
        let (current, _) = solar::current(&preview, now);
        egui::Grid::new("schedule").striped(true).num_columns(2).show(ui, |ui| {
            for ev in solar::today(&preview, now) {
                let label = phases::by_key(ev.phase).map(|p| p.label).unwrap_or(ev.phase);
                let time = ev.when.with_timezone(&Local).format("%H:%M").to_string();
                let mut text = RichText::new(label);
                if ev.phase == current {
                    text = text.strong().color(Color32::from_rgb(240, 160, 40));
                }
                ui.label(time);
                ui.label(text);
                ui.end_row();
            }
        });
    }

    fn images_tab(&mut self, ui: &mut egui::Ui) {
        let hw = self.hw.lock().unwrap().clone();
        let recommended = hw.as_ref().map(hardware::recommend_tier);
        ui.horizontal(|ui| {
            ui.label("Graphics card:");
            match &hw {
                Some(h) => ui.label(h.describe()),
                None => ui.spinner(),
            };
        });
        ui.add_space(6.0);
        let tier_text = |key: &str| -> String {
            if key == "auto" {
                match recommended {
                    Some(r) => format!("Automatic ({})", engine::tier(r).label),
                    None => "Automatic".into(),
                }
            } else {
                engine::tier(key).label.to_string()
            }
        };
        egui::ComboBox::from_label("Image model")
            .width(330.0)
            .selected_text(tier_text(&self.cfg.model_tier))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.cfg.model_tier, "auto".into(), tier_text("auto"));
                for t in engine::TIERS {
                    let mut label = t.label.to_string();
                    if Some(t.key) == recommended {
                        label.push_str("  ✔ recommended");
                    }
                    ui.selectable_value(&mut self.cfg.model_tier, t.key.into(), label);
                }
            });
        let shown = if self.cfg.model_tier == "auto" { recommended.unwrap_or("basic") } else { &self.cfg.model_tier };
        let t = engine::tier(shown);
        ui.label(RichText::new(t.description).small());
        if let (Some(h), true) = (&hw, t.min_vram_gb > 0.0) {
            if let Some(v) = h.vram_gb {
                if v + 0.25 < t.min_vram_gb {
                    ui.label(RichText::new(format!(
                        "Your card has {v:.0} GB; this model wants {:.0} GB+. It may be very slow or fail.", t.min_vram_gb
                    )).color(Color32::from_rgb(220, 150, 40)).small());
                }
            }
        }
        if t.kontext.is_some() {
            ui.label(RichText::new(
                "Runs FLUX.1 Kontext [dev] locally through stable-diffusion.cpp. Models download on first use. \
                 FLUX.1 [dev] models are for non-commercial use.").small().color(Color32::GRAY));
        }
        ui.add_space(8.0);
        egui::ComboBox::from_label("Run the model on")
            .selected_text(match self.cfg.backend.as_str() {
                "cuda" => "NVIDIA (CUDA)",
                "vulkan" => "Any GPU (Vulkan)",
                "cpu" => "CPU only (very slow)",
                _ => "Automatic",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.cfg.backend, "auto".into(), "Automatic");
                ui.selectable_value(&mut self.cfg.backend, "cuda".into(), "NVIDIA (CUDA)");
                ui.selectable_value(&mut self.cfg.backend, "vulkan".into(), "Any GPU (Vulkan)");
                ui.selectable_value(&mut self.cfg.backend, "cpu".into(), "CPU only (very slow)");
            });
        ui.add_space(8.0);
        egui::ComboBox::from_label("Bing region")
            .selected_text(MARKETS.iter().find(|m| m.0 == self.cfg.bing_market).map(|m| m.1).unwrap_or(&self.cfg.bing_market))
            .show_ui(ui, |ui| {
                for (code, name) in MARKETS {
                    ui.selectable_value(&mut self.cfg.bing_market, code.to_string(), *name);
                }
            });
        ui.checkbox(&mut self.cfg.download_uhd, "Download the 4K version when available");
        ui.checkbox(&mut self.cfg.detail_restore, "Restore full-resolution detail after the AI edit");
        ui.checkbox(&mut self.cfg.keep_original_for_matching_phase,
            "Use the untouched photo for the time of day it already shows");
        ui.add(egui::Slider::new(&mut self.cfg.keep_days, 1..=60).text("days of images to keep"));
        egui::CollapsingHeader::new("Advanced").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Extra sd-cli arguments");
                ui.text_edit_singleline(&mut self.cfg.extra_engine_args);
            });
        });
    }

    fn general_tab(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(&mut self.cfg.run_at_startup, "Start with Windows");
        ui.checkbox(&mut self.cfg.paused, "Pause wallpaper changes");
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Open images folder").clicked() {
                winsys::open_folder(&paths::images_dir());
            }
            if ui.button("Open log folder").clicked() {
                winsys::open_folder(&paths::data_dir());
            }
        });
    }

    fn today_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Check for a new image now").clicked() {
                self.send_command("refresh", "Checking Bing…");
            }
            if ui.button("Remake today's images").clicked() {
                ui.ctx().forget_all_images();
                self.send_command("regenerate", "Remaking today's images…");
            }
        });
        ui.add_space(6.0);
        let Some(day) = bing::local_days().into_iter().next() else {
            ui.label("No images yet. They appear here as they're made.");
            return;
        };
        let (current, _) = solar::current(&self.saved, Utc::now());
        {
            egui::Grid::new("thumbs").spacing([10.0, 10.0]).show(ui, |ui| {
                for (i, p) in phases::PHASES.iter().enumerate() {
                    ui.vertical(|ui| {
                        let thumb = day.join(pipeline::thumb_name(p.key));
                        if thumb.exists() {
                            let uri = format!("file://{}", thumb.display().to_string().replace('\\', "/"));
                            ui.add(egui::Image::new(uri).fit_to_exact_size(egui::vec2(170.0, 96.0)).corner_radius(4.0));
                        } else {
                            let (rect, _) = ui.allocate_exact_size(egui::vec2(170.0, 96.0), egui::Sense::hover());
                            ui.painter().rect_filled(rect, 4.0, Color32::from_gray(40));
                            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "not made yet",
                                egui::FontId::proportional(12.0), Color32::GRAY);
                        }
                        let mut label = RichText::new(p.label);
                        if p.key == current {
                            label = label.strong().color(Color32::from_rgb(240, 160, 40));
                        }
                        ui.label(label);
                    });
                    if i % 4 == 3 {
                        ui.end_row();
                    }
                }
            });
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.status_read.elapsed() > Duration::from_secs(1) {
            self.status = status::read_file();
            self.status_read = Instant::now();
        }
        ctx.request_repaint_after(Duration::from_millis(500));

        egui::TopBottomPanel::bottom("buttons").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let dirty = self.cfg != self.saved;
                let label = if self.saved.setup_done { "Save" } else { "Save and start" };
                if ui.add_enabled(dirty || !self.saved.setup_done, egui::Button::new(label)).clicked() {
                    self.save();
                }
                if ui.button("Close").clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if dirty {
                    ui.label(RichText::new("Unsaved changes").color(Color32::GRAY));
                }
                ui.label(&self.message);
            });
            ui.add_space(6.0);
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            if !self.saved.setup_done {
                ui.heading("Welcome! Let's set up your dynamic wallpaper.");
                ui.label("Pick where you are so the wallpaper can follow the sun, check the image model, then press Save and start.");
                ui.add_space(6.0);
            }
            self.status_panel(ui);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Location, "Location");
                ui.selectable_value(&mut self.tab, Tab::Images, "Images");
                ui.selectable_value(&mut self.tab, Tab::General, "General");
                ui.selectable_value(&mut self.tab, Tab::Today, "Today");
            });
            ui.separator();
            egui::ScrollArea::vertical().id_salt("tab").show(ui, |ui| match self.tab {
                Tab::Location => self.location_tab(ui),
                Tab::Images => self.images_tab(ui),
                Tab::General => self.general_tab(ui),
                Tab::Today => self.today_tab(ui),
            });
        });
    }
}
