//! The main screen: today's wallpaper full-bleed, the phase name, the glass timeline with its
//! scrubber and edit mode, the past-week strip and the AI progress line.

use std::path::PathBuf;
use std::time::Instant;

use chrono::{Datelike, Local, Timelike, Utc};
use eframe::egui::{self, epaint, Align2, Color32, Rect, Sense, Shape, Stroke};

use super::draw::{self, Cover};
use super::images::Kind;
use super::{font, semi, App, Btn, DayEntry, Page};
use crate::daemon::send_command;
use crate::phases::{self, PHASES};
use crate::solar::{self, Bounds};
use crate::{bing, pipeline};

const FADE_SECS: f32 = 0.9;
const BAR_H: f32 = 56.0;
const SCRUB_W: f32 = 28.0;
/// The scrubber's name tag stays this long after it stops moving, then fades.
const TAG_HOLD: f32 = 0.75;
const TAG_FADE: f32 = 0.4;
/// A time squeezed narrower than this (minutes) offers to remove itself.
const SQUEEZE_MIN: u32 = 12;

#[derive(Default)]
struct Fade {
    cur: Option<PathBuf>,
    prev: Option<PathBuf>,
    start: Option<Instant>,
}

pub struct Overview {
    day: usize,
    view_min: Option<f32>,
    sel_shown: Option<f32>,
    dragging_sel: bool,
    last_move: Option<Instant>,
    editing: bool,
    drag_edge: Option<usize>,
    drag_moved: bool,
    draft: Option<Bounds>,
    anim_b: Option<[f32; 11]>,
    trash: Option<usize>,
    edit_time: Option<(usize, String)>,
    week_open: bool,
    fade: Fade,
    pulse: Option<(usize, Instant)>,
    hold_sent: Option<Option<PathBuf>>,
    made_cache: (Instant, Vec<bool>),
    last_frame: Option<Instant>,
}

impl Default for Overview {
    fn default() -> Self {
        Self {
            day: 0,
            view_min: None,
            sel_shown: None,
            dragging_sel: false,
            last_move: None,
            editing: false,
            drag_edge: None,
            drag_moved: false,
            draft: None,
            anim_b: None,
            trash: None,
            edit_time: None,
            week_open: false,
            fade: Fade::default(),
            pulse: None,
            hold_sent: None,
            made_cache: (Instant::now() - std::time::Duration::from_secs(10), vec![false; 11]),
            last_frame: None,
        }
    }
}

impl Overview {
    /// If the desktop is holding a picture picked earlier, open on it.
    pub fn init_from_status(&mut self, status: &crate::status::Status, days: &[DayEntry]) {
        if status.held.is_empty() {
            self.hold_sent = Some(None);
            return;
        }
        let held = PathBuf::from(&status.held);
        for (d, day) in days.iter().enumerate() {
            if held.parent() == Some(day.folder.as_path()) {
                let name = held.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if let Some(i) = PHASES.iter().position(|p| name.ends_with(&phases::file_name(p.key))) {
                    self.day = d;
                    self.view_min = Some(-1.0 - i as f32); // resolved to the phase's centre below
                }
            }
        }
        self.hold_sent = Some(Some(held));
    }
}

fn now_minutes() -> f32 {
    let n = Local::now();
    (n.hour() * 60 + n.minute()) as f32 + n.second() as f32 / 60.0
}

fn day_label(entry: &DayEntry, index: usize) -> String {
    if index == 0 {
        return "Today".into();
    }
    let name = entry.folder.file_name().and_then(|n| n.to_str()).unwrap_or("");
    match chrono::NaiveDate::parse_from_str(name, "%Y-%m-%d") {
        Ok(d) => {
            let today = Local::now().date_naive();
            if today.signed_duration_since(d).num_days() == 1 {
                "Yesterday".into()
            } else {
                format!("{}, {} {}", d.format("%a"), d.format("%b"), d.day())
            }
        }
        Err(_) => name.to_string(),
    }
}

/// Parse "7:30", "07:30", "7:30 PM" or "1930" into minutes.
pub fn parse_time(text: &str) -> Option<u32> {
    let t = text.trim().to_ascii_lowercase();
    let pm = t.ends_with("pm") || t.ends_with('p');
    let am = t.ends_with("am") || t.ends_with('a');
    let core: String = t.chars().filter(|c| c.is_ascii_digit() || *c == ':').collect();
    let (h, m) = match core.split_once(':') {
        Some((h, m)) => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        None if core.len() >= 3 => (core[..core.len() - 2].parse().ok()?, core[core.len() - 2..].parse().ok()?),
        None => (core.parse().ok()?, 0),
    };
    let h = match (am, pm) {
        (_, true) if h < 12 => h + 12,
        (true, _) if h == 12 => 0,
        _ => h,
    };
    (h <= 24 && m < 60).then_some((h * 60 + m).min(1440))
}

fn hidden_edge(removed: &[usize], k: usize) -> bool {
    (k >= 1 && removed.contains(&k)) || (removed.contains(&0) && (k == 0 || k == 10))
}

fn group_of(removed: &[usize], k: usize) -> (usize, usize) {
    let (mut lo, mut hi) = (k, k);
    while lo >= 1 && removed.contains(&lo) {
        lo -= 1;
    }
    while hi <= 9 && removed.contains(&(hi + 1)) {
        hi += 1;
    }
    (lo, hi)
}

fn squeezed_near(removed: &[usize], b: &Bounds, k: usize) -> Option<usize> {
    [k, (k + 1) % 11].into_iter().find(|&j| !removed.contains(&j) && solar::width_of(b, j) < SQUEEZE_MIN)
}

fn next_live_name(removed: &[usize], k: usize) -> &'static str {
    let mut j = (k + 1) % 11;
    while removed.contains(&j) && j != k {
        j = (j + 1) % 11;
    }
    PHASES[j].label
}

