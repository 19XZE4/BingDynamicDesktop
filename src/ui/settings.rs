//! The Settings page: one scrolling page in the same window. The schedule and its live
//! "what tonight will look like" bar lead; the AI model and picture source sit on the left,
//! storage, desktop and location on the right.

use std::sync::{Arc, Mutex};

use chrono::{Local, NaiveTime, TimeZone, Timelike, Utc};
use eframe::egui::{self, Align2, Color32, Rect, RichText, Sense, Stroke};

use super::draw;
use super::{font, semi, App, Btn, Page};
use crate::config::Config;
use crate::daemon::send_command;
use crate::{engine, geocode, paths, solar, sources, winsys};

const COUNTRIES: &[(&str, &str)] = &[
    ("US", "United States"), ("CA", "Canada"), ("GB", "United Kingdom"), ("AU", "Australia"),
    ("NZ", "New Zealand"), ("DE", "Germany"), ("FR", "France"), ("ES", "Spain"), ("IT", "Italy"),
    ("NL", "Netherlands"), ("BE", "Belgium"), ("CH", "Switzerland"), ("AT", "Austria"),
    ("SE", "Sweden"), ("NO", "Norway"), ("DK", "Denmark"), ("FI", "Finland"), ("PL", "Poland"),
    ("PT", "Portugal"), ("IE", "Ireland"), ("JP", "Japan"), ("IN", "India"), ("BR", "Brazil"),
    ("MX", "Mexico"), ("ZA", "South Africa"),
];

const MARKETS: &[(&str, &str)] = &[
    ("en-US", "United States"), ("en-CA", "Canada (English)"), ("fr-CA", "Canada (French)"),
    ("en-GB", "United Kingdom"), ("en-AU", "Australia"), ("en-IN", "India"), ("de-DE", "Germany"),
    ("fr-FR", "France"), ("es-ES", "Spain"), ("it-IT", "Italy"), ("pt-BR", "Brazil"),
    ("ja-JP", "Japan"), ("zh-CN", "China"),
];

const FITS: &[(&str, &str)] = &[("fill", "Fill"), ("fit", "Fit"), ("stretch", "Stretch"), ("centre", "Centre"), ("span", "Span")];

type Slot<T> = Arc<Mutex<Option<T>>>;

pub struct SettingsPage {
    zip: String,
    country: String,
    run_at: String,
    lookup: Slot<Result<geocode::Place, String>>,
    looking_up: bool,
    lookup_msg: String,
    test: Slot<String>,
    testing: bool,
    test_msg: String,
    picked_folder: Slot<(String, String)>,
    started_background: bool,
}

impl SettingsPage {
    pub fn new(cfg: &Config) -> Self {
        Self {
            zip: cfg.zipcode.clone(),
            country: cfg.country.clone(),
            run_at: cfg.run_at.clone(),
            lookup: Arc::new(Mutex::new(None)),
            looking_up: false,
            lookup_msg: String::new(),
            test: Arc::new(Mutex::new(None)),
            testing: false,
            test_msg: String::new(),
            picked_folder: Arc::new(Mutex::new(None)),
            started_background: false,
        }
    }
}

/// Dark page at twilight and night, light by day.
pub fn is_dark(cfg: &Config) -> bool {
    let (key, _) = solar::current(cfg, Utc::now());
    matches!(key, "midnight" | "morning_twilight" | "evening_twilight" | "night")
}

struct Theme {
    top: Color32,
    bottom: Color32,
    card: Color32,
    card_line: Color32,
    fg: Color32,
    fg2: Color32,
    input: Color32,
    input_line: Color32,
    dark: bool,
}

fn theme(key: &str) -> Theme {
    let (top, bottom, dark) = match key {
        "sunrise" | "sunset" => (draw::hex(0xfbe3cf), draw::hex(0xeed3e2), false),
        "morning_twilight" | "evening_twilight" => (draw::hex(0x262c58), draw::hex(0x4a3f78), true),
        "night" | "midnight" => (draw::hex(0x0b1430), draw::hex(0x1a2552), true),
        _ => (draw::hex(0xeef3fa), draw::hex(0xd9e5f3), false),
    };
    if dark {
        Theme {
            top, bottom, dark,
            card: draw::black(0.22), card_line: draw::white(0.06),
            fg: Color32::from_gray(236), fg2: Color32::from_rgb(170, 180, 206),
            input: draw::black(0.25), input_line: draw::white(0.12),
        }
    } else {
        Theme {
            top, bottom, dark,
            card: draw::white(0.62), card_line: draw::black(0.08),
            fg: Color32::from_rgb(22, 28, 40), fg2: Color32::from_rgb(86, 96, 116),
            input: draw::white(0.85), input_line: draw::black(0.14),
        }
    }
}

fn card<R>(ui: &mut egui::Ui, th: &Theme, title: &str, width: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(th.card)
        .stroke(Stroke::new(1.0_f32, th.card_line))
        .corner_radius(16)
        .inner_margin(egui::Margin::same(20))
        .show(ui, |ui| {
            ui.set_width(width - 42.0);
            ui.label(RichText::new(title).font(semi(17.0)).color(th.fg));
            ui.add_space(10.0);
            add(ui)
        })
        .inner
}

