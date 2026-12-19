//! The daily job: download Bing's image, classify it, and make the 11 time-of-day versions.

use std::io::BufWriter;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::Utc;
use image::{codecs::jpeg::JpegEncoder, imageops::FilterType, RgbImage};
use serde::{Deserialize, Serialize};

use crate::classify::{self, Classification};
use crate::config::Config;
use crate::status::{self, Shared};
use crate::{bing, engine, grade, hardware, phases, solar, sources};

#[derive(Debug, Serialize, Deserialize)]
pub struct DayMeta {
    pub classification: Classification,
    pub tier: String,
    pub complete: bool,
}

pub fn thumb_name(key: &str) -> String {
    format!("thumb_{}", phases::file_name(key))
}

/// The quick colour-graded stand-in shown while the AI version is being made.
pub fn quick_name(key: &str) -> String {
    format!("quick_{}", phases::file_name(key))
}

/// Resolve "auto" settings against the hardware.
pub fn resolve(cfg: &Config, hw: &hardware::Hardware) -> (&'static str, &'static str) {
    let tier = if cfg.model_tier == "auto" {
        hardware::recommend_tier(hw)
    } else {
        engine::tier(&cfg.model_tier).key
    };
    let backend = match cfg.backend.as_str() {
        "cuda" => "cuda",
        "vulkan" => "vulkan",
        "cpu" => "cpu",
        _ => hw.backend,
    };
    (tier, backend)
}

pub fn save_jpeg(img: &RgbImage, path: &Path, quality: u8) -> Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let f = std::fs::File::create(&tmp)?;
        let mut enc = JpegEncoder::new_with_quality(BufWriter::new(f), quality);
        enc.encode_image(img)?;
    }
    std::fs::rename(tmp, path)?;
    Ok(())
}

fn save_variant(folder: &Path, key: &str, img: &RgbImage) -> Result<()> {
    save_jpeg(img, &folder.join(phases::file_name(key)), 92)?;
    let (w, h) = img.dimensions();
    let tw = 320u32;
    let th = (h as f32 * tw as f32 / w as f32).round().max(1.0) as u32;
    let thumb = image::imageops::resize(img, tw, th, FilterType::Triangle);
    save_jpeg(&thumb, &folder.join(thumb_name(key)), 85)
}

/// The phases in the order to make them: the one showing now first, then the upcoming ones,
/// so the new picture appears as soon as possible.
fn generation_order(cfg: &Config) -> Vec<&'static str> {
    let (now, _) = solar::current(cfg, Utc::now());
    let start = phases::index_of(now).unwrap_or(0);
    (0..phases::PHASES.len())
        .map(|i| (start + i) % phases::PHASES.len())
        .filter(|&i| !cfg.is_removed(i))
        .map(|i| phases::PHASES[i].key)
        .collect()
}

/// Times of day still to be made for a day folder.
pub fn missing(cfg: &Config, folder: &Path) -> Vec<&'static str> {
    generation_order(cfg).into_iter().filter(|k| !folder.join(phases::file_name(k)).exists()).collect()
}

fn seed_for(folder: &Path) -> u64 {
    folder
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.bytes().fold(1469598103934665603u64, |h, b| (h ^ b as u64).wrapping_mul(1099511628211)))
        .unwrap_or(42)
        % 1_000_000_007
}

pub fn run_daily(cfg: &Config, shared: &Shared, force_regenerate: bool) -> Result<()> {
    engine::CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
    status::update(shared, |s| {
        s.busy = true;
        s.activity = format!("Checking {} for today's picture", sources::label(&cfg.source));
        s.progress = None;
    });
    let result = (|| -> Result<()> {
        let (folder, info) = sources::fetch_today(cfg)?;
        status::update(shared, |s| {
            s.day_folder = folder.display().to_string();
            s.image_title = bing::short_title(&info);
        });
        if force_regenerate {
            for p in phases::PHASES.iter() {
                for name in [phases::file_name(p.key), thumb_name(p.key), quick_name(p.key)] {
                    let _ = std::fs::remove_file(folder.join(name));
                }
            }
            let _ = std::fs::remove_file(folder.join("day.json"));
        }
        if cfg.auto_delete {
            bing::cleanup(cfg.keep_days.max(1) as usize);
        }
        process_day(cfg, &folder, shared)?;
        Ok(())
    })();
    status::update(shared, |s| {
        s.busy = false;
        s.progress = None;
        s.making.clear();
        s.eta_minutes = None;
        match &result {
            Ok(()) => {
                s.activity = "All wallpapers ready for today".into();
                s.last_error.clear();
            }
            Err(e) if format!("{e:#}").contains("cancelled") => {
                s.activity = "Paused".into();
            }
            Err(e) => {
                s.activity = "Last update failed".into();
                s.last_error = format!("{e:#}");
            }
        }
    });
    result
}