/// Restore some removed times: their edges go back to where the sun puts them.
fn restore(cfg: &mut crate::config::Config, sun: &Bounds, list: &[usize]) {
    let left: Vec<usize> = cfg.removed.iter().copied().filter(|j| !list.contains(j)).collect();
    if !cfg.custom_times.is_empty() {
        let mut nb: Bounds = <[u32; 11]>::try_from(cfg.custom_times.as_slice()).unwrap_or(*sun);
        for &j in list {
            if j == 0 {
                nb[0] = sun[0];
                nb[10] = sun[10];
            } else {
                nb[j - 1] = sun[j - 1];
                nb[j] = sun[j];
            }
        }
        for k in 1..=10 {
            if nb[k] < nb[k - 1] + 5 && !left.contains(&k) {
                nb[k] = (nb[k - 1] + 5).min(1440);
            }
        }
        for &j in &left {
            solar::collapse(&mut nb, j);
        }
        cfg.custom_times = nb.to_vec();
    }
    cfg.removed = left;
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let full = ui.max_rect();
    let w = full.width();
    let now_i = Instant::now();
    let dt = app.ov.last_frame.map(|t| now_i.duration_since(t).as_secs_f32()).unwrap_or(0.016).min(0.1);
    app.ov.last_frame = Some(now_i);
    let time = ctx.input(|i| i.time) as f32;
    let pointer = ctx.input(|i| i.pointer.hover_pos());

    if app.ov.day >= app.days.len().max(1) {
        app.ov.day = 0;
    }

    // ---- the timeline in use -------------------------------------------------------------
    let sun = solar::sun_bounds(&app.cfg, Utc::now());
    let b: Bounds = app.ov.draft.unwrap_or_else(|| solar::bounds(&app.cfg, Utc::now()));
    let removed = app.cfg.removed.clone();
    let anim = app.ov.anim_b.get_or_insert(b.map(|x| x as f32));
    let k = if app.ov.draft.is_some() { 1.0 } else { (dt * 9.0).min(1.0) };
    let mut moving = false;
    for i in 0..11 {
        let d = b[i] as f32 - anim[i];
        if d.abs() > 0.3 {
            moving = true;
        }
        anim[i] += d * k;
    }
    let ab = *anim;
    if moving {
        ctx.request_repaint();
    }

    let now_m = now_minutes();
    // A held picture from before this window opened: put the scrubber on that phase.
    if let Some(v) = app.ov.view_min {
        if v < 0.0 {
            let j = (-v - 1.0) as usize;
            app.ov.view_min = Some(solar::center_of(&b, j.min(10)));
        }
    }
    let sel_target = app.ov.view_min.unwrap_or(now_m);
    let shown = app.ov.sel_shown.get_or_insert(sel_target);
    if app.ov.dragging_sel || (sel_target - *shown).abs() > 720.0 {
        *shown = sel_target;
    } else {
        let d = sel_target - *shown;
        *shown += d * (dt * 11.0).min(1.0);
        if d.abs() > 0.5 {
            ctx.request_repaint();
        }
    }
    let sel_shown = *shown;
    let idx = solar::phase_at(&b, sel_target);
    let phase = &PHASES[idx];
    let live_idx = solar::phase_at(&b, now_m);
    let live = app.ov.view_min.is_none() && app.ov.day == 0;
    let acc = draw::accent(phase.key);

    // ---- which picture -------------------------------------------------------------------
    let day_folder = app.days.get(app.ov.day).map(|d| d.folder.clone());
    let path = day_folder.as_ref().map(|f| pipeline::image_for_day(f, phase.key));

    // Keep the desktop in step with what's picked here.
    if !app.ov.dragging_sel {
        let want = if live { None } else { path.clone() };
        if app.ov.hold_sent.as_ref() != Some(&want) {
            match &want {
                Some(p) => send_command(&format!("hold {}", p.display())),
                None => send_command("live"),
            }
            app.ov.hold_sent = Some(want);
        }
    }

    // Cross-fade: the new picture fades in over the old one, never through black.
    if let Some(p) = &path {
        if app.ov.fade.cur.as_ref() != Some(p) && app.imgs.get(p, Kind::Full).is_some() {
            app.ov.fade.prev = app.ov.fade.cur.take();
            app.ov.fade.cur = Some(p.clone());
            app.ov.fade.start = if app.ov.fade.prev.is_some() { Some(now_i) } else { None };
        }
    }
    let fade_t = app.ov.fade.start.map(|s| (now_i.duration_since(s).as_secs_f32() / FADE_SECS).min(1.0)).unwrap_or(1.0);
    if fade_t < 1.0 {
        ctx.request_repaint();
    }
    let painter = ui.painter().clone();
    let mut glass_src: Option<(egui::TextureId, Cover)> = None;
    let mut drew = false;
    if let Some(prev) = app.ov.fade.prev.clone() {
        if fade_t < 1.0 {
            if let Some(t) = app.imgs.get(&prev, Kind::Full) {
                let cover = Cover::new(full, t.size);
                painter.image(t.tex.id(), full, cover.uv, Color32::WHITE);
                drew = true;
            }
        }
    }
    if let Some(cur) = app.ov.fade.cur.clone() {
        if let Some(t) = app.imgs.get(&cur, Kind::Full) {
            let cover = Cover::new(full, t.size);
            let ease = fade_t * fade_t * (3.0 - 2.0 * fade_t);
            let a = if drew { ease } else { 1.0 };
            painter.image(t.tex.id(), full, cover.uv, draw::white(a));
            glass_src = t.blur.as_ref().map(|bt| (bt.id(), cover));
            drew = true;
        }
    }
    if !drew {
        // Nothing downloaded yet: a sky in the colours of the time of day.
        let top = draw::hex(draw::HORIZON[idx]);
        let bottom = draw::hex(draw::SKY[idx]);
        draw::vgradient(&painter, full, top, bottom);
    }

    // ---- a subtle vignette round the picture ---------------------------------------------
    {
        let inner = full.shrink2(egui::vec2(full.width() * 0.22, full.height() * 0.24));
        let mut m = epaint::Mesh::default();
        let edge = draw::black(0.34);
        let clear = draw::black(0.0);
        for p in [full.left_top(), full.right_top(), full.right_bottom(), full.left_bottom()] {
            m.colored_vertex(p, edge);
        }
        for p in [inner.left_top(), inner.right_top(), inner.right_bottom(), inner.left_bottom()] {
            m.colored_vertex(p, clear);
        }
        for i in 0..4u32 {
            let j = (i + 1) % 4;
            m.add_triangle(i, j, 4 + i);
            m.add_triangle(j, 4 + j, 4 + i);
        }
        painter.add(Shape::mesh(m));
    }

    // ---- bottom gradient so the bar sits on the picture ------------------------------------
    let horizon = draw::hex(draw::HORIZON[idx]);
    let grad = Rect::from_min_max(egui::pos2(full.min.x, full.max.y - 320.0), full.max);
    draw::vgradient_stops(&painter, grad, &[
        (0.0, draw::with_alpha(horizon, 0.0)),
        (0.45, draw::with_alpha(horizon, 0.38)),
        (1.0, draw::with_alpha(horizon, 0.82)),
    ]);
    // a lighter wash at the top for the header text
    draw::vgradient(&painter, Rect::from_min_max(full.min, egui::pos2(full.max.x, full.min.y + 200.0)), draw::black(0.38), draw::black(0.0));

    // ---- past week strip (top) ------------------------------------------------------------
    let week_t = ctx.animate_bool_with_time(egui::Id::new("week-open"), app.ov.week_open, 0.3);
    let panel_h = 200.0;
    if week_t > 0.001 {
        let pr = Rect::from_min_size(full.min - egui::vec2(0.0, panel_h * (1.0 - week_t)), egui::vec2(w, panel_h));
        draw::glass(&painter, pr, 0, glass_src, draw::black(0.5));
        painter.line_segment([pr.left_bottom(), pr.right_bottom()], Stroke::new(1.0_f32, draw::white(0.08)));
        week_strip(app, ui, pr, phase.key, week_t);
    }
    let week_btn_y = full.min.y + 12.0 + (panel_h + 2.0) * week_t;
    {
        let text = if app.ov.week_open { "Hide past week      " } else { "Past week      " };
        let mut btn = Btn::glass(text);
        btn.height = 30.0;
        btn.font = font(13.0);
        let bw = btn.width(ui);
        let r = Rect::from_min_size(egui::pos2(full.center().x - bw / 2.0, week_btn_y), egui::vec2(bw, 30.0));
        if btn.show_in(ui, "week-btn", r, 1.0).clicked() {
            app.ov.week_open = !app.ov.week_open;
        }
        // a small chevron that turns over when the strip is open
        let c = egui::pos2(r.max.x - 24.0, r.center().y);
        let dy = 3.0 * (1.0 - 2.0 * week_t);
        painter.add(Shape::line(vec![c + egui::vec2(-4.5, -dy), c + egui::vec2(0.0, dy), c + egui::vec2(4.5, -dy)], Stroke::new(1.6_f32, draw::white(0.9))));
    }

    // ---- header ---------------------------------------------------------------------------
    let hx = full.min.x + 40.0;
    let hy = full.min.y + 34.0 + panel_h * week_t;
    let place = if app.cfg.place_name.is_empty() { String::new() } else { format!(" · {}", app.cfg.place_name) };
    let title = app.days.get(app.ov.day).and_then(|d| d.info.as_ref()).map(bing::short_title).unwrap_or_default();
    let which = if app.ov.day == 0 { "Today's image".to_string() } else { format!("{}'s image", day_label(&app.days[app.ov.day], app.ov.day)) };
    draw::shadow_text(&painter, egui::pos2(hx, hy), Align2::LEFT_TOP, &format!("{which}{place}"), font(15.0), draw::white(0.85));
    if !title.is_empty() {
        draw::shadow_text(&painter, egui::pos2(hx, hy + 22.0), Align2::LEFT_TOP, &title, font(13.0), draw::white(0.7));
    }
    let name_rect = draw::shadow_text(&painter, egui::pos2(hx - 2.0, hy + 40.0), Align2::LEFT_TOP, phase.label, semi(46.0), Color32::WHITE);
    let (s0, e0) = if idx == 0 { (b[10], b[0]) } else { solar::span(&b, idx) };
    let range = format!("{} – {}", app.cfg.clock(s0), app.cfg.clock(e0));
    draw::shadow_text(&painter, egui::pos2(hx, name_rect.max.y + 4.0), Align2::LEFT_TOP, &range, font(16.0), draw::white(0.85));
    if app.ov.day > 0 {
        let r = Btn::glass("Back to today's image").show_at(ui, "back-today", egui::pos2(hx, name_rect.max.y + 50.0), 1.0);
        if r.clicked() {
            app.ov.day = 0;
        }
    }
    if app.cfg.latitude.is_none() {
        let msg = "Add your ZIP code in Settings so the times follow your sun";
        let r = Btn::filled(msg, draw::white(0.9), Color32::from_gray(30)).show_at(ui, "need-zip", egui::pos2(hx, name_rect.max.y + 50.0 + if app.ov.day > 0 { 46.0 } else { 0.0 }), 1.0);
        if r.clicked() {
            app.page = Page::Settings;
        }
    }

    // ---- side arrows (appear when the mouse comes near an edge) ----------------------------
    for left in [true, false] {
        let near = pointer.is_some_and(|p| full.contains(p) && if left { p.x < full.min.x + 150.0 } else { p.x > full.max.x - 150.0 } && p.y > full.min.y + 60.0 && p.y < full.max.y - 200.0);
        let t = ctx.animate_bool_with_time(egui::Id::new(("arrow", left)), near, 0.18);
        if t <= 0.01 {
            continue;
        }
        let cx = if left { full.min.x + 40.0 } else { full.max.x - 40.0 };
        let c = egui::pos2(cx, full.center().y - 40.0);
        let size = 44.0 * (0.7 + 0.3 * t);
        let r = Rect::from_center_size(c, egui::vec2(size, size));
        let resp = ui.interact(r, egui::Id::new(("arrow-btn", left)), Sense::click());
        let hv = ctx.animate_bool_with_time(resp.id, resp.hovered(), 0.12);
        draw::glass(&painter, r, (size / 2.0) as u8, glass_src, draw::black((0.35 - 0.1 * hv) * t));
        painter.circle_stroke(c, size / 2.0 - 0.5, Stroke::new(1.0_f32, draw::white(0.14 * t)));
        draw::chevron(&painter, c, 14.0, left, draw::white(t));
        if resp.clicked() {
            let d: i32 = if left { -1 } else { 1 };
            if app.ov.week_open {
                step_day(app, -d);
            } else {
                step_phase(app, &b, idx, live_idx, d);
            }
        }
    }
    if ctx.memory(|m| m.focused().is_none()) {
        let (l, r) = ctx.input(|i| (i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight)));
        if l {
            step_phase(app, &b, idx, live_idx, -1);
        }
        if r {
            step_phase(app, &b, idx, live_idx, 1);
        }
    }

    // ---- the glass timeline ----------------------------------------------------------------
    let bar = Rect::from_min_size(egui::pos2(full.min.x + 44.0, full.max.y - 150.0), egui::vec2(w - 44.0 - 108.0, BAR_H));
    let x_of = |m: f32| bar.min.x + m / 1440.0 * bar.width();
    let m_of = |x: f32| ((x - bar.min.x) / bar.width() * 1440.0).clamp(0.0, 1439.99);
    let editing = app.ov.editing;

    // which times of day are made for the day being viewed
    if app.ov.made_cache.0.elapsed().as_millis() > 800 {
        let made: Vec<bool> = PHASES.iter().map(|p| day_folder.as_ref().is_some_and(|f| f.join(phases::file_name(p.key)).exists())).collect();
        app.ov.made_cache = (Instant::now(), made);
    }
    let made = app.ov.made_cache.1.clone();
    let making_key = app.status.making.clone();

    let bar_resp = ui.interact(bar.expand2(egui::vec2(0.0, 10.0)), egui::Id::new("bar"), Sense::click_and_drag());
    let hover_m = pointer.filter(|p| bar.expand2(egui::vec2(0.0, 10.0)).contains(*p)).map(|p| m_of(p.x));
    let hover_seg = hover_m.map(|m| solar::phase_at(&b, m)).filter(|_| !editing && app.ov.drag_edge.is_none());

    // shadow + glass base
    draw::soft(&painter, bar.translate(egui::vec2(0.0, 8.0)).shrink2(egui::vec2(8.0, 0.0)), 18, draw::black(0.3), 26.0);
    draw::glass(&painter, bar, 18, glass_src, draw::black(0.30));

    // sky-coloured segments as one mesh with rounded ends (grey until made)
    {
        let grey = draw::hex(0x8a909c);
        let seg_color = |j: usize| -> Color32 {
            let base = draw::hex(draw::SKY[j]);
            let is_made = made.get(j).copied().unwrap_or(false) || app.ov.day > 0;
            if is_made {
                base
            } else if PHASES[j].key == making_key {
                let pulse = 0.5 + 0.5 * (time * 3.0).sin();
                draw::lerp_color(grey, base, 0.25 + 0.35 * pulse)
            } else {
                grey
            }
        };
        if !making_key.is_empty() {
            ctx.request_repaint();
        }
        let color_at = |m: f32| -> Color32 {
            let j = solar::phase_at(&ab_bounds(&ab), m);
            let c = seg_color(j);
            // blend softly into the neighbours over a few minutes
            let (s, e) = seg_span_f(&ab, j, m);
            let blend = 14.0;
            if m - s < blend {
                let pj = solar::phase_at(&ab_bounds(&ab), (s - 1.0).rem_euclid(1440.0));
                return draw::lerp_color(seg_color(pj), c, 0.5 + 0.5 * (m - s) / blend);
            }
            if e - m < blend {
                let nj = solar::phase_at(&ab_bounds(&ab), (e + 0.5).rem_euclid(1440.0));
                return draw::lerp_color(seg_color(nj), c, 0.5 + 0.5 * (e - m) / blend);
            }
            c
        };
        let radius = 18.0;
        let mut mesh = epaint::Mesh::default();
        let steps = (bar.width() / 3.0) as usize;
        for i in 0..=steps {
            let x = bar.min.x + bar.width() * i as f32 / steps as f32;
            let dx = (x - bar.min.x).min(bar.max.x - x);
            let inset = if dx < radius { radius - (radius * radius - (radius - dx).powi(2)).max(0.0).sqrt() } else { 0.0 };
            let c = draw::with_alpha(draw::lerp_color(color_at(m_of(x)), Color32::BLACK, 0.18), 0.42);
            let top_c = draw::lerp_color(c, draw::white(c.a() as f32 / 255.0), 0.06);
            let base = mesh.vertices.len() as u32;
            mesh.colored_vertex(egui::pos2(x, bar.min.y + inset), top_c);
            mesh.colored_vertex(egui::pos2(x, bar.max.y - inset), c);
            if i > 0 {
                mesh.add_triangle(base - 2, base - 1, base);
                mesh.add_triangle(base - 1, base, base + 1);
            }
        }
        painter.add(Shape::mesh(mesh));
    }
    // top sheen and edge
    painter.rect_stroke(bar, 18, Stroke::new(1.0_f32, draw::white(0.14)), egui::StrokeKind::Inside);
    // thin dividers
    for kk in 0..11 {
        let x = x_of(ab[kk]);
        if x > bar.min.x + 6.0 && x < bar.max.x - 6.0 && !(editing && !hidden_edge(&removed, kk)) {
            painter.line_segment([egui::pos2(x, bar.min.y + 8.0), egui::pos2(x, bar.max.y - 8.0)], Stroke::new(1.0_f32, draw::white(0.10)));
        }
    }

    // hover glow and click pulse (not in edit mode)
    if let Some(j) = hover_seg {
        for (s, e) in seg_pieces(&ab, j) {
            let r = Rect::from_min_max(egui::pos2(x_of(s), bar.min.y), egui::pos2(x_of(e), bar.max.y));
            let t = ctx.animate_bool_with_time(egui::Id::new(("seg-hover", j)), true, 0.15);
            draw::soft(&painter, Rect::from_min_max(egui::pos2(r.min.x + 6.0, r.max.y - 6.0), egui::pos2(r.max.x - 6.0, r.max.y + 6.0)), 8, draw::white(0.07 * t), 18.0);
            painter.rect_filled(r.intersect(bar.shrink2(egui::vec2(2.0, 1.0))), 6, draw::white(0.035 * t));
        }
    }
    if let Some((j, at)) = app.ov.pulse {
        let t = now_i.duration_since(at).as_secs_f32() / 0.45;
        if t < 1.0 {
            for (s, e) in seg_pieces(&ab, j) {
                let r = Rect::from_min_max(egui::pos2(x_of(s), bar.min.y), egui::pos2(x_of(e), bar.max.y)).intersect(bar);
                painter.rect_filled(r.expand(6.0 * t), 8, draw::white(0.08 * (1.0 - t)));
            }
            ctx.request_repaint();
        } else {
            app.ov.pulse = None;
        }
    }

    // icons in each segment (fade when narrow; hop onto the scrubber when it's over them)
    for (j, p) in PHASES.iter().enumerate() {
        let wpx = solar::width_of(&ab_bounds(&ab), j) as f32 / 1440.0 * bar.width();
        let c = solar::center_of(&ab_bounds(&ab), j);
        let under = !editing && j == idx;
        let fits = wpx > 34.0;
        let t = ctx.animate_bool_with_time(egui::Id::new(("seg-icon", j)), fits && !under, 0.25);
        if t < 0.02 {
            continue;
        }
        let lift = if hover_seg == Some(j) { ctx.animate_bool_with_time(egui::Id::new(("lift", j)), true, 0.15) * 2.0 } else { 0.0 };
        let scale = 0.35 + 0.65 * t;
        let ctr = egui::pos2(x_of(c), bar.center().y - lift + (1.0 - t) * 6.0);
        draw::phase_icon(&painter, p.key, ctr + egui::vec2(0.0, 1.0), 20.0 * scale, draw::black(0.25 * t));
        draw::phase_icon(&painter, p.key, ctr, 20.0 * scale, draw::white(0.78 * t));
    }

    // "now" line
    {
        let x = x_of(now_m);
        painter.line_segment([egui::pos2(x, bar.min.y - 6.0), egui::pos2(x, bar.max.y + 6.0)], Stroke::new(1.5_f32, draw::white(0.7)));
        painter.circle_filled(egui::pos2(x, bar.min.y - 7.0), 2.5, draw::white(0.8));
    }

    // ---- interaction with the bar ---------------------------------------------------------
    if !editing {
        if bar_resp.drag_started() {
            app.ov.dragging_sel = true;
        }
        if app.ov.dragging_sel {
            if let Some(p) = bar_resp.interact_pointer_pos() {
                app.ov.view_min = Some(m_of(p.x));
                app.ov.day = app.ov.day.min(app.days.len().saturating_sub(1));
                app.ov.last_move = Some(now_i);
            }
        }
        if bar_resp.drag_stopped() {
            app.ov.dragging_sel = false;
            app.ov.last_move = Some(now_i);
        }
        if bar_resp.clicked() {
            if let Some(p) = bar_resp.interact_pointer_pos() {
                let m = m_of(p.x);
                app.ov.view_min = Some(m);
                app.ov.pulse = Some((solar::phase_at(&b, m), now_i));
                app.ov.last_move = Some(now_i);
            }
        }
    } else if bar_resp.secondary_clicked() || bar_resp.clicked() {
        if let Some(p) = bar_resp.interact_pointer_pos() {
            let j = solar::phase_at(&b, m_of(p.x));
            if bar_resp.secondary_clicked() && solar::width_of(&b, j) > 0 {
                app.ov.trash = Some(j);
                app.ov.edit_time = None;
            } else {
                app.ov.trash = None;
                app.ov.edit_time = None;
            }
        }
    }
    if !editing && bar_resp.secondary_clicked() {
        // Right-click outside edit mode: open edit mode on that time.
        if let Some(p) = bar_resp.interact_pointer_pos() {
            let j = solar::phase_at(&b, m_of(p.x));
            app.ov.editing = true;
            app.ov.trash = Some(j);
        }
    }

    // ---- scrubber ---------------------------------------------------------------------------
    let edit_t = ctx.animate_bool_with_time(egui::Id::new("edit-mode"), editing, 0.2);
    if edit_t < 0.99 {
        let a = 1.0 - edit_t;
        let x = x_of(sel_shown);
        let r = Rect::from_center_size(egui::pos2(x, bar.center().y), egui::vec2(SCRUB_W, BAR_H + 16.0));
        draw::soft(&painter, r.translate(egui::vec2(0.0, 4.0)), 11, draw::black(0.35 * a), 12.0);
        draw::glass(&painter, r, 11, glass_src, draw::black(0.25 * a));
        painter.rect_filled(r, 11, draw::with_alpha(draw::hex(draw::SKY[idx]), 0.30 * a));
        draw::vgradient(&painter, Rect::from_min_max(r.min + egui::vec2(3.0, 2.0), egui::pos2(r.max.x - 3.0, r.min.y + 18.0)), draw::white(0.08 * a), draw::white(0.0));
        painter.rect_stroke(r, 11, Stroke::new(1.0_f32, draw::white(0.55 * a)), egui::StrokeKind::Inside);
        painter.rect_stroke(r.expand(1.0), 12, Stroke::new(1.0_f32, draw::with_alpha(acc.ring, 0.25 * a)), egui::StrokeKind::Outside);
        for (j, p) in PHASES.iter().enumerate() {
            let t = ctx.animate_bool_with_time(egui::Id::new(("scrub-icon", j)), j == idx, 0.25);
            if t > 0.02 {
                let sz = 18.0 * (0.35 + 0.65 * t);
                draw::phase_icon(&painter, p.key, r.center() + egui::vec2(0.0, 1.0), sz, draw::black(0.35 * t * a));
                draw::phase_icon(&painter, p.key, r.center(), sz, draw::white(t * a));
            }
        }
        // balloon while dragging; name tag that fades after it stops moving
        if app.ov.dragging_sel {
            let txt = app.cfg.clock(sel_target as u32);
            let (ss, ee) = if idx == 0 { (b[10], b[0]) } else { solar::span(&b, idx) };
            let sub = format!("{} · {}–{}", phase.label, app.cfg.clock(ss), app.cfg.clock(ee));
            let g1 = painter.layout_no_wrap(txt.clone(), semi(20.0), Color32::WHITE);
            let g2 = painter.layout_no_wrap(sub.clone(), font(12.5), Color32::WHITE);
            let bw = g1.size().x.max(g2.size().x) + 28.0;
            let br = Rect::from_center_size(egui::pos2(x.clamp(bar.min.x + bw / 2.0, bar.max.x - bw / 2.0), bar.min.y - 52.0), egui::vec2(bw, 56.0));
            draw::soft(&painter, br.translate(egui::vec2(0.0, 6.0)), 14, draw::black(0.35), 18.0);
            draw::glass(&painter, br, 14, glass_src, draw::black(0.5));
            painter.rect_stroke(br, 14, Stroke::new(1.0_f32, draw::white(0.12)), egui::StrokeKind::Inside);
            painter.text(br.center_top() + egui::vec2(0.0, 8.0), Align2::CENTER_TOP, txt, semi(20.0), Color32::WHITE);
            painter.text(br.center_bottom() - egui::vec2(0.0, 8.0), Align2::CENTER_BOTTOM, sub, font(12.5), draw::white(0.85));
        } else if let Some(lm) = app.ov.last_move {
            let since = now_i.duration_since(lm).as_secs_f32();
            let ta = if since < TAG_HOLD { 1.0 } else { 1.0 - (since - TAG_HOLD) / TAG_FADE };
            if ta > 0.0 {
                let txt = format!("{} · {}", phase.label, app.cfg.clock(sel_target as u32));
                let g = painter.layout_no_wrap(txt.clone(), semi(13.0), acc.text);
                let tw = g.size().x + 22.0;
                let tr = Rect::from_center_size(egui::pos2(x.clamp(bar.min.x + tw / 2.0, bar.max.x - tw / 2.0), bar.min.y - 26.0), egui::vec2(tw, 26.0));
                draw::soft(&painter, tr.translate(egui::vec2(0.0, 3.0)), 13, draw::black(0.3 * ta * a), 10.0);
                painter.rect_filled(tr, 13, draw::with_alpha(acc.fill, ta * a));
                painter.text(tr.center(), Align2::CENTER_CENTER, txt, semi(13.0), draw::with_alpha(acc.text, ta * a));
                ctx.request_repaint();
            }
        }
    }

    // ---- edit mode: handles, typed times, trash balloon ------------------------------------
    if editing {
        let breathe = 0.5 + 0.5 * (time * 2.2).sin();
        ctx.request_repaint();
        for kk in 0..11 {
            if hidden_edge(&removed, kk) {
                continue;
            }
            let x = x_of(ab[kk]);
            let hr = Rect::from_center_size(egui::pos2(x, bar.center().y), egui::vec2(8.0, BAR_H + 14.0));
            let hit = ui.interact(hr.expand2(egui::vec2(6.0, 0.0)), egui::Id::new(("edge", kk)), Sense::click_and_drag());
            let active = app.ov.drag_edge == Some(kk);
            let hv = ctx.animate_bool_with_time(hit.id, hit.hovered() || active, 0.12);
            draw::soft(&painter, hr.expand(2.0), 6, draw::with_alpha(acc.ring, (0.10 + 0.15 * breathe) * (0.6 + 0.4 * hv)), 10.0);
            painter.rect_filled(hr, 4, draw::white(0.75 + 0.2 * hv));
            painter.rect_stroke(hr, 4, Stroke::new(1.0_f32, draw::black(0.25)), egui::StrokeKind::Outside);
            for dy in [-4.0, 0.0, 4.0] {
                painter.line_segment([egui::pos2(x - 2.0, hr.center().y + dy), egui::pos2(x + 2.0, hr.center().y + dy)], Stroke::new(1.0_f32, draw::black(0.35)));
            }
            if hit.hovered() && app.ov.drag_edge.is_none() {
                hit.clone().on_hover_text(format!("{} starts at {}", next_live_name(&removed, kk), app.cfg.clock(b[kk])));
                ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            if hit.drag_started() {
                app.ov.drag_edge = Some(kk);
                app.ov.drag_moved = false;
                app.ov.trash = None;
                app.ov.edit_time = None;
                app.ov.draft = Some(b);
            }
            if active && hit.dragged() {
                if let Some(p) = hit.interact_pointer_pos() {
                    if hit.drag_delta().x.abs() > 0.0 || app.ov.drag_moved {
                        app.ov.drag_moved = true;
                        let m = ((m_of(p.x) / 5.0).round() * 5.0) as u32;
                        let mut nb = app.ov.draft.unwrap_or(b);
                        let (lo, hi) = group_of(&removed, kk);
                        let min = if lo == 0 { 0 } else { nb[lo - 1] };
                        let max = if hi == 10 { 1440 } else { nb[hi + 1] };
                        for e in lo..=hi {
                            nb[e] = m.clamp(min, max);
                        }
                        app.ov.draft = Some(nb);
                    }
                }
            }
            if active && hit.drag_stopped() {
                let nb = app.ov.draft.take().unwrap_or(b);
                app.ov.drag_edge = None;
                if app.ov.drag_moved {
                    app.cfg.custom_times = nb.to_vec();
                    if let Some(j) = squeezed_near(&removed, &nb, kk) {
                        app.ov.trash = Some(j);
                    }
                }
            }
            if hit.clicked() {
                app.ov.edit_time = Some((kk, app.cfg.clock(b[kk])));
                app.ov.trash = None;
            }
        }
        // live squeeze warning while dragging
        let squeeze = app.ov.drag_edge.and_then(|kk| squeezed_near(&removed, &b, kk));
        let trash = squeeze.or(app.ov.trash);
        if let Some(j) = trash {
            trash_balloon(app, ui, &bar, &b, &sun, j, squeeze.is_some(), glass_src);
        }
        if let Some((kk, mut text)) = app.ov.edit_time.take() {
            let x = x_of(b[kk] as f32);
            let br = Rect::from_center_size(egui::pos2(x.clamp(bar.min.x + 120.0, bar.max.x - 120.0), bar.min.y - 54.0), egui::vec2(240.0, 60.0));
            draw::soft(&painter, br.translate(egui::vec2(0.0, 6.0)), 14, draw::black(0.35), 18.0);
            draw::glass(&painter, br, 14, glass_src, draw::black(0.55));
            painter.rect_stroke(br, 14, Stroke::new(1.0_f32, draw::white(0.12)), egui::StrokeKind::Inside);
            painter.text(br.left_top() + egui::vec2(14.0, 9.0), Align2::LEFT_TOP, format!("{} starts at", next_live_name(&removed, kk)), font(12.5), draw::white(0.85));
            let er = Rect::from_min_size(br.left_top() + egui::vec2(14.0, 28.0), egui::vec2(110.0, 24.0));
            let te = ui.put(er, egui::TextEdit::singleline(&mut text).font(semi(15.0)).desired_width(110.0));
            te.request_focus();
            let ok = Btn::filled("Set", acc.fill, acc.text).show_in(ui, "time-set", Rect::from_min_size(br.left_top() + egui::vec2(134.0, 27.0), egui::vec2(46.0, 26.0)), 1.0);
            let cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
            let enter = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ok.clicked() || enter {
                if let Some(m) = parse_time(&text) {
                    let mut nb = b;
                    let (lo, hi) = group_of(&removed, kk);
                    let min = if lo == 0 { 0 } else { nb[lo - 1] };
                    let max = if hi == 10 { 1440 } else { nb[hi + 1] };
                    for e in lo..=hi {
                        nb[e] = m.clamp(min, max);
                    }
                    app.cfg.custom_times = nb.to_vec();
                    if let Some(j) = squeezed_near(&removed, &nb, kk) {
                        app.ov.trash = Some(j);
                    }
                }
            } else if !cancel && !(te.lost_focus() && !ok.hovered()) {
                app.ov.edit_time = Some((kk, text));
            }
        }
    }

    // ---- pencil and gear -------------------------------------------------------------------
    let pen_c = egui::pos2(full.max.x - 62.0, bar.center().y);
    let gear_c = egui::pos2(full.max.x - 62.0, bar.center().y + 56.0);
    for (which, c) in [("pencil", pen_c), ("gear", gear_c)] {
        let r = Rect::from_center_size(c, egui::vec2(44.0, 44.0));
        let resp = ui.interact(r, egui::Id::new(which), Sense::click());
        let hv = ctx.animate_bool_with_time(resp.id, resp.hovered(), 0.12);
        let on = which == "pencil" && editing;
        if on {
            painter.circle_filled(c, 22.0, acc.fill);
        } else {
            draw::glass(&painter, r, 22, glass_src, draw::black(0.32 - 0.1 * hv));
        }
        painter.circle_stroke(c, 21.5, Stroke::new(1.0_f32, draw::white(0.14)));
        let col = if on { acc.text } else { Color32::WHITE };
        if which == "pencil" {
            draw::pencil(&painter, c, 20.0, col);
        } else {
            draw::gear(&painter, c, 20.0, col);
        }
        let tip = if which == "pencil" { if editing { "Done editing" } else { "Edit the times of day" } } else { "Settings" };
        let resp = resp.on_hover_text(tip);
        if resp.clicked() {
            if which == "pencil" {
                app.ov.editing = !app.ov.editing;
                app.ov.trash = None;
                app.ov.edit_time = None;
            } else {
                app.page = Page::Settings;
            }
        }
    }

    // ---- status row under the bar ----------------------------------------------------------
    let row_y = bar.max.y + 30.0;
    let mut x = bar.min.x;
    if live {
        let txt = "Live · following the sun";
        let g = painter.layout_no_wrap(txt.into(), font(13.5), Color32::WHITE);
        let r = Rect::from_min_size(egui::pos2(x, row_y - 16.0), egui::vec2(g.size().x + 40.0, 32.0));
        draw::glass(&painter, r, 16, glass_src, draw::black(0.32));
        painter.rect_stroke(r, 16, Stroke::new(1.0_f32, draw::white(0.12)), egui::StrokeKind::Inside);
        let pulse = 0.6 + 0.4 * (time * 2.0).sin();
        painter.circle_filled(egui::pos2(r.min.x + 16.0, r.center().y), 4.0, draw::with_alpha(draw::hex(0x5ee08a), pulse));
        painter.text(egui::pos2(r.min.x + 28.0, r.center().y), Align2::LEFT_CENTER, txt, font(13.5), Color32::WHITE);
        x = r.max.x + 10.0;
    } else {
        let resp = Btn::filled("Back to live time", acc.fill, acc.text).show_at(ui, "back-live", egui::pos2(x, row_y), 1.0);
        x = resp.rect.max.x + 10.0;
        if resp.clicked() {
            app.ov.view_min = None;
            app.ov.day = 0;
            app.ov.last_move = Some(now_i);
        }
    }
    if editing {
        if !removed.is_empty() {
            let label = format!("Restore removed times ({})", removed.len());
            let resp = Btn::glass(&label).show_at(ui, "restore", egui::pos2(x, row_y), 1.0);
            x = resp.rect.max.x + 10.0;
            restore_list(app, ui, &resp, &sun, glass_src);
            if resp.clicked() {
                let all = app.cfg.removed.clone();
                restore(&mut app.cfg, &sun, &all);
            }
        }
        let edited = !app.cfg.custom_times.is_empty() && solar::bounds(&app.cfg, Utc::now()) != solar::sun_bounds_with_removed(&app.cfg, Utc::now());
        if edited {
            let resp = Btn::filled("Match the sun again", draw::hex(0x3cc4b4), draw::hex(0x06201c)).show_at(ui, "match-sun", egui::pos2(x, row_y), 1.0);
            x = resp.rect.max.x + 10.0;
            if resp.clicked() {
                app.cfg.custom_times.clear();
            }
        }
    }
    // progress line + Pause / Remake on the right
    let total = PHASES.len() - removed.iter().filter(|j| **j < 11).count();
    let today_made = app.days.first().map(|d| PHASES.iter().enumerate().filter(|(j, p)| !removed.contains(j) && d.folder.join(phases::file_name(p.key)).exists()).count()).unwrap_or(0);
    let st = &app.status;
    let text = if st.busy && !st.making.is_empty() {
        let label = phases::by_key(&st.making).map(|p| p.label).unwrap_or("");
        let eta = st.eta_minutes.map(|m| format!(" · about {m} min left")).unwrap_or_default();
        format!("Making {label} · {today_made} of {total} made{eta}")
    } else if st.busy {
        st.activity.clone()
    } else if app.cfg.ai_paused {
        format!("Paused · {today_made} of {total} made")
    } else if st.waiting_for_power {
        format!("Waiting for the charger · {today_made} of {total} made")
    } else if !app.days.is_empty() && today_made >= total {
        "All wallpapers ready for today".to_string()
    } else if !st.last_error.is_empty() {
        st.last_error.lines().next().unwrap_or("").chars().take(110).collect()
    } else if app.cfg.run_mode == "time" {
        format!("New wallpapers are made at {}", app.cfg.clock(solar::parse_hhmm(&app.cfg.run_at).map(|t| (t.hour() * 60 + t.minute()) as u32).unwrap_or(240)))
    } else {
        "Waiting for today's picture".to_string()
    };
    let right_edge = bar.max.x;
    let mut rx = right_edge;
    let remake = Btn::glass("Remake today's set");
    let rw = remake.width(ui);
    if !app.days.is_empty() {
        let r = remake.show_at(ui, "remake", egui::pos2(rx - rw, row_y), 1.0);
        if r.clicked() {
            app.cfg.ai_paused = false;
            send_command("regenerate");
        }
        rx -= rw + 10.0;
    }
    if st.busy || app.cfg.ai_paused {
        let label = if app.cfg.ai_paused { "Resume" } else { "Pause" };
        let btn = Btn::glass(label);
        let bw = btn.width(ui);
        if btn.show_at(ui, "pause", egui::pos2(rx - bw, row_y), 1.0).clicked() {
            app.cfg.ai_paused = !app.cfg.ai_paused;
        }
        rx -= bw + 10.0;
    }
    let avail = (rx - x - 16.0).max(40.0);
    let g = painter.layout(text, font(13.5), draw::white(0.88), avail);
    painter.galley(egui::pos2(rx - 14.0 - g.size().x, row_y - g.size().y / 2.0), g, Color32::WHITE);
}