/// A segmented control; returns the index clicked.
fn segmented(ui: &mut egui::Ui, th: &Theme, acc: draw::Accent, id: &str, options: &[&str], selected: usize) -> Option<usize> {
    let ctx = ui.ctx().clone();
    let widths: Vec<f32> = options.iter().map(|o| ui.painter().layout_no_wrap(o.to_string(), font(14.0), th.fg).size().x + 30.0).collect();
    let total: f32 = widths.iter().sum::<f32>() + 8.0;
    let (r, _) = ui.allocate_exact_size(egui::vec2(total, 38.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 19, th.input);
    p.rect_stroke(r, 19, Stroke::new(1.0_f32, th.input_line), egui::StrokeKind::Inside);
    let mut x = r.min.x + 4.0;
    let mut clicked = None;
    // the selection slides between options
    let sel_x: f32 = r.min.x + 4.0 + widths[..selected].iter().sum::<f32>();
    let ax = ctx.animate_value_with_time(egui::Id::new((id, "sel-x")), sel_x, 0.18);
    let aw = ctx.animate_value_with_time(egui::Id::new((id, "sel-w")), widths[selected], 0.18);
    let sr = Rect::from_min_size(egui::pos2(ax, r.min.y + 4.0), egui::vec2(aw, 30.0));
    draw::soft(p, sr.translate(egui::vec2(0.0, 2.0)), 15, draw::black(0.25), 8.0);
    p.rect_filled(sr, 15, acc.fill);
    for (i, (o, w)) in options.iter().zip(&widths).enumerate() {
        let or = Rect::from_min_size(egui::pos2(x, r.min.y + 4.0), egui::vec2(*w, 30.0));
        let resp = ui.interact(or, egui::Id::new((id, i)), Sense::click());
        let col = if i == selected { acc.text } else { th.fg2 };
        ui.painter().text(or.center(), Align2::CENTER_CENTER, *o, if i == selected { semi(14.0) } else { font(14.0) }, col);
        if resp.clicked() {
            clicked = Some(i);
        }
        x += w;
    }
    clicked
}

fn hm(min: u32) -> NaiveTime {
    NaiveTime::from_hms_opt((min / 60) % 24, min % 60, 0).unwrap()
}

fn to_min(t: NaiveTime) -> u32 {
    t.hour() * 60 + t.minute()
}

/// Local minute when the chosen source usually has the new picture.
fn post_minute(cfg: &Config) -> u32 {
    let utc_hour = match cfg.source.as_str() {
        "bing" => 8,      // midnight Pacific
        "wikipedia" => 0, // midnight UTC
        "apod" => 5,      // midnight Eastern
        _ => return 0,
    };
    let today = Utc::now().date_naive();
    let t = Utc.from_utc_datetime(&today.and_hms_opt(utc_hour, 0, 0).unwrap()).with_timezone(&Local);
    to_min(t.time())
}

/// Rough minutes per image for a tier, for the "tonight" estimate.
fn minutes_per_image(tier: &str) -> f32 {
    match tier {
        "light" => 1.5,
        "balanced" => 3.0,
        "quality" => 1.5,
        _ => 0.05,
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let full = ui.max_rect();
    let (live_key, _) = solar::current(&app.cfg, Utc::now());
    let th = theme(live_key);
    let acc = draw::accent(live_key);
    let painter = ui.painter().clone();
    draw::vgradient(&painter, full, th.top, th.bottom);

    if !app.set.started_background {
        // Make sure the background app runs (it exits at once if it already does).
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).arg("--background").spawn();
        }
        app.set.started_background = true;
    }

    // visuals for the built-in widgets (text boxes, checkboxes, combo boxes)
    let mut vis = if th.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    vis.extreme_bg_color = th.input;
    vis.widgets.inactive.bg_fill = th.input;
    vis.widgets.inactive.weak_bg_fill = th.input;
    vis.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, th.input_line);
    vis.widgets.inactive.corner_radius = 8.into();
    vis.widgets.hovered.corner_radius = 8.into();
    vis.widgets.active.corner_radius = 8.into();
    vis.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, th.fg);
    vis.override_text_color = Some(th.fg);
    vis.selection.bg_fill = acc.fill;
    vis.selection.stroke = Stroke::new(1.0_f32, acc.text);
    vis.window_fill = if th.dark { draw::hex(0x1b2246) } else { Color32::WHITE };
    vis.panel_fill = Color32::TRANSPARENT;
    ui.style_mut().visuals = vis;
    ui.style_mut().text_styles.insert(egui::TextStyle::Body, font(14.0));
    ui.style_mut().text_styles.insert(egui::TextStyle::Button, font(14.0));
    ui.style_mut().spacing.interact_size.y = 30.0;
    ui.style_mut().spacing.button_padding = egui::vec2(12.0, 6.0);

    // header
    let back = Btn { text: "     Back", fill: Some(th.input), text_color: th.fg, font: font(14.0), height: 34.0, pad: 16.0, stroke: Some(th.input_line) };
    let back_resp = back.show_at(ui, "settings-back", egui::pos2(full.min.x + 40.0, full.min.y + 40.0), 1.0);
    draw::chevron(&painter, back_resp.rect.left_center() + egui::vec2(20.0, 0.0), 11.0, true, th.fg);
    if back_resp.clicked() || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.page = Page::Overview;
    }
    painter.text(egui::pos2(full.min.x + 150.0, full.min.y + 40.0), Align2::LEFT_CENTER, "Settings", semi(24.0), th.fg);

    let content = Rect::from_min_max(egui::pos2(full.min.x, full.min.y + 76.0), full.max);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(content).layout(egui::Layout::top_down(egui::Align::Min)));
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut child, |ui| {
        let margin = 40.0;
        // leave room on the right for the scroll bar
        let inner_w = content.width() - margin * 2.0 - 8.0;
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.horizontal(|ui| {
            ui.add_space(margin);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.set_width(inner_w);
                schedule_card(app, ui, &th, acc, inner_w);
                ui.add_space(16.0);
                let col_w = (inner_w - 16.0) / 2.0;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.set_width(col_w);
                        model_card(app, ui, &th, acc, col_w);
                        ui.add_space(16.0);
                        source_card(app, ui, &th, acc, col_w);
                    });
                    ui.add_space(16.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.set_width(col_w);
                        storage_card(app, ui, &th, col_w);
                        ui.add_space(16.0);
                        desktop_card(app, ui, &th, acc, col_w);
                        ui.add_space(16.0);
                        location_card(app, ui, &th, acc, col_w);
                    });
                });
                ui.add_space(30.0);
                ui.label(RichText::new(format!("Bing Dynamic Desktop {} · images in {}", env!("CARGO_PKG_VERSION"), paths::images_dir().display())).font(font(12.0)).color(th.fg2));
                ui.add_space(24.0);
            });
        });
    });
}