fn read_meta(folder: &Path) -> Option<DayMeta> {
    std::fs::read_to_string(folder.join("day.json")).ok().and_then(|t| serde_json::from_str(&t).ok())
}

pub fn process_day(cfg: &Config, folder: &Path, shared: &Shared) -> Result<()> {
    let todo = missing(cfg, folder);
    if todo.is_empty() {
        return Ok(());
    }
    let original = image::open(folder.join("original.jpg")).context("opening today's picture")?.to_rgb8();

    // 1. What kind of picture is it? (worked out once per day)
    let class = match read_meta(folder) {
        Some(m) => m.classification,
        None => {
            status::update(shared, |s| s.activity = "Getting the image classifier ready".into());
            let mut dl = |d: u64, t: Option<u64>| {
                status::update(shared, |s| {
                    s.activity = "Downloading the image classifier".into();
                    s.progress = t.map(|t| d as f32 / t.max(1) as f32);
                })
            };
            if let Err(e) = classify::ensure_model(&mut dl) {
                log::warn!("Classifier download failed: {e:#}");
            }
            status::update(shared, |s| {
                s.activity = "Looking at today's picture".into();
                s.progress = None;
            });
            classify::classify(&original)
        }
    };
    let scene = class.scene_info();
    log::info!("Classified as {} ({:.2}), already shows {} ({:.2}) via {}",
        class.scene, class.scene_confidence, class.original_phase, class.time_confidence, class.method);
    status::update(shared, |s| s.scene = scene.subject.to_string());

    // 2. Which model?
    let hw = hardware::detect();
    let (mut tier_key, backend) = resolve(cfg, &hw);
    log::info!("Hardware: {}; tier {tier_key}, backend {backend}", hw.describe());

    // While the AI works, show quick colour versions of today's picture if the user wants that.
    if tier_key != "basic" && cfg.interim == "quick" {
        for key in &todo {
            let q = folder.join(quick_name(key));
            if !q.exists() {
                let img = grade::grade(&original, phases::by_key(key).unwrap());
                save_jpeg(&img, &q, 88)?;
            }
        }
    }

    let mut ai: Option<(PathBuf, engine::ModelPaths)> = None;
    if tier_key != "basic" {
        let tier = engine::tier(tier_key);
        let mut prog = |what: &str, d: u64, t: Option<u64>| {
            status::update(shared, |s| {
                s.activity = match t {
                    Some(t) => format!("{what}: {:.1} of {:.1} GB", d as f64 / 1e9, t as f64 / 1e9),
                    None => format!("{what}: {:.1} GB", d as f64 / 1e9),
                };
                s.progress = t.map(|t| d as f32 / t.max(1) as f32);
            })
        };
        let cancel = &engine::CANCEL;
        match engine::ensure_engine(backend, &mut prog, cancel)
            .and_then(|exe| Ok((exe, engine::ensure_models(tier, &mut prog, cancel)?)))
        {
            Ok(v) => ai = Some(v),
            Err(e) if format!("{e:#}").contains("cancelled") => return Err(e),
            Err(e) => {
                log::error!("AI setup failed, using colour grading today: {e:#}");
                status::update(shared, |s| s.last_error = format!("The AI model couldn't start, so today's set is colour graded instead: {e:#}"));
                tier_key = "basic";
            }
        }
    }
    let tier = engine::tier(tier_key);
    status::update(shared, |s| s.tier_used = tier.label.to_string());

    // The model's input: the original at about 1 megapixel.
    let (ow, oh) = original.dimensions();
    let size = grade::work_size(ow, oh, tier.work_area.max(64 * 64));
    let small = image::imageops::resize(&original, size.0, size.1, FilterType::Lanczos3);
    let input = folder.join("work_input.png");
    if ai.is_some() {
        small.save(&input)?;
    }

    // 3. Make each time of day.
    let order = generation_order(cfg);
    let seed = seed_for(folder);
    let total = order.len();
    let mut secs_per_image: Option<f32> = None;
    for (n, key) in order.iter().enumerate() {
        if engine::CANCEL.load(std::sync::atomic::Ordering::SeqCst) {
            anyhow::bail!("cancelled");
        }
        let phase = phases::by_key(key).unwrap();
        if folder.join(phases::file_name(key)).exists() {
            continue;
        }
        let left = order[n..].iter().filter(|k| !folder.join(phases::file_name(k)).exists()).count();
        status::update(shared, |s| {
            s.activity = format!("Making {} ({} of {})", phase.label, n + 1, total);
            s.making = key.to_string();
            s.progress = Some(n as f32 / total as f32);
            s.eta_minutes = secs_per_image.map(|sp| ((sp * left as f32) / 60.0).ceil().max(1.0) as u32);
        });
        let started = std::time::Instant::now();
        let img = if cfg.keep_original_for_matching_phase && class.original_phase == *key {
            original.clone()
        } else if let Some((exe, models)) = &ai {
            let out = folder.join("work_output.png");
            let made = engine::run(exe, models, tier, &input, &out, size, &engine::prompt(phase, scene),
                seed, &cfg.extra_engine_args)
                .and_then(|_| Ok(image::open(&out)?.to_rgb8()));
            match made {
                Ok(edited) => {
                    let edited = if edited.dimensions() != size {
                        image::imageops::resize(&edited, size.0, size.1, FilterType::Lanczos3)
                    } else {
                        edited
                    };
                    let edited = blend(&small, &edited, scene.strength);
                    if cfg.detail_restore {
                        grade::restore_detail(&original, &edited, 1.0)
                    } else {
                        image::imageops::resize(&edited, ow, oh, FilterType::Lanczos3)
                    }
                }
                Err(e) if format!("{e:#}").contains("cancelled") => return Err(e),
                Err(e) => {
                    log::error!("AI edit for {key} failed, colour grading instead: {e:#}");
                    status::update(shared, |s| s.last_error = format!("{}: {e:#}", phase.label));
                    grade::grade(&original, phase)
                }
            }
        } else {
            grade::grade(&original, phase)
        };
        save_variant(folder, key, &img)?;
        let _ = std::fs::remove_file(folder.join(quick_name(key)));
        let took = started.elapsed().as_secs_f32();
        secs_per_image = Some(match secs_per_image {
            Some(prev) => prev * 0.6 + took * 0.4,
            None => took,
        });
    }
    let _ = std::fs::remove_file(folder.join("work_input.png"));
    let _ = std::fs::remove_file(folder.join("work_output.png"));
    let meta = DayMeta { classification: class, tier: tier.key.to_string(), complete: true };
    std::fs::write(folder.join("day.json"), serde_json::to_string_pretty(&meta)?)?;
    Ok(())
}