fn ab_bounds(ab: &[f32; 11]) -> Bounds {
    ab.map(|x| x.round().clamp(0.0, 1440.0) as u32)
}

/// Start and end (as floats) of the segment holding `m`.
fn seg_span_f(ab: &[f32; 11], j: usize, m: f32) -> (f32, f32) {
    if j == 0 {
        if m >= ab[10] {
            (ab[10], 1440.0 + ab[0])
        } else {
            (ab[10] - 1440.0, ab[0])
        }
    } else if j == 10 {
        (ab[9], ab[10])
    } else {
        (ab[j - 1], ab[j])
    }
}

/// The piece(s) of the bar a time of day covers (midnight is at both ends).
fn seg_pieces(ab: &[f32; 11], j: usize) -> Vec<(f32, f32)> {
    match j {
        0 => vec![(0.0, ab[0]), (ab[10], 1440.0)],
        10 => vec![(ab[9], ab[10])],
        _ => vec![(ab[j - 1], ab[j])],
    }
    .into_iter()
    .filter(|(s, e)| e - s > 0.1)
    .collect()
}

fn step_phase(app: &mut App, b: &Bounds, idx: usize, live_idx: usize, d: i32) {
    let live: Vec<usize> = (0..11).filter(|j| !app.cfg.removed.contains(j) && solar::width_of(b, *j) > 0).collect();
    if live.is_empty() {
        return;
    }
    let pos = live.iter().position(|j| *j == idx).unwrap_or(0) as i32;
    let j = live[((pos + d).rem_euclid(live.len() as i32)) as usize];
    app.ov.view_min = if j == live_idx && app.ov.day == 0 { None } else { Some(solar::center_of(b, j)) };
    app.ov.last_move = Some(Instant::now());
}