fn schedule_card(app: &mut App, ui: &mut egui::Ui, th: &Theme, acc: draw::Accent, width: f32) {
    let basic = app.tier_in_use() == "basic";
    card(ui, th, "Make new wallpapers", width, |ui| {
        ui.horizontal(|ui| {
            let sel = if app.cfg.run_mode == "time" { 1 } else { 0 };
            if let Some(i) = segmented(ui, th, acc, "run-mode", &["When the new picture is posted", "At a set time"], sel) {
                app.cfg.run_mode = if i == 1 { "time".into() } else { "asap".into() };
            }
            if app.cfg.run_mode == "time" {
                ui.add_space(8.0);
                let shown = if app.cfg.clock_12h {
                    solar::parse_hhmm(&app.set.run_at).map(|t| app.cfg.clock(to_min(t))).unwrap_or(app.set.run_at.clone())
                } else {
                    app.set.run_at.clone()
                };
                let mut text = shown;
                let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(90.0).font(semi(15.0)));
                if r.changed() {
                    app.set.run_at = text.clone();
                }
                if r.lost_focus() {
                    if let Some(m) = super::overview_parse_time(&text) {
                        app.cfg.run_at = format!("{:02}:{:02}", (m / 60) % 24, m % 60);
                    }
                    app.set.run_at = app.cfg.run_at.clone();
                }
            }
        });
        if !basic {
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Until they're ready, show").color(th.fg2));
                ui.add_space(6.0);
                let sel = if app.cfg.interim == "quick" { 1 } else { 0 };
                if let Some(i) = segmented(ui, th, acc, "interim", &["Yesterday's set", "A quick colour version"], sel) {
                    app.cfg.interim = if i == 1 { "quick".into() } else { "keep".into() };
                }
            });
        }
        ui.add_space(16.0);
        tonight_bar(app, ui, th, acc, width - 40.0);
    });
}

