//! Drawing helpers for the window: colours, phase icons, glass panels and gradients.

use eframe::egui::{self, epaint, Color32, CornerRadius, FontId, Pos2, Rect, Shape, Stroke, TextureId, Vec2};

pub fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub fn with_alpha(c: Color32, a: f32) -> Color32 {
    let a = a.clamp(0.0, 1.0);
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (c.a() as f32 * a) as u8)
}

pub fn white(a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, (a.clamp(0.0, 1.0) * 255.0) as u8)
}

pub fn black(a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(0, 0, 0, (a.clamp(0.0, 1.0) * 255.0) as u8)
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// Sky colour of each time of day in the timeline (same order as `phases::PHASES`).
pub const SKY: [u32; 11] = [
    0x16224a, 0x3b3f78, 0xe59a8c, 0xa9cbe9, 0x6fa8e6, 0x4a92e6, 0x5f9be0, 0xe0b57e, 0xe0745e, 0x5a3f80, 0x1b2650,
];
/// A darker horizon colour per time of day, for the gradient behind the bar.
pub const HORIZON: [u32; 11] = [
    0x070d1a, 0x15172e, 0x3a3048, 0x2c3d48, 0x24384a, 0x1f3650, 0x263a50, 0x3a3326, 0x2a1c30, 0x140f26, 0x080e1c,
];

/// The selection colour that follows the viewed time of day.
#[derive(Clone, Copy)]
pub struct Accent {
    pub fill: Color32,
    pub text: Color32,
    pub ring: Color32,
}

pub fn accent(phase_key: &str) -> Accent {
    match phase_key {
        "sunrise" | "sunset" => Accent { fill: hex(0xf08a3e), text: hex(0x1f1206), ring: hex(0xffb27a) },
        "morning_twilight" | "evening_twilight" => Accent { fill: hex(0x4b5fa8), text: Color32::WHITE, ring: hex(0xaab8ff) },
        "night" | "midnight" => Accent { fill: hex(0x22356f), text: Color32::WHITE, ring: hex(0x9fb2ff) },
        _ => Accent { fill: hex(0xe4e7ee), text: hex(0x1a1e27), ring: hex(0xf4f6fa) },
    }
}

/// Image UV rectangle that makes a picture cover `screen` without stretching (like CSS
/// background-size: cover), and the matching UV for any sub-rectangle of the screen.
#[derive(Clone, Copy)]
pub struct Cover {
    pub screen: Rect,
    pub uv: Rect,
}

impl Cover {
    pub fn new(screen: Rect, img: Vec2) -> Self {
        let sa = screen.width() / screen.height().max(1.0);
        let ia = img.x / img.y.max(1.0);
        let uv = if ia > sa {
            let w = sa / ia;
            Rect::from_min_max(egui::pos2(0.5 - w / 2.0, 0.0), egui::pos2(0.5 + w / 2.0, 1.0))
        } else {
            let h = ia / sa;
            Rect::from_min_max(egui::pos2(0.0, 0.5 - h / 2.0), egui::pos2(1.0, 0.5 + h / 2.0))
        };
        Self { screen, uv }
    }

    pub fn uv_of(&self, r: Rect) -> Rect {
        let f = |p: Pos2| {
            let tx = (p.x - self.screen.min.x) / self.screen.width();
            let ty = (p.y - self.screen.min.y) / self.screen.height();
            egui::pos2(self.uv.min.x + tx * self.uv.width(), self.uv.min.y + ty * self.uv.height())
        };
        Rect::from_min_max(f(r.min), f(r.max))
    }
}

/// A rounded rectangle filled with part of a (blurred) picture: the frosted-glass base.
/// The blurred picture is dimmed so the glass reads as smoked glass, not a bright patch.
pub fn glass(painter: &egui::Painter, r: Rect, radius: u8, tex: Option<(TextureId, Cover)>, tint: Color32) {
    if let Some((id, cover)) = tex {
        painter.add(epaint::RectShape::filled(r, radius, Color32::from_gray(150)).with_texture(id, cover.uv_of(r)));
    }
    painter.rect_filled(r, radius, tint);
}

/// Soft glow/shadow under a shape.
pub fn soft(painter: &egui::Painter, r: Rect, radius: u8, color: Color32, blur: f32) {
    painter.add(epaint::RectShape::filled(r, radius, color).with_blur_width(blur));
}

/// Vertical gradient over a rectangle.
pub fn vgradient(painter: &egui::Painter, r: Rect, top: Color32, bottom: Color32) {
    let mut m = epaint::Mesh::default();
    m.colored_vertex(r.left_top(), top);
    m.colored_vertex(r.right_top(), top);
    m.colored_vertex(r.right_bottom(), bottom);
    m.colored_vertex(r.left_bottom(), bottom);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(m));
}

