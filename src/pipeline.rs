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
use crate::{bing, engine, grade, hardware, phases, solar};

#[derive(Debug, Serialize, Deserialize)]
pub struct DayMeta {
    pub classification: Classification,
    pub tier: String,
    pub complete: bool,
}

pub fn thumb_name(key: &str) -> String {
    format!("thumb_{}", phases::file_name(key))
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
    (0..phases::PHASES.len()).map(|i| phases::PHASES[(start + i) % phases::PHASES.len()].key).collect()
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
        s.activity = "Checking Bing for today's image".into();
        s.progress = None;
    });
    let result = (|| -> Result<()> {
        let (folder, info) = bing::download_today(&cfg.bing_market, cfg.download_uhd)?;
        status::update(shared, |s| {
            s.day_folder = folder.display().to_string();
            s.image_title = if info.title.is_empty() { info.copyright.clone() } else { info.title.clone() };
        });
        if force_regenerate {
            for p in phases::PHASES.iter() {
                let _ = std::fs::remove_file(folder.join(phases::file_name(p.key)));
                let _ = std::fs::remove_file(folder.join(thumb_name(p.key)));
            }
            let _ = std::fs::remove_file(folder.join("day.json"));
        }
        process_day(cfg, &folder, shared)?;
        bing::cleanup(cfg.keep_days as usize);
        Ok(())
    })();
    status::update(shared, |s| {
        s.busy = false;
        s.progress = None;
        match &result {
            Ok(()) => {
                s.activity = "Up to date".into();
                s.last_error.clear();
            }
            Err(e) => {
                s.activity = "Last update failed".into();
                s.last_error = format!("{e:#}");
            }
        }
    });
    result
}

pub fn is_complete(folder: &Path) -> bool {
    std::fs::read_to_string(folder.join("day.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<DayMeta>(&t).ok())
        .is_some_and(|m| m.complete)
}

pub fn process_day(cfg: &Config, folder: &Path, shared: &Shared) -> Result<()> {
    if is_complete(folder) {
        return Ok(());
    }
    let original = image::open(folder.join("original.jpg")).context("opening the Bing image")?.to_rgb8();

    // 1. What kind of picture is it?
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
        s.activity = "Looking at today's image".into();
        s.progress = None;
    });
    let class = classify::classify(&original);
    let scene = class.scene_info();
    log::info!("Classified as {} ({:.2}), already shows {} ({:.2}) via {}",
        class.scene, class.scene_confidence, class.original_phase, class.time_confidence, class.method);
    status::update(shared, |s| s.scene = scene.subject.to_string());

    // 2. Which model?
    let hw = hardware::detect();
    let (mut tier_key, backend) = resolve(cfg, &hw);
    log::info!("Hardware: {}; tier {tier_key}, backend {backend}", hw.describe());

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
        match engine::ensure_engine(backend, &mut prog).and_then(|exe| Ok((exe, engine::ensure_models(tier, &mut prog)?))) {
            Ok(v) => ai = Some(v),
            Err(e) => {
                log::error!("AI setup failed, using colour grading today: {e:#}");
                status::update(shared, |s| s.last_error = format!("AI model unavailable, used colour grading instead: {e:#}"));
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
    for (n, key) in order.iter().enumerate() {
        if engine::CANCEL.load(std::sync::atomic::Ordering::SeqCst) {
            anyhow::bail!("cancelled");
        }
        let phase = phases::by_key(key).unwrap();
        if folder.join(phases::file_name(key)).exists() {
            continue;
        }
        status::update(shared, |s| {
            s.activity = format!("Making {} ({} of {})", phase.label, n + 1, total);
            s.progress = Some(n as f32 / total as f32);
        });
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
pub fn image_for_phase(key: &str) -> Option<PathBuf> {
    let days = bing::local_days();
    let name = phases::file_name(key);
    days.iter()
        .map(|d| d.join(&name))
        .find(|p| p.exists())
        .or_else(|| days.first().map(|d| d.join("original.jpg")))
}