/// The big bar: what tonight will look like, from 22:00 the evening before. Redrawn live as
/// settings change; drag the start marker to pick the time the AI starts.
fn tonight_bar(app: &mut App, ui: &mut egui::Ui, th: &Theme, acc: draw::Accent, width: f32) {
    const FROM: f32 = 22.0 * 60.0;
    let rel = |m: f32| (m - FROM).rem_euclid(1440.0);
    let tier = app.tier_in_use().to_string();
    let basic = tier == "basic";
    let live_count = (0..11).filter(|j| !app.cfg.removed.contains(j)).count() as f32;
    let arrive = rel(post_minute(&app.cfg) as f32);
    let run_at = solar::parse_hhmm(&app.cfg.run_at).map(to_min).unwrap_or(240) as f32;
    let start = if app.cfg.run_mode == "time" { arrive.max(rel(run_at)) } else { arrive };
    let run_len = (minutes_per_image(&tier) * live_count).max(2.0);
    let end = start + run_len;
    let span = (7.0 * 60.0f32).max(end + 150.0).max(rel(run_at) + 90.0).min(1440.0);
    let quick = app.cfg.interim == "quick" && !basic;
    let wait = start > arrive + 0.5;
    let twelve = app.cfg.clock_12h;
    let clock = move |r: f32| crate::config::fmt_clock(((FROM + r).rem_euclid(1440.0)) as u32, twelve);

    let (r, _) = ui.allocate_exact_size(egui::vec2(width, 132.0), Sense::hover());
    let p = ui.painter().clone();
    let bar = Rect::from_min_size(egui::pos2(r.min.x, r.min.y + 30.0), egui::vec2(width, 44.0));
    let x_of = |m: f32| bar.min.x + (m / span).clamp(0.0, 1.0) * bar.width();
    let m_of = |x: f32| ((x - bar.min.x) / bar.width()).clamp(0.0, 1.0) * span;

    // blocks
    let navy = draw::hex(0x2e3a72);
    let teal = draw::hex(0x2f9f96);
    let orange = draw::hex(0xe48a3c);
    let gold = draw::hex(0xf2b864);
    let mut blocks: Vec<(f32, f32, Color32, String, bool)> = vec![(0.0, arrive, navy, "Yesterday's set".into(), false)];
    if wait {
        if quick {
            blocks.push((arrive, start, teal, "Quick colour version".into(), false));
        } else {
            blocks.push((arrive, start, navy, "Yesterday's set, still up".into(), true));
        }
    }
    blocks.push((start, end, orange, if basic { "Colour grading".into() } else { "AI".into() }, false));
    blocks.push((end, span, gold, format!("Today's set · ready {}", clock(end)), false));
    p.rect_filled(bar, 12, th.input);
    for (i, (a, b, c, label, striped)) in blocks.iter().enumerate() {
        let x0 = x_of(*a) + if i == 0 { 0.0 } else { 1.5 };
        let x1 = x_of(*b) - if i + 1 == blocks.len() { 0.0 } else { 1.5 };
        if x1 - x0 < 1.0 {
            continue;
        }
        let br = Rect::from_min_max(egui::pos2(x0, bar.min.y), egui::pos2(x1, bar.max.y));
        let rad = egui::CornerRadius {
            nw: if i == 0 { 12 } else { 4 },
            sw: if i == 0 { 12 } else { 4 },
            ne: if i + 1 == blocks.len() { 12 } else { 4 },
            se: if i + 1 == blocks.len() { 12 } else { 4 },
        };
        p.rect_filled(br, rad, *c);
        if *striped {
            let cp = p.with_clip_rect(br);
            let mut x = br.min.x - br.height();
            while x < br.max.x {
                cp.line_segment([egui::pos2(x, br.max.y), egui::pos2(x + br.height(), br.min.y)], Stroke::new(5.0_f32, draw::hex(0x263063)));
                x += 14.0;
            }
        }
        draw::vgradient(&p, Rect::from_min_max(br.min + egui::vec2(2.0, 1.0), egui::pos2(br.max.x - 2.0, br.min.y + 14.0)), draw::white(0.10), draw::white(0.0));
        let text_col = if *c == gold || *c == orange { draw::hex(0x2a1606) } else { Color32::WHITE };
        let g = p.layout_no_wrap(label.clone(), semi(12.5), text_col);
        if g.size().x + 16.0 < br.width() {
            p.galley(egui::pos2(br.min.x + 10.0, br.center().y - g.size().y / 2.0), g, text_col);
        }
    }

    // marks: 22:00, picture arrives, AI starts (draggable)
    let mut marks: Vec<(f32, String)> = vec![(0.0, clock(0.0)), (arrive, format!("New picture ~{}", clock(arrive)))];
    if wait {
        marks.push((start, format!("AI starts {}", clock(start))));
    }
    let mut last_right = f32::MIN;
    for (m, label) in &marks {
        let x = x_of(*m);
        p.line_segment([egui::pos2(x, bar.min.y - 5.0), egui::pos2(x, bar.max.y)], Stroke::new(1.0_f32, th.fg2));
        let g = p.layout_no_wrap(label.clone(), font(12.5), th.fg);
        let mut lx = (x - if *m == 0.0 { 0.0 } else { g.size().x / 2.0 }).clamp(bar.min.x, bar.max.x - g.size().x);
        if lx < last_right + 10.0 {
            lx = last_right + 10.0;
        }
        p.galley(egui::pos2(lx, r.min.y + 6.0), g.clone(), th.fg);
        last_right = lx + g.size().x;
    }

    // the start handle
    let hx = x_of(start);
    let knob = egui::pos2(hx, bar.max.y + 10.0);
    let hit = ui.interact(Rect::from_center_size(egui::pos2(hx, bar.center().y + 6.0), egui::vec2(22.0, 66.0)), egui::Id::new("tonight-start"), Sense::drag());
    let hv = ui.ctx().animate_bool_with_time(hit.id, hit.hovered() || hit.dragged(), 0.12);
    p.line_segment([egui::pos2(hx, bar.min.y - 2.0), egui::pos2(hx, bar.max.y + 4.0)], Stroke::new(2.0_f32, acc.ring));
    p.circle_filled(knob, 7.0 + 1.5 * hv, acc.fill);
    p.circle_stroke(knob, 7.0 + 1.5 * hv, Stroke::new(1.5_f32, if th.dark { Color32::WHITE } else { th.fg }));
    if hit.hovered() || hit.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    if hit.dragged() {
        if let Some(pp) = hit.interact_pointer_pos() {
            let m = ((m_of(pp.x) / 15.0).round() * 15.0).max(arrive);
            let abs = (FROM + m).rem_euclid(1440.0) as u32;
            app.cfg.run_mode = if (m - arrive).abs() < 1.0 { "asap".into() } else { "time".into() };
            if app.cfg.run_mode == "time" {
                app.cfg.run_at = format!("{:02}:{:02}", abs / 60, abs % 60);
                app.set.run_at = app.cfg.run_at.clone();
            }
        }
    }
    p.text(egui::pos2(bar.max.x, bar.max.y + 6.0), Align2::RIGHT_TOP, clock(span), font(11.5), th.fg2);
    p.text(egui::pos2(knob.x + 14.0, knob.y), Align2::LEFT_CENTER, "drag to choose when the AI starts", font(11.5), th.fg2);

    // the story
    let source = sources::label(&app.cfg.source);
    let story = if basic {
        format!("When {source}'s new picture arrives around {}, the colour-graded set is ready within a minute.", clock(arrive))
    } else if quick {
        if wait {
            format!("When {source}'s new picture arrives around {}, you get quick colour-graded versions of it within seconds. At {} the AI starts, and each wallpaper is upgraded as soon as it's done (all by about {}).", clock(arrive), clock(start), clock(end))
        } else {
            format!("When {source}'s new picture arrives around {}, you get quick colour-graded versions within seconds while the AI works. Each wallpaper is upgraded as soon as it's done (all by about {}).", clock(arrive), clock(end))
        }
    } else if wait {
        format!("Yesterday's wallpapers stay up after the new picture arrives (around {}), so nothing changes suddenly. At {} the AI starts, and each new wallpaper replaces yesterday's as soon as it's done (all by about {}).", clock(arrive), clock(start), clock(end))
    } else {
        format!("Yesterday's wallpapers stay up while the AI works, so nothing changes suddenly. Each new wallpaper replaces yesterday's as soon as it's done (all by about {}).", clock(end))
    };
    let g = p.layout(story, font(13.5), th.fg2, width);
    p.galley(egui::pos2(r.min.x, r.max.y - g.size().y + 2.0), g, th.fg2);
}