/// Vertical gradient with several stops (t from 0 at the top to 1 at the bottom).
pub fn vgradient_stops(painter: &egui::Painter, r: Rect, stops: &[(f32, Color32)]) {
    for w in stops.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        let band = Rect::from_min_max(
            egui::pos2(r.min.x, r.min.y + r.height() * t0),
            egui::pos2(r.max.x, r.min.y + r.height() * t1),
        );
        vgradient(painter, band, c0, c1);
    }
}

/// Text with a soft dark shadow, for writing over the wallpaper.
pub fn shadow_text(painter: &egui::Painter, pos: Pos2, align: egui::Align2, text: &str, font: FontId, color: Color32) -> Rect {
    for (dx, dy, a) in [(0.0, 1.5, 0.45), (0.0, 0.0, 0.25)] {
        painter.text(pos + egui::vec2(dx, dy), align, text, font.clone(), black(a * color.a() as f32 / 255.0));
    }
    painter.text(pos, align, text, font, color)
}

// ----------------------------------------------------------------------------------------------
// Phase icons, drawn as strokes on a 24x24 grid (the same shapes as the mockups).
// ----------------------------------------------------------------------------------------------

struct Pen<'a> {
    p: &'a egui::Painter,
    o: Pos2,
    s: f32,
    stroke: Stroke,
}