fn step_day(app: &mut App, d: i32) {
    let n = app.days.len() as i32;
    if n == 0 {
        return;
    }
    app.ov.day = (app.ov.day as i32 + d).clamp(0, n - 1) as usize;
}

/// The past-week strip: oldest on the left, today on the right, the viewed day centred and
/// enlarged like a dock.
fn week_strip(app: &mut App, ui: &mut egui::Ui, panel: Rect, phase_key: &str, alpha: f32) {
    let ctx = ui.ctx().clone();
    let n = app.days.len();
    if n == 0 {
        ui.painter().text(panel.center(), Align2::CENTER_CENTER, "No pictures yet", font(15.0), draw::white(0.8 * alpha));
        return;
    }
    // strip position: index from the left (oldest = 0)
    let active_left = (n - 1 - app.ov.day) as f32;
    let pos = ctx.animate_value_with_time(egui::Id::new("week-pos"), active_left, 0.35);
    let (tw, th) = (150.0, 84.0);
    let spacing = 182.0;
    let cy = panel.min.y + 92.0;
    let painter = ui.painter().clone();
    let mut order: Vec<usize> = (0..n).collect();
    // draw far ones first so the active one sits on top
    order.sort_by(|a, b| ((*b as f32 - pos).abs()).total_cmp(&(*a as f32 - pos).abs()));
    let mut clicked: Option<usize> = None;
    for i in order {
        let dist = (i as f32 - pos).abs();
        let scale = if dist < 1.0 { 1.32 - 0.22 * dist } else { (1.1 - 0.1 * (dist - 1.0)).max(0.95) };
        let x = panel.center().x + (i as f32 - pos) * spacing;
        if x < panel.min.x - tw || x > panel.max.x + tw {
            continue;
        }
        let r = Rect::from_center_size(egui::pos2(x, cy), egui::vec2(tw * scale, th * scale));
        let day_idx = n - 1 - i;
        let folder = app.days[day_idx].folder.clone();
        let thumb = {
            let t = folder.join(pipeline::thumb_name(phase_key));
            if t.exists() { t } else { pipeline::image_for_day(&folder, phase_key) }
        };
        let resp = ui.interact(r, egui::Id::new(("day", day_idx)), Sense::click());
        let hv = ctx.animate_bool_with_time(resp.id, resp.hovered(), 0.12);
        draw::soft(&painter, r.translate(egui::vec2(0.0, 6.0)), 10, draw::black(0.45 * alpha), 16.0);
        if let Some(t) = app.imgs.get(&thumb, Kind::Thumb) {
            let cover = Cover::new(r, t.size);
            painter.add(epaint::RectShape::filled(r, 10, draw::white(alpha)).with_texture(t.tex.id(), cover.uv));
        } else {
            painter.rect_filled(r, 10, draw::white(0.12 * alpha));
        }
        let active = day_idx == app.ov.day;
        painter.rect_stroke(r, 10, Stroke::new(if active { 2.0_f32 } else { 1.0 }, draw::white((if active { 0.85 } else { 0.15 + 0.25 * hv }) * alpha)), egui::StrokeKind::Outside);
        let label = day_label(&app.days[day_idx], day_idx);
        painter.text(egui::pos2(r.center().x, r.max.y + 8.0), Align2::CENTER_TOP, label, if active { semi(13.0) } else { font(12.5) }, draw::white((if active { 1.0 } else { 0.75 }) * alpha));
        if resp.clicked() {
            clicked = Some(day_idx);
        }
    }
    if let Some(d) = clicked {
        app.ov.day = d;
    }
    if app.ov.day > 0 {
        let btn = Btn::filled("Jump to today", draw::white(0.92), Color32::from_gray(25));
        let bw = btn.width(ui);
        let r = Rect::from_min_size(egui::pos2(panel.center().x - bw / 2.0, panel.min.y + 10.0), egui::vec2(bw, 28.0));
        let mut btn = btn;
        btn.height = 28.0;
        btn.font = semi(12.5);
        if btn.show_in(ui, "jump-today", r, alpha).clicked() {
            app.ov.day = 0;
        }
    }
}