fn model_card(app: &mut App, ui: &mut egui::Ui, th: &Theme, acc: draw::Accent, width: f32) {
    let in_use = app.tier_in_use().to_string();
    let recommended = app.recommended_tier();
    let hw_text = app.hw.lock().unwrap().as_ref().map(|h| h.describe());
    card(ui, th, "AI model", width, |ui| {
        if let Some(t) = &hw_text {
            ui.label(RichText::new(format!("Your graphics: {t}")).font(font(13.0)).color(th.fg2));
            ui.add_space(6.0);
        }
        for t in engine::TIERS {
            let installed = engine::tier_installed(t);
            let downloading = app.status.install_tier == t.key;
            let is_use = in_use == t.key;
            let (name, sub) = match t.key {
                "basic" => ("Colour grading", "No AI. Works on any PC, ready in seconds.".to_string()),
                "light" => ("Light", format!("FLUX.1 Kontext, 3-bit · needs 4 GB graphics memory · {:.0} GB download", engine::download_gb(t))),
                "balanced" => ("Balanced", format!("FLUX.1 Kontext, 4-bit · needs 8 GB graphics memory · {:.0} GB download", engine::download_gb(t))),
                _ => ("Quality", format!("FLUX.1 Kontext, 8-bit · needs 16 GB graphics memory · {:.0} GB download", engine::download_gb(t))),
            };
            let quality = match t.key { "basic" => 1, "light" => 2, "balanced" => 3, _ => 4 };
            let row_h = if downloading { 92.0 } else { 62.0 };
            let (rr, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), Sense::click());
            let hv = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
            let p = ui.painter().clone();
            if is_use {
                draw::soft(&p, rr.translate(egui::vec2(0.0, 3.0)), 12, draw::black(if th.dark { 0.3 } else { 0.10 }), 12.0);
                p.rect_filled(rr, 12, th.input);
                p.rect_stroke(rr, 12, Stroke::new(1.0_f32, th.input_line), egui::StrokeKind::Inside);
            } else if hv > 0.0 {
                p.rect_filled(rr, 12, if th.dark { draw::white(0.05 * hv) } else { draw::black(0.03 * hv) });
            }
            let lx = rr.min.x + 14.0;
            let name_g = p.layout_no_wrap(name.to_string(), semi(15.0), th.fg);
            let name_w = name_g.size().x;
            p.galley(egui::pos2(lx, rr.min.y + 10.0), name_g, th.fg);
            // quality dots
            let strong = if acc.fill.r() as u32 + acc.fill.g() as u32 + acc.fill.b() as u32 > 600 { th.fg2 } else { acc.fill };
            for d in 0..4 {
                let c = if d < quality { strong } else { th.input_line };
                p.circle_filled(egui::pos2(lx + name_w + 14.0 + d as f32 * 10.0, rr.min.y + 20.0), 3.2, c);
            }
            if recommended == Some(t.key) {
                let tx = lx + name_w + 62.0;
                let g = p.layout_no_wrap("Recommended".into(), font(11.5), th.fg2);
                let tr = Rect::from_min_size(egui::pos2(tx, rr.min.y + 11.0), g.size() + egui::vec2(14.0, 4.0));
                p.rect_stroke(tr, 9, Stroke::new(1.0_f32, th.input_line), egui::StrokeKind::Inside);
                p.galley(tr.min + egui::vec2(7.0, 2.0), g, th.fg2);
            }
            let right = rr.max.x - 12.0;
            let sub_w = right - lx - 130.0;
            let sub_g = p.layout(sub, font(12.5), th.fg2, sub_w);
            p.galley(egui::pos2(lx, rr.min.y + 34.0), sub_g, th.fg2);
            // right side: In use / Install / Uninstall
            let mut clicked_button = false;
            if is_use {
                let g = p.layout_no_wrap("In use".into(), semi(12.5), acc.text);
                let pr = Rect::from_min_size(egui::pos2(right - g.size().x - 36.0, rr.min.y + 10.0), egui::vec2(g.size().x + 36.0, 26.0));
                p.rect_filled(pr, 13, acc.fill);
                draw::check(&p, pr.left_center() + egui::vec2(13.0, 0.0), 14.0, acc.text);
                p.galley(pr.min + egui::vec2(26.0, 5.0), g, acc.text);
            }
            if t.kontext.is_some() && !downloading {
                let (label, primary) = if installed { ("Uninstall", false) } else { ("Install", true) };
                let mut btn = if primary {
                    Btn::filled(label, acc.fill, acc.text)
                } else {
                    Btn { text: label, fill: None, text_color: th.fg2, font: font(12.5), height: 26.0, pad: 10.0, stroke: Some(th.input_line) }
                };
                btn.height = 26.0;
                btn.font = if primary { semi(12.5) } else { font(12.5) };
                let bw = btn.width(ui);
                let y = if is_use { rr.min.y + 40.0 } else { rr.min.y + 18.0 };
                let br = Rect::from_min_size(egui::pos2(right - bw, y), egui::vec2(bw, 26.0));
                if !(installed && is_use) || !primary {
                    let r = btn.show_in(ui, ("tier-btn", t.key), br, 1.0);
                    if r.clicked() {
                        clicked_button = true;
                        if installed {
                            send_command(&format!("uninstall {}", t.key));
                            if is_use {
                                app.cfg.model_tier = "basic".into();
                            }
                        } else {
                            send_command(&format!("install {}", t.key));
                        }
                    }
                }
            }
            // download progress right under the model's name
            if downloading {
                let pr = Rect::from_min_size(egui::pos2(lx, rr.min.y + 62.0), egui::vec2(rr.width() - 120.0, 6.0));
                p.rect_filled(pr, 3, th.input_line);
                let f = app.status.install_progress.clamp(0.0, 1.0);
                p.rect_filled(Rect::from_min_size(pr.min, egui::vec2(pr.width() * f, 6.0)), 3, acc.fill);
                p.text(egui::pos2(lx, rr.min.y + 72.0), Align2::LEFT_TOP, &app.status.install_text, font(11.5), th.fg2);
                let mut cancel = Btn { text: "Cancel", fill: None, text_color: th.fg2, font: font(12.5), height: 26.0, pad: 10.0, stroke: Some(th.input_line) };
                cancel.height = 26.0;
                let cw = cancel.width(ui);
                if cancel.show_in(ui, ("cancel-dl", t.key), Rect::from_min_size(egui::pos2(right - cw, rr.min.y + 52.0), egui::vec2(cw, 26.0)), 1.0).clicked() {
                    clicked_button = true;
                    send_command("cancel-install");
                }
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
            }
            if resp.clicked() && !clicked_button {
                if installed {
                    app.cfg.model_tier = t.key.into();
                } else if !downloading {
                    send_command(&format!("install {}", t.key));
                    app.cfg.model_tier = t.key.into();
                }
            }
            ui.add_space(4.0);
        }
        if !app.status.install_error.is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new(format!("Download problem: {}", app.status.install_error)).font(font(12.5)).color(draw::hex(0xd8434b)));
        }
        if app.cfg.model_tier != "basic" && !engine::tier_installed(engine::tier(&in_use)) && app.status.install_tier.is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new("This model isn't downloaded yet. It downloads before the next set is made; until then the set is colour graded.").font(font(12.5)).color(th.fg2));
        }
    });
}

