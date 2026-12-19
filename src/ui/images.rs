//! Loads wallpapers into GPU textures on a background thread, with a blurred copy of each
//! for the frosted-glass parts of the window (egui has no backdrop blur of its own).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Instant, SystemTime};

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions, Vec2};
use image::imageops::FilterType;

use crate::grade;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    /// The full-window picture plus its blurred copy.
    Full,
    /// A small picture for the past-week strip.
    Thumb,
}

pub struct Tex {
    pub tex: TextureHandle,
    pub blur: Option<TextureHandle>,
    pub size: Vec2,
    mtime: Option<SystemTime>,
    last_used: Instant,
}

struct Loaded {
    key: (PathBuf, Kind),
    full: ColorImage,
    blur: Option<ColorImage>,
    mtime: Option<SystemTime>,
}

pub struct Cache {
    map: HashMap<(PathBuf, Kind), Tex>,
    pending: HashMap<(PathBuf, Kind), Instant>,
    tx: Sender<(PathBuf, Kind)>,
    rx: Receiver<Result<Loaded, ((PathBuf, Kind), Option<SystemTime>)>>,
    failed: HashMap<(PathBuf, Kind), Option<SystemTime>>,
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

fn to_color(img: &image::RgbImage) -> ColorImage {
    ColorImage::from_rgb([img.width() as usize, img.height() as usize], img.as_raw())
}

fn load(path: &Path, kind: Kind) -> Option<(ColorImage, Option<ColorImage>)> {
    let img = image::open(path).ok()?.to_rgb8();
    let (w, h) = img.dimensions();
    let max_w = if kind == Kind::Full { 1920 } else { 360 };
    let img = if w > max_w {
        let nh = (h as f32 * max_w as f32 / w as f32).round().max(1.0) as u32;
        image::imageops::resize(&img, max_w, nh, FilterType::Triangle)
    } else {
        img
    };
    let blur = (kind == Kind::Full).then(|| {
        let bw = 200u32;
        let bh = (img.height() as f32 * bw as f32 / img.width() as f32).round().max(1.0) as u32;
        let small = image::imageops::resize(&img, bw, bh, FilterType::Triangle);
        to_color(&grade::blur(&small, 5))
    });
    Some((to_color(&img), blur))
}

impl Cache {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, job_rx) = channel::<(PathBuf, Kind)>();
        let (done_tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            while let Ok((path, kind)) = job_rx.recv() {
                let m = mtime(&path);
                let out = match load(&path, kind) {
                    Some((full, blur)) => Ok(Loaded { key: (path.clone(), kind), full, blur, mtime: m }),
                    None => Err(((path.clone(), kind), m)),
                };
                let _ = done_tx.send(out);
                ctx.request_repaint();
            }
        });
        Self { map: HashMap::new(), pending: HashMap::new(), tx, rx, failed: HashMap::new() }
    }

    /// Call once per frame: uploads finished loads and forgets pictures not used for a while.
    pub fn pump(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            let l = match msg {
                Ok(l) => l,
                Err((key, m)) => {
                    self.pending.remove(&key);
                    self.failed.insert(key, m);
                    continue;
                }
            };
            self.pending.remove(&l.key);
            let name = format!("{}:{:?}", l.key.0.display(), l.key.1);
            let size = egui::vec2(l.full.size[0] as f32, l.full.size[1] as f32);
            let tex = ctx.load_texture(&name, l.full, TextureOptions::LINEAR);
            let blur = l.blur.map(|b| ctx.load_texture(format!("{name}:blur"), b, TextureOptions::LINEAR));
            self.map.insert(l.key, Tex { tex, blur, size, mtime: l.mtime, last_used: Instant::now() });
        }
        // Clear failed loads after a while so a file that appears later gets loaded.
        let now = Instant::now();
        self.pending.retain(|_, t| now.duration_since(*t).as_secs() < 30);
        let full_count = self.map.keys().filter(|k| k.1 == Kind::Full).count();
        if full_count > 16 {
            let mut olds: Vec<((PathBuf, Kind), Instant)> =
                self.map.iter().filter(|(k, _)| k.1 == Kind::Full).map(|(k, v)| (k.clone(), v.last_used)).collect();
            olds.sort_by_key(|(_, t)| *t);
            for (k, _) in olds.into_iter().take(full_count - 16) {
                self.map.remove(&k);
            }
        }
    }

    /// The texture for a picture, or None while it loads.
    pub fn get(&mut self, path: &Path, kind: Kind) -> Option<&Tex> {
        let key = (path.to_path_buf(), kind);
        let m = mtime(path);
        if let Some(fm) = self.failed.get(&key) {
            if *fm == m {
                return None;
            }
            self.failed.remove(&key);
        }
        let stale = self.map.get(&key).is_some_and(|t| t.mtime != m);
        if (stale || !self.map.contains_key(&key)) && !self.pending.contains_key(&key) && m.is_some() {
            self.pending.insert(key.clone(), Instant::now());
            let _ = self.tx.send(key.clone());
        }
        match self.map.get_mut(&key) {
            Some(t) => {
                t.last_used = Instant::now();
                Some(t)
            }
            None => None,
        }
    }
}