impl Pen<'_> {
    fn pt(&self, x: f32, y: f32) -> Pos2 {
        self.o + egui::vec2((x - 12.0) * self.s, (y - 12.0) * self.s)
    }
    fn line(&self, pts: &[(f32, f32)]) {
        let v: Vec<Pos2> = pts.iter().map(|&(x, y)| self.pt(x, y)).collect();
        self.p.add(Shape::line(v, self.stroke));
    }
    fn circle(&self, x: f32, y: f32, r: f32) {
        self.p.circle_stroke(self.pt(x, y), r * self.s, self.stroke);
    }
    fn arc(&self, cx: f32, cy: f32, r: f32, a0: f32, a1: f32) {
        let n = 18;
        let v: Vec<Pos2> = (0..=n)
            .map(|i| {
                let a = (a0 + (a1 - a0) * i as f32 / n as f32).to_radians();
                self.pt(cx + r * a.cos(), cy + r * a.sin())
            })
            .collect();
        self.p.add(Shape::line(v, self.stroke));
    }
    fn rays(&self, cx: f32, cy: f32, r: f32, n: usize, len: f32, a0: f32, a1: f32) {
        for i in 0..n {
            let t = if n == 1 { 0.5 } else { i as f32 / (n - 1) as f32 };
            let a = (a0 + (a1 - a0) * t).to_radians();
            let (c, s) = (a.cos(), a.sin());
            self.line(&[(cx + c * (r + 1.8), cy + s * (r + 1.8)), (cx + c * (r + 1.8 + len), cy + s * (r + 1.8 + len))]);
        }
    }
    fn full_rays(&self, cx: f32, cy: f32, r: f32, n: usize, len: f32) {
        let step = 360.0 / n as f32;
        self.rays(cx, cy, r, n, len, 0.0, 360.0 - step);
    }
    fn star(&self, x: f32, y: f32) {
        self.line(&[(x - 1.4, y), (x + 1.4, y)]);
        self.line(&[(x, y - 1.4), (x, y + 1.4)]);
    }
    fn horizon(&self) {
        self.line(&[(3.0, 19.0), (21.0, 19.0)]);
    }
    fn half_sun(&self) {
        self.arc(12.0, 19.0, 5.0, 180.0, 360.0);
    }
    /// A crescent moon: the part of circle 1 outside circle 2.
    fn moon(&self, cx: f32, cy: f32, r: f32) {
        let (c2x, c2y, r2) = (cx + r * 0.55, cy - r * 0.45, r * 0.82);
        let d = ((c2x - cx).powi(2) + (c2y - cy).powi(2)).sqrt();
        let a = (r * r - r2 * r2 + d * d) / (2.0 * d);
        let h = (r * r - a * a).max(0.0).sqrt();
        let (ux, uy) = ((c2x - cx) / d, (c2y - cy) / d);
        let (mx, my) = (cx + a * ux, cy + a * uy);
        let p1 = (mx - h * uy, my + h * ux);
        let p2 = (mx + h * uy, my - h * ux);
        let ang = |px: f32, py: f32, ox: f32, oy: f32| (py - oy).atan2(px - ox).to_degrees();
        let (a1, a2) = (ang(p1.0, p1.1, cx, cy), ang(p2.0, p2.1, cx, cy));
        // outer arc: from p1 round the far side to p2
        let mut e2 = a2;
        while e2 < a1 {
            e2 += 360.0;
        }
        let far = ang(cx - ux, cy - uy, 0.0, 0.0);
        let mut mid = far;
        while mid < a1 {
            mid += 360.0;
        }
        let (s, e) = if mid <= e2 { (a1, e2) } else { (a2, a1 + if a1 < a2 { 360.0 } else { 0.0 }) };
        self.arc(cx, cy, r, s, e);
        // inner arc on circle 2, between the same two points, inside circle 1
        let (b1, b2) = (ang(p1.0, p1.1, c2x, c2y), ang(p2.0, p2.1, c2x, c2y));
        let near = ang(cx, cy, c2x, c2y);
        let mut e = b2;
        while e < b1 {
            e += 360.0;
        }
        let mut n2 = near;
        while n2 < b1 {
            n2 += 360.0;
        }
        if n2 <= e {
            self.arc(c2x, c2y, r2, b1, e);
        } else {
            self.arc(c2x, c2y, r2, e - 360.0, b1);
        }
    }
}

/// Draw the icon for a time of day, centred at `center`, `size` points across.
pub fn phase_icon(painter: &egui::Painter, key: &str, center: Pos2, size: f32, color: Color32) {
    let s = size / 24.0;
    let pen = Pen { p: painter, o: center, s, stroke: Stroke::new((1.9 * s).max(1.0), color) };
    match key {
        "midnight" => {
            pen.moon(13.0, 13.0, 7.0);
            pen.star(5.0, 5.0);
            pen.star(7.5, 10.5);
        }
        "morning_twilight" => {
            pen.horizon();
            pen.half_sun();
            pen.star(6.0, 6.0);
            pen.star(17.0, 8.0);
        }
        "sunrise" | "sunset" => {
            pen.horizon();
            pen.half_sun();
            pen.rays(12.0, 19.0, 5.0, 5, 2.4, 200.0, 340.0);
            pen.line(&[(12.0, 2.5), (12.0, 7.0)]);
            if key == "sunrise" {
                pen.line(&[(10.0, 4.5), (12.0, 2.5), (14.0, 4.5)]);
            } else {
                pen.line(&[(10.0, 5.0), (12.0, 7.0), (14.0, 5.0)]);
            }
        }
        "early_morning" => {
            pen.horizon();
            pen.circle(8.0, 13.0, 3.0);
            pen.rays(8.0, 13.0, 3.0, 6, 2.0, 150.0, 390.0);
        }
        "late_morning" => {
            pen.circle(10.0, 10.0, 3.5);
            pen.full_rays(10.0, 10.0, 3.5, 8, 2.4);
        }
        "noon" => {
            pen.circle(12.0, 11.0, 4.0);
            pen.full_rays(12.0, 11.0, 4.0, 8, 3.0);
        }
        "afternoon" => {
            pen.circle(14.0, 10.0, 3.5);
            pen.full_rays(14.0, 10.0, 3.5, 8, 2.4);
        }
        "late_afternoon" => {
            pen.horizon();
            pen.circle(16.0, 13.0, 3.0);
            pen.rays(16.0, 13.0, 3.0, 6, 2.0, 150.0, 390.0);
        }
        "evening_twilight" => {
            pen.horizon();
            pen.half_sun();
            pen.moon(18.0, 7.0, 3.6);
        }
        _ => {
            pen.moon(12.0, 12.0, 7.5);
            pen.star(5.0, 7.0);
        }
    }
}