fn source_card(app: &mut App, ui: &mut egui::Ui, th: &Theme, acc: draw::Accent, width: f32) {
    if let Some(msg) = app.set.test.lock().unwrap().take() {
        app.set.test_msg = msg;
        app.set.testing = false;
    }
    if let Some((which, folder)) = app.set.picked_folder.lock().unwrap().take() {
        if which == "source" {
            app.cfg.custom_source = folder;
        } else {
            app.cfg.images_folder = folder;
        }
    }
    card(ui, th, "Where the daily picture comes from", width, |ui| {
        let cell_w = (ui.available_width() - 10.0) / 2.0;
        for row in sources::SOURCES.chunks(2) {
            ui.horizontal_top(|ui| {
                for (key, label) in row {
                    let on = app.cfg.source == *key;
                    let blurb = match *key {
                        "bing" => "A new photo every day from Bing",
                        "wikipedia" => "Wikipedia's featured picture",
                        "apod" => "NASA's astronomy picture",
                        _ => "A web address or a folder",
                    };
                    let h = if *key == "custom" && on { 150.0 } else { 74.0 };
                    let (r, resp) = ui.allocate_exact_size(egui::vec2(cell_w, h), Sense::click());
                    let hv = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
                    let p = ui.painter().clone();
                    if on {
                        draw::soft(&p, r.translate(egui::vec2(0.0, 3.0)), 12, draw::black(if th.dark { 0.3 } else { 0.10 }), 12.0);
                        p.rect_filled(r, 12, th.input);
                        p.rect_stroke(r, 12, Stroke::new(1.0_f32, th.input_line), egui::StrokeKind::Inside);
                    } else {
                        p.rect_stroke(r, 12, Stroke::new(1.0_f32, th.card_line), egui::StrokeKind::Inside);
                        p.rect_filled(r, 12, if th.dark { draw::white(0.04 * hv) } else { draw::black(0.025 * hv) });
                    }
                    // radio dot
                    let dc = egui::pos2(r.min.x + 20.0, r.min.y + 22.0);
                    p.circle_stroke(dc, 7.0, Stroke::new(1.5_f32, if on { acc.fill } else { th.input_line }));
                    if on {
                        p.circle_filled(dc, 4.0, acc.fill);
                    }
                    p.text(egui::pos2(r.min.x + 36.0, r.min.y + 22.0), Align2::LEFT_CENTER, *label, semi(14.0), th.fg);
                    p.text(egui::pos2(r.min.x + 36.0, r.min.y + 44.0), Align2::LEFT_CENTER, blurb, font(12.5), th.fg2);
                    if resp.clicked() {
                        app.cfg.source = key.to_string();
                        app.set.test_msg.clear();
                    }
                    if *key == "bing" && on {
                        // region, small, in the card's corner
                        let cr = Rect::from_min_size(egui::pos2(r.max.x - 150.0, r.min.y + 10.0), egui::vec2(140.0, 26.0));
                        let mut cui = ui.new_child(egui::UiBuilder::new().max_rect(cr).layout(egui::Layout::top_down(egui::Align::Min)));
                        let cur = MARKETS.iter().find(|(k, _)| *k == app.cfg.bing_market).map(|(_, l)| *l).unwrap_or("United States");
                        egui::ComboBox::from_id_salt("market").selected_text(cur).width(130.0).show_ui(&mut cui, |ui| {
                            for (k, l) in MARKETS {
                                ui.selectable_value(&mut app.cfg.bing_market, k.to_string(), *l);
                            }
                        });
                    }
                    if *key == "custom" && on {
                        let fr = Rect::from_min_size(egui::pos2(r.min.x + 14.0, r.min.y + 62.0), egui::vec2(r.width() - 28.0, 80.0));
                        let mut cui = ui.new_child(egui::UiBuilder::new().max_rect(fr).layout(egui::Layout::top_down(egui::Align::Min)));
                        cui.add(egui::TextEdit::singleline(&mut app.cfg.custom_source).hint_text("https://… or C:\\Pictures\\Wallpapers").desired_width(fr.width()));
                        cui.horizontal(|ui| {
                            if ui.button("Browse…").clicked() {
                                let slot = app.set.picked_folder.clone();
                                let start = app.cfg.custom_source.clone();
                                std::thread::spawn(move || {
                                    if let Some(f) = winsys::pick_folder(&start) {
                                        *slot.lock().unwrap() = Some(("source".into(), f));
                                    }
                                });
                            }
                            let test_label = if app.set.testing { "Testing…" } else { "Test it" };
                            if ui.add_enabled(!app.set.testing, egui::Button::new(test_label)).clicked() {
                                app.set.testing = true;
                                let slot = app.set.test.clone();
                                let cfg = app.cfg.clone();
                                let ctx = ui.ctx().clone();
                                std::thread::spawn(move || {
                                    let msg = match sources::test(&cfg, "custom") {
                                        Ok(m) => m,
                                        Err(e) => format!("Didn't work: {e:#}"),
                                    };
                                    *slot.lock().unwrap() = Some(msg);
                                    ctx.request_repaint();
                                });
                            }
                        });
                        if !app.set.test_msg.is_empty() {
                            cui.label(RichText::new(&app.set.test_msg).font(font(12.0)).color(th.fg2));
                        }
                    }
                }
            });
            ui.add_space(10.0);
        }
        ui.checkbox(&mut app.cfg.source_fallback, "If there's no picture today, use the next source");
    });
}