/// The red "Skip X every day?" balloon.
#[allow(clippy::too_many_arguments)]
fn trash_balloon(app: &mut App, ui: &mut egui::Ui, bar: &Rect, b: &Bounds, _sun: &Bounds, j: usize, live_squeeze: bool, glass_src: Option<(egui::TextureId, Cover)>) {
    let painter = ui.painter().clone();
    let x = bar.min.x + solar::center_of(b, j) / 1440.0 * bar.width();
    let bw = 300.0;
    let br = Rect::from_center_size(egui::pos2(x.clamp(bar.min.x + bw / 2.0, bar.max.x - bw / 2.0), bar.min.y - 66.0), egui::vec2(bw, if live_squeeze { 46.0 } else { 84.0 }));
    let red = draw::hex(0xd8434b);
    draw::soft(&painter, br.translate(egui::vec2(0.0, 6.0)), 14, draw::black(0.4), 18.0);
    draw::glass(&painter, br, 14, glass_src, draw::with_alpha(red, 0.92));
    painter.rect_stroke(br, 14, Stroke::new(1.0_f32, draw::white(0.15)), egui::StrokeKind::Inside);
    // little pointer
    let tip = egui::pos2(x, br.max.y + 8.0);
    painter.add(Shape::convex_polygon(vec![egui::pos2(x - 8.0, br.max.y), egui::pos2(x + 8.0, br.max.y), tip], draw::with_alpha(red, 0.92), Stroke::NONE));
    draw::trash(&painter, br.left_top() + egui::vec2(24.0, 23.0), 20.0, Color32::WHITE);
    painter.text(br.left_top() + egui::vec2(44.0, 23.0), Align2::LEFT_CENTER, format!("Skip {} every day?", PHASES[j].label), semi(15.0), Color32::WHITE);
    if live_squeeze {
        return;
    }
    let r1 = Btn::filled("Remove from timeline", Color32::WHITE, red);
    let w1 = r1.width(ui);
    let mut r1 = r1;
    r1.height = 30.0;
    let resp1 = r1.show_in(ui, "trash-yes", Rect::from_min_size(br.left_top() + egui::vec2(14.0, 42.0), egui::vec2(w1, 30.0)), 1.0);
    let mut r2 = Btn::glass("Keep");
    r2.height = 30.0;
    let w2 = r2.width(ui);
    let resp2 = r2.show_in(ui, "trash-no", Rect::from_min_size(br.left_top() + egui::vec2(24.0 + w1, 42.0), egui::vec2(w2, 30.0)), 1.0);
    if resp1.clicked() {
        if !app.cfg.removed.contains(&j) {
            app.cfg.removed.push(j);
        }
        if !app.cfg.custom_times.is_empty() {
            let mut nb: Bounds = <[u32; 11]>::try_from(app.cfg.custom_times.as_slice()).unwrap_or(*b);
            solar::collapse(&mut nb, j);
            app.cfg.custom_times = nb.to_vec();
        }
        app.ov.trash = None;
        if app.ov.view_min.is_some_and(|m| solar::phase_at(b, m) == j) {
            app.ov.view_min = None;
        }
    }
    if resp2.clicked() {
        app.ov.trash = None;
    }
}