/// Mix some of the original back in for scenes where a full relight looks wrong.
fn blend(original: &RgbImage, edited: &RgbImage, strength: f32) -> RgbImage {
    if strength >= 0.999 {
        return edited.clone();
    }
    let mut out = edited.clone();
    for (o, (a, b)) in out.iter_mut().zip(original.iter().zip(edited.iter())) {
        *o = (*a as f32 * (1.0 - strength) + *b as f32 * strength).round() as u8;
    }
    out
}

/// The best image for a time of day: the newest day that has that version, else the newest original.
/// While today's set is being made, the newest day's quick colour version counts too.
pub fn image_for_phase(key: &str) -> Option<PathBuf> {
    let days = bing::local_days();
    let name = phases::file_name(key);
    let quick = quick_name(key);
    days.iter()
        .flat_map(|d| [d.join(&name), d.join(&quick)])
        .find(|p| p.exists())
        .or_else(|| days.first().map(|d| d.join("original.jpg")))
}

/// The picture for a time of day on one particular day (for the overview window), falling back
/// like the desktop does: quick version, then the original.
pub fn image_for_day(day: &Path, key: &str) -> PathBuf {
    for name in [phases::file_name(key), quick_name(key)] {
        let p = day.join(name);
        if p.exists() {
            return p;
        }
    }
    day.join("original.jpg")
}