fn storage_card(app: &mut App, ui: &mut egui::Ui, th: &Theme, width: f32) {
    card(ui, th, "Saved wallpapers", width, |ui| {
        ui.label(RichText::new("Folder").color(th.fg2));
        ui.horizontal(|ui| {
            let mut shown = if app.cfg.images_folder.is_empty() { paths::default_images_dir().display().to_string() } else { app.cfg.images_folder.clone() };
            let r = ui.add(egui::TextEdit::singleline(&mut shown).desired_width(ui.available_width() - 176.0));
            if r.changed() {
                app.cfg.images_folder = shown;
            }
            if ui.button("Browse…").clicked() {
                let slot = app.set.picked_folder.clone();
                let start = paths::images_dir().display().to_string();
                std::thread::spawn(move || {
                    if let Some(f) = winsys::pick_folder(&start) {
                        *slot.lock().unwrap() = Some(("images".into(), f));
                    }
                });
            }
            if ui.button("Open").clicked() {
                let _ = std::fs::create_dir_all(paths::images_dir());
                winsys::open_folder(&paths::images_dir());
            }
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Keep").color(th.fg));
            // number box with up/down buttons
            let (r, _) = ui.allocate_exact_size(egui::vec2(84.0, 32.0), Sense::hover());
            let p = ui.painter().clone();
            p.rect_filled(r, 8, th.input);
            p.rect_stroke(r, 8, Stroke::new(1.0_f32, th.input_line), egui::StrokeKind::Inside);
            let tr = Rect::from_min_max(r.min, egui::pos2(r.max.x - 26.0, r.max.y));
            let mut txt = app.cfg.keep_days.to_string();
            let mut cui = ui.new_child(egui::UiBuilder::new().max_rect(tr.shrink2(egui::vec2(8.0, 4.0))).layout(egui::Layout::top_down(egui::Align::Min)));
            let te = cui.add(egui::TextEdit::singleline(&mut txt).frame(false).font(semi(15.0)).desired_width(tr.width() - 16.0));
            if te.changed() {
                if let Ok(n) = txt.trim().parse::<u32>() {
                    app.cfg.keep_days = n.clamp(1, 365);
                }
            }
            let up = Rect::from_min_max(egui::pos2(r.max.x - 26.0, r.min.y), egui::pos2(r.max.x, r.center().y));
            let down = Rect::from_min_max(egui::pos2(r.max.x - 26.0, r.center().y), r.max);
            p.line_segment([egui::pos2(up.min.x, r.min.y + 4.0), egui::pos2(up.min.x, r.max.y - 4.0)], Stroke::new(1.0_f32, th.input_line));
            for (rr, d, id) in [(up, 1i32, "keep-up"), (down, -1, "keep-down")] {
                let resp = ui.interact(rr, egui::Id::new(id), Sense::click());
                let hv = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.1);
                p.rect_filled(rr.shrink(2.0), 4, if th.dark { draw::white(0.1 * hv) } else { draw::black(0.06 * hv) });
                let c = rr.center();
                let s = if d > 0 { -1.0 } else { 1.0 };
                p.add(egui::Shape::line(vec![c + egui::vec2(-4.0, -2.0 * s), c + egui::vec2(0.0, 2.0 * s), c + egui::vec2(4.0, -2.0 * s)], Stroke::new(1.5_f32, th.fg2)));
                if resp.clicked() {
                    app.cfg.keep_days = (app.cfg.keep_days as i32 + d).clamp(1, 365) as u32;
                }
            }
            ui.label(RichText::new("days of wallpapers").color(th.fg));
        });
        ui.add_space(6.0);
        ui.checkbox(&mut app.cfg.auto_delete, "Delete older ones automatically");
    });
}