/// Hovering "Restore removed times" flies up a list to restore one at a time.
fn restore_list(app: &mut App, ui: &mut egui::Ui, btn: &egui::Response, sun: &Bounds, glass_src: Option<(egui::TextureId, Cover)>) {
    let ctx = ui.ctx().clone();
    let mut list: Vec<usize> = app.cfg.removed.clone();
    list.sort_unstable();
    let row_h = 32.0;
    let lw = 210.0;
    let lh = list.len() as f32 * row_h + 12.0;
    let area = Rect::from_min_size(egui::pos2(btn.rect.min.x, btn.rect.min.y - lh - 8.0), egui::vec2(lw, lh + 8.0 + btn.rect.height()));
    let over = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| area.contains(p));
    let t = ctx.animate_bool_with_time(egui::Id::new("restore-list"), btn.hovered() || over, 0.18);
    if t < 0.02 {
        return;
    }
    let painter = ui.painter().clone();
    let lr = Rect::from_min_size(egui::pos2(btn.rect.min.x, btn.rect.min.y - lh - 8.0 + (1.0 - t) * 12.0), egui::vec2(lw, lh));
    draw::soft(&painter, lr.translate(egui::vec2(0.0, 6.0)), 12, draw::black(0.4 * t), 18.0);
    draw::glass(&painter, lr, 12, glass_src, draw::black(0.55 * t));
    painter.rect_stroke(lr, 12, Stroke::new(1.0_f32, draw::white(0.12 * t)), egui::StrokeKind::Inside);
    let mut pick = None;
    for (i, j) in list.iter().enumerate() {
        let rr = Rect::from_min_size(lr.min + egui::vec2(6.0, 6.0 + i as f32 * row_h), egui::vec2(lw - 12.0, row_h));
        let resp = ui.interact(rr, egui::Id::new(("restore-one", *j)), Sense::click());
        let hv = ctx.animate_bool_with_time(resp.id, resp.hovered(), 0.1);
        painter.rect_filled(rr, 8, draw::white(0.07 * hv * t));
        draw::phase_icon(&painter, PHASES[*j].key, rr.left_center() + egui::vec2(16.0, 0.0), 18.0, draw::white(t));
        painter.text(rr.left_center() + egui::vec2(34.0, 0.0), Align2::LEFT_CENTER, format!("Restore {}", PHASES[*j].label), font(13.5), draw::white(t));
        if resp.clicked() {
            pick = Some(*j);
        }
    }
    if let Some(j) = pick {
        restore(&mut app.cfg, sun, &[j]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_times() {
        assert_eq!(parse_time("7:30"), Some(450));
        assert_eq!(parse_time("7:30 PM"), Some(1170));
        assert_eq!(parse_time("12:05 am"), Some(5));
        assert_eq!(parse_time("1930"), Some(1170));
        assert_eq!(parse_time("25:00"), None);
    }

    #[test]
    fn groups_and_hidden_edges() {
        let removed = vec![3usize, 4];
        assert_eq!(group_of(&removed, 2), (2, 4));
        assert!(hidden_edge(&removed, 3));
        assert!(!hidden_edge(&removed, 2));
        assert!(hidden_edge(&[0], 10));
    }

    #[test]
    fn restore_puts_sun_times_back() {
        let sun: Bounds = [360, 420, 480, 600, 660, 720, 840, 960, 1020, 1080, 1380];
        let mut cfg = crate::config::Config::default();
        cfg.removed = vec![5];
        let mut nb = sun;
        solar::collapse(&mut nb, 5);
        cfg.custom_times = nb.to_vec();
        restore(&mut cfg, &sun, &[5]);
        assert!(cfg.removed.is_empty());
        assert_eq!(cfg.custom_times, sun.to_vec());

    }
}