// Small UI glyphs ------------------------------------------------------------------------------

pub fn chevron(painter: &egui::Painter, c: Pos2, size: f32, left: bool, color: Color32) {
    let d = if left { 1.0 } else { -1.0 };
    let pts = vec![c + egui::vec2(size * 0.3 * d, -size * 0.5), c + egui::vec2(-size * 0.3 * d, 0.0), c + egui::vec2(size * 0.3 * d, size * 0.5)];
    painter.add(Shape::line(pts, Stroke::new(2.2_f32, color)));
}

pub fn pencil(painter: &egui::Painter, c: Pos2, size: f32, color: Color32) {
    let s = size / 24.0;
    let p = |x: f32, y: f32| c + egui::vec2((x - 12.0) * s, (y - 12.0) * s);
    let st = Stroke::new(1.9_f32, color);
    painter.add(Shape::line(vec![p(4.0, 20.0), p(4.0, 16.0), p(15.0, 5.0), p(19.0, 9.0), p(8.0, 20.0), p(4.0, 20.0)], st));
    painter.line_segment([p(13.0, 7.0), p(17.0, 11.0)], st);
}

pub fn gear(painter: &egui::Painter, c: Pos2, size: f32, color: Color32) {
    let s = size / 24.0;
    let st = Stroke::new(1.9_f32, color);
    painter.circle_stroke(c, 3.2 * s, st);
    let n = 8;
    let mut pts = Vec::new();
    for i in 0..=n * 4 {
        let a = i as f32 / (n * 4) as f32 * std::f32::consts::TAU;
        let tooth = matches!(i % 4, 1 | 2);
        let r = if tooth { 9.0 } else { 7.0 } * s;
        pts.push(c + egui::vec2(a.cos() * r, a.sin() * r));
    }
    painter.add(Shape::line(pts, st));
}

pub fn trash(painter: &egui::Painter, c: Pos2, size: f32, color: Color32) {
    let s = size / 24.0;
    let p = |x: f32, y: f32| c + egui::vec2((x - 12.0) * s, (y - 12.0) * s);
    let st = Stroke::new(1.8_f32, color);
    painter.line_segment([p(4.0, 7.0), p(20.0, 7.0)], st);
    painter.add(Shape::line(vec![p(6.0, 7.0), p(7.0, 20.0), p(17.0, 20.0), p(18.0, 7.0)], st));
    painter.add(Shape::line(vec![p(9.0, 7.0), p(9.0, 4.0), p(15.0, 4.0), p(15.0, 7.0)], st));
    painter.line_segment([p(10.0, 11.0), p(10.0, 17.0)], st);
    painter.line_segment([p(14.0, 11.0), p(14.0, 17.0)], st);
}

pub fn check(painter: &egui::Painter, c: Pos2, size: f32, color: Color32) {
    let s = size / 24.0;
    let p = |x: f32, y: f32| c + egui::vec2((x - 12.0) * s, (y - 12.0) * s);
    painter.add(Shape::line(vec![p(5.0, 12.5), p(10.0, 17.0), p(19.0, 7.0)], Stroke::new(2.2_f32, color)));
}

pub fn rounded(r: f32) -> CornerRadius {
    CornerRadius::same(r.round().clamp(0.0, 255.0) as u8)
}