fn desktop_card(app: &mut App, ui: &mut egui::Ui, th: &Theme, acc: draw::Accent, width: f32) {
    card(ui, th, "Desktop & Windows", width, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Clock").color(th.fg));
            ui.add_space(8.0);
            if let Some(i) = segmented(ui, th, acc, "clock", &["24-hour", "12-hour"], if app.cfg.clock_12h { 1 } else { 0 }) {
                app.cfg.clock_12h = i == 1;
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Picture fit").color(th.fg));
            ui.add_space(8.0);
            let cur = FITS.iter().find(|(k, _)| *k == app.cfg.fit).map(|(_, l)| *l).unwrap_or("Fill");
            egui::ComboBox::from_id_salt("fit").selected_text(cur).width(120.0).show_ui(ui, |ui| {
                for (k, l) in FITS {
                    ui.selectable_value(&mut app.cfg.fit, k.to_string(), *l);
                }
            });
        });
        ui.add_space(6.0);
        ui.checkbox(&mut app.cfg.lock_screen, "Use the same wallpaper on the lock screen");
        if ui.checkbox(&mut app.cfg.run_at_startup, "Start with Windows").changed() {
            winsys::set_run_at_startup(app.cfg.run_at_startup);
        }
        ui.checkbox(&mut app.cfg.plugged_in_only, "Only run the AI while plugged in");
    });
}

fn location_card(app: &mut App, ui: &mut egui::Ui, th: &Theme, acc: draw::Accent, width: f32) {
    let done = app.set.lookup.lock().unwrap().take();
    if let Some(res) = done {
        app.set.looking_up = false;
        match res {
            Ok(place) => {
                app.cfg.latitude = Some(place.latitude);
                app.cfg.longitude = Some(place.longitude);
                app.cfg.place_name = place.name;
                app.cfg.zipcode = app.set.zip.trim().to_string();
                app.cfg.country = app.set.country.clone();
                app.cfg.custom_times.clear();
                app.set.lookup_msg.clear();
            }
            Err(e) => app.set.lookup_msg = e,
        }
    }
    card(ui, th, "Location", width, |ui| {
        ui.horizontal(|ui| {
            let cur = COUNTRIES.iter().find(|(k, _)| *k == app.set.country).map(|(_, l)| *l).unwrap_or("United States");
            egui::ComboBox::from_id_salt("country").selected_text(cur).width(150.0).show_ui(ui, |ui| {
                for (k, l) in COUNTRIES {
                    ui.selectable_value(&mut app.set.country, k.to_string(), *l);
                }
            });
            let r = ui.add(egui::TextEdit::singleline(&mut app.set.zip).hint_text("ZIP / postal code").desired_width(130.0));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let label = if app.set.looking_up { "Looking up…" } else { "Look up" };
            let btn = Btn::filled(label, acc.fill, acc.text);
            let w = btn.width(ui);
            let (br, _) = ui.allocate_exact_size(egui::vec2(w, 32.0), Sense::hover());
            let mut btn = btn;
            btn.height = 32.0;
            if (btn.show_in(ui, "lookup", br, 1.0).clicked() || enter) && !app.set.looking_up {
                app.set.looking_up = true;
                let slot = app.set.lookup.clone();
                let (zip, country) = (app.set.zip.clone(), app.set.country.clone());
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    *slot.lock().unwrap() = Some(geocode::lookup(&zip, &country).map_err(|e| format!("{e:#}")));
                    ctx.request_repaint();
                });
            }
        });
        ui.add_space(8.0);
        if !app.set.lookup_msg.is_empty() {
            ui.label(RichText::new(&app.set.lookup_msg).color(draw::hex(0xd8434b)));
        } else if app.cfg.latitude.is_some() {
            let sb = solar::sun_bounds(&app.cfg, Utc::now());
            let text = format!("{} · sunrise {} · sunset {}", app.cfg.place_name, app.cfg.clock(sb[1]), app.cfg.clock(sb[8]));
            ui.label(RichText::new(text).color(th.fg2));
        } else {
            ui.label(RichText::new("Enter your ZIP code so the times of day follow your sun.").color(th.fg2));
        }
        let _ = hm(0);
    });
}
