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

/// Each model keeps its own set of a day's pictures in `<day>/sets/<model>/`, so switching
/// models (or remaking one model's set) never throws away another model's pictures.
pub fn set_dir(folder: &Path, tier: &str) -> PathBuf {
    folder.join("sets").join(tier)
}

/// A time of day's picture in one model's set.
pub fn set_file(folder: &Path, tier: &str, key: &str) -> PathBuf {
    set_dir(folder, tier).join(phases::file_name(key))
}

/// The models that have a set (complete or not) for this day.
pub fn sets_of(folder: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(folder.join("sets"))
        .map(|rd| rd.filter_map(|e| e.ok()).filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().to_string()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// Days made before v0.3.3 kept one set loose in the day folder: move it into the set of the
/// model that made it (from day.json). Safe to call any number of times.
pub fn migrate_day(folder: &Path) {
    let loose: Vec<&'static str> = phases::PHASES.iter().map(|p| p.key).filter(|k| folder.join(phases::file_name(k)).exists()).collect();
    if loose.is_empty() {
        return;
    }
    let tier = read_meta(folder).map(|m| m.tier).filter(|t| engine::TIERS.iter().any(|x| x.key == t)).unwrap_or_else(|| "basic".into());
    let dir = set_dir(folder, &tier);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    for key in loose {
        for name in [phases::file_name(key), thumb_name(key)] {
            let (from, to) = (folder.join(&name), dir.join(&name));
            if from.exists() && !to.exists() {
                let _ = std::fs::rename(&from, &to);
            }
        }
    }
}

/// The model whose pictures are shown: the one chosen in Settings ("auto" means the one this
/// computer's hardware suits).
pub fn shown_tier(cfg: &Config) -> &'static str {
    if cfg.model_tier == "auto" {
        static HW: std::sync::OnceLock<hardware::Hardware> = std::sync::OnceLock::new();
        hardware::recommend_tier(HW.get_or_init(hardware::detect))
    } else {
        engine::tier(&cfg.model_tier).key
    }
}

/// Resolve "auto" settings against the hardware.
pub fn resolve(cfg: &Config, hw: &hardware::Hardware) -> (&'static str, &'static str) {
    let tier = if cfg.model_tier == "auto" {
        hardware::recommend_tier(hw)
    } else {
        engine::tier(&cfg.model_tier).key
    };
    let wanted = match cfg.backend.as_str() {
        b @ ("cuda" | "vulkan" | "metal" | "cpu") => b,
        _ => hw.backend,
    };
    // Only backends with an engine build for this OS (e.g. "cuda" on Linux runs as Vulkan).
    (tier, engine::available_backend(wanted))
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

fn save_variant(dir: &Path, key: &str, img: &RgbImage) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    save_jpeg(img, &dir.join(phases::file_name(key)), 92)?;
    let (w, h) = img.dimensions();
    let tw = 320u32;
    let th = (h as f32 * tw as f32 / w as f32).round().max(1.0) as u32;
    let thumb = image::imageops::resize(img, tw, th, FilterType::Triangle);
    save_jpeg(&thumb, &dir.join(thumb_name(key)), 85)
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

/// Times of day still to be made for a day folder by one model.
pub fn missing(cfg: &Config, folder: &Path, tier: &str) -> Vec<&'static str> {
    generation_order(cfg).into_iter().filter(|k| !set_file(folder, tier, k).exists()).collect()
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
        migrate_day(&folder);
        if force_regenerate {
            // "Remake today's set": only the shown model's set; other models' sets stay.
            let _ = std::fs::remove_dir_all(set_dir(&folder, shown_tier(cfg)));
            return process_day_as(cfg, &folder, shared, None, Some(fresh_seed()), None);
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
        s.making_tier.clear();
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

/// A seed that differs each time, so a remake gives a new picture rather than the same one.
pub fn fresh_seed() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(7)
}

pub fn process_day(cfg: &Config, folder: &Path, shared: &Shared) -> Result<()> {
    process_day_as(cfg, folder, shared, None, None, None)
}

/// Make the missing pictures of a day with `tier` (None: the model chosen in Settings).
/// `reseed` varies the AI's seed (for remakes); `only` limits it to one time of day.
pub fn process_day_as(
    cfg: &Config,
    folder: &Path,
    shared: &Shared,
    tier: Option<&str>,
    reseed: Option<u64>,
    only: Option<&str>,
) -> Result<()> {
    migrate_day(folder);
    let wanted = tier.map(|t| engine::tier(t).key).unwrap_or_else(|| shown_tier(cfg));
    let mut todo = missing(cfg, folder, wanted);
    todo.retain(|k| only.is_none_or(|o| o == *k));
    status::update(shared, |s| s.making_tier = wanted.to_string());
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
    let (_, backend) = resolve(cfg, &hw);
    let mut tier_key = wanted;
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
    let mut order = generation_order(cfg);
    order.retain(|k| only.is_none_or(|o| o == *k));
    let seed = (seed_for(folder) ^ reseed.unwrap_or(0)) % 1_000_000_007;
    // Pictures go in the wanted model's set, even if the AI couldn't start and they're colour
    // graded instead (it says so in the status), so they don't get remade every few minutes.
    let dir = set_dir(folder, wanted);
    let total = order.len();
    let mut secs_per_image: Option<f32> = None;
    for (n, key) in order.iter().enumerate() {
        if engine::CANCEL.load(std::sync::atomic::Ordering::SeqCst) {
            anyhow::bail!("cancelled");
        }
        let phase = phases::by_key(key).unwrap();
        if dir.join(phases::file_name(key)).exists() {
            continue;
        }
        let left = order[n..].iter().filter(|k| !dir.join(phases::file_name(k)).exists()).count();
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
        save_variant(&dir, key, &img)?;
        let _ = std::fs::remove_file(folder.join(quick_name(key)));
        let took = started.elapsed().as_secs_f32();
        log::info!("Made {key} with {wanted} in {took:.0} s");
        secs_per_image = Some(match secs_per_image {
            Some(prev) => prev * 0.6 + took * 0.4,
            None => took,
        });
    }
    let _ = std::fs::remove_file(folder.join("work_input.png"));
    let _ = std::fs::remove_file(folder.join("work_output.png"));
    let meta = DayMeta { classification: class, tier: wanted.to_string(), complete: true };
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

/// A day's picture for a time of day, if one is made: the shown model's, else the newest one
/// another model made, else the quick colour version.
fn made_for_day(day: &Path, key: &str, tier: &str) -> Option<PathBuf> {
    let own = set_file(day, tier, key);
    if own.exists() {
        return Some(own);
    }
    let newest_other = sets_of(day)
        .iter()
        .map(|t| set_file(day, t, key))
        .filter_map(|p| std::fs::metadata(&p).and_then(|m| m.modified()).ok().map(|t| (t, p)))
        .max_by_key(|(t, _)| *t)
        .map(|(_, p)| p);
    newest_other.or_else(|| Some(day.join(quick_name(key))).filter(|q| q.exists()))
}

/// The best image for a time of day: the newest day that has a version of it, else the newest
/// original. While today's set is being made, the newest day's quick colour version counts too.
pub fn image_for_phase(key: &str, tier: &str) -> Option<PathBuf> {
    let days = bing::local_days();
    days.iter()
        .find_map(|d| made_for_day(d, key, tier))
        .or_else(|| days.first().map(|d| d.join("original.jpg")))
}

/// The picture for a time of day on one particular day (for the overview window), falling back
/// like the desktop does: another model's version, the quick version, then the original.
pub fn image_for_day(day: &Path, key: &str, tier: &str) -> PathBuf {
    made_for_day(day, key, tier).unwrap_or_else(|| day.join("original.jpg"))
}

#[cfg(test)]
mod set_tests {
    use super::*;

    #[test]
    fn old_days_move_into_their_models_set_and_others_fill_in() {
        let day = std::env::temp_dir().join(format!("bdd-sets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&day);
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(day.join("original.jpg"), b"o").unwrap();
        std::fs::write(day.join("01_midnight.jpg"), b"m").unwrap();
        std::fs::write(day.join("thumb_01_midnight.jpg"), b"t").unwrap();
        std::fs::write(day.join("day.json"), r#"{"classification":null,"tier":"balanced","complete":true}"#).unwrap();
        migrate_day(&day);
        // day.json didn't parse (null classification), so the loose set counts as colour grading.
        let tier = if set_file(&day, "balanced", "midnight").exists() { "balanced" } else { "basic" };
        assert!(set_file(&day, tier, "midnight").exists());
        assert!(set_dir(&day, tier).join("thumb_01_midnight.jpg").exists());
        assert!(!day.join("01_midnight.jpg").exists());
        migrate_day(&day); // twice is harmless
        // Another model's picture stands in until the shown model has made its own.
        assert_eq!(image_for_day(&day, "midnight", "quality"), set_file(&day, tier, "midnight"));
        assert_eq!(image_for_day(&day, "noon", "quality"), day.join("original.jpg"));
        let _ = std::fs::remove_dir_all(&day);
    }
}
