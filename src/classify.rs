//! Works out what kind of picture the Bing image is, and what time of day it already shows.
//!
//! Uses OpenAI's CLIP (ViT-B/32, ~600 MB, runs on the CPU in a second) for zero-shot
//! classification. If CLIP isn't available, a brightness heuristic guesses the time of day.
//! The scene changes how the AI edit is worded and how strongly it is applied.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::clip::{ClipConfig, ClipModel};
use image::{imageops::FilterType, RgbImage};
use serde::{Deserialize, Serialize};
use tokenizers::Tokenizer;

use crate::{net, paths};

const CLIP_WEIGHTS: (&str, &str) = (
    "https://huggingface.co/openai/clip-vit-base-patch32/resolve/refs%2Fpr%2F15/model.safetensors",
    "99d28a652e6ec46629ab7047a0ac82c69b1fe11e0ce672c43af65d3a9a3fc05d",
);
const CLIP_TOKENIZER: &str =
    "https://huggingface.co/openai/clip-vit-base-patch32/resolve/main/tokenizer.json";

pub struct Scene {
    pub key: &'static str,
    pub clip_label: &'static str,
    /// Words used for the scene in the edit instruction.
    pub subject: &'static str,
    /// 1.0 applies the edit fully; lower blends some of the original back in.
    pub strength: f32,
    pub city_lights: bool,
}

pub const SCENES: &[Scene] = &[
    Scene { key: "mountains", clip_label: "a photo of mountains", subject: "mountain landscape", strength: 1.0, city_lights: false },
    Scene { key: "coast", clip_label: "a photo of a coastline, beach or sea cliffs", subject: "coastal scene", strength: 1.0, city_lights: false },
    Scene { key: "seascape", clip_label: "a photo of the open ocean", subject: "seascape", strength: 1.0, city_lights: false },
    Scene { key: "lake", clip_label: "a photo of a lake or river", subject: "lake landscape", strength: 1.0, city_lights: false },
    Scene { key: "forest", clip_label: "a photo of a forest", subject: "forest", strength: 1.0, city_lights: false },
    Scene { key: "desert", clip_label: "a photo of a desert or canyon", subject: "desert landscape", strength: 1.0, city_lights: false },
    Scene { key: "snow", clip_label: "a photo of a snowy winter landscape", subject: "snowy landscape", strength: 1.0, city_lights: false },
    Scene { key: "countryside", clip_label: "a photo of fields, hills or countryside", subject: "countryside landscape", strength: 1.0, city_lights: false },
    Scene { key: "city", clip_label: "a photo of a city skyline", subject: "city skyline", strength: 1.0, city_lights: true },
    Scene { key: "architecture", clip_label: "a photo of a famous building, castle or landmark", subject: "landmark", strength: 1.0, city_lights: true },
    Scene { key: "village", clip_label: "a photo of a village or town", subject: "town", strength: 1.0, city_lights: true },
    Scene { key: "aerial", clip_label: "an aerial photo taken from above", subject: "aerial view", strength: 0.95, city_lights: false },
    Scene { key: "wildlife", clip_label: "a close-up photo of an animal", subject: "wildlife photo", strength: 0.85, city_lights: false },
    Scene { key: "macro", clip_label: "a close-up photo of flowers, plants or insects", subject: "close-up nature photo", strength: 0.75, city_lights: false },
    Scene { key: "underwater", clip_label: "an underwater photo", subject: "underwater scene", strength: 0.5, city_lights: false },
    Scene { key: "sky", clip_label: "a photo of the night sky, stars or aurora", subject: "sky scene", strength: 0.9, city_lights: false },
];

pub const GENERAL: Scene =
    Scene { key: "general", clip_label: "", subject: "scene", strength: 0.95, city_lights: false };

/// CLIP prompt -> the phase that best matches what the original already shows.
const TIME_LABELS: &[(&str, &str)] = &[
    ("a photo taken at night in the dark", "night"),
    ("a photo taken at dusk during blue hour twilight", "evening_twilight"),
    ("a photo taken at sunset or sunrise with an orange sky", "sunset"),
    ("a photo taken in warm golden hour light", "late_afternoon"),
    ("a photo taken in bright midday sunlight", "noon"),
    ("a photo taken during the day under a cloudy sky", "afternoon"),
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Classification {
    pub scene: String,
    pub scene_confidence: f32,
    pub original_phase: String,
    pub time_confidence: f32,
    pub method: String,
}

impl Classification {
    pub fn scene_info(&self) -> &'static Scene {
        SCENES.iter().find(|s| s.key == self.scene).unwrap_or(&GENERAL)
    }
}

fn clip_dir() -> PathBuf {
    paths::models_dir().join("clip-vit-base-patch32")
}

/// Download CLIP if needed (~600 MB, once).
pub fn ensure_model(progress: &mut dyn FnMut(u64, Option<u64>)) -> Result<()> {
    let dir = clip_dir();
    let weights = dir.join("model.safetensors");
    if !weights.exists() {
        net::download(CLIP_WEIGHTS.0, &weights, Some(CLIP_WEIGHTS.1), &mut *progress)?;
    }
    let tok = dir.join("tokenizer.json");
    if !tok.exists() {
        net::download(CLIP_TOKENIZER, &tok, None, |_, _| {})?;
    }
    Ok(())
}

pub fn classify(img: &RgbImage) -> Classification {
    match clip_classify(img, &clip_dir()) {
        Ok(c) => c,
        Err(e) => {
            log::info!("CLIP unavailable ({e:#}); using brightness heuristic");
            heuristic(img)
        }
    }
}

fn clip_classify(img: &RgbImage, dir: &Path) -> Result<Classification> {
    let device = Device::Cpu;
    let config = ClipConfig::vit_base_patch32();
    let vb = unsafe {
        VarBuilder::from_mmaped_safetensors(&[dir.join("model.safetensors")], DType::F32, &device)?
    };
    let model = ClipModel::new(vb, &config)?;
    let tokenizer = Tokenizer::from_file(dir.join("tokenizer.json")).map_err(|e| anyhow!("{e}"))?;
    let pixels = preprocess(img, config.image_size, &device)?;

    let probs = |labels: Vec<&str>| -> Result<Vec<f32>> {
        let ids = tokenize(&tokenizer, &labels, &device)?;
        let (_, logits_per_image) = model.forward(&pixels, &ids)?;
        let p = candle_nn::ops::softmax(&logits_per_image, 1)?;
        Ok(p.squeeze(0)?.to_vec1::<f32>()?)
    };
    let sp = probs(SCENES.iter().map(|s| s.clip_label).collect())?;
    let tp = probs(TIME_LABELS.iter().map(|t| t.0).collect())?;
    let argmax = |v: &[f32]| v.iter().enumerate().fold((0, f32::MIN), |b, (i, &x)| if x > b.1 { (i, x) } else { b });
    let (si, sc) = argmax(&sp);
    let (ti, tc) = argmax(&tp);
    Ok(Classification {
        scene: if sc >= 0.2 { SCENES[si].key } else { GENERAL.key }.to_string(),
        scene_confidence: sc,
        original_phase: TIME_LABELS[ti].1.to_string(),
        time_confidence: tc,
        method: "clip".into(),
    })
}

fn tokenize(tok: &Tokenizer, labels: &[&str], device: &Device) -> Result<Tensor> {
    let pad = *tok.get_vocab(true).get("<|endoftext|>").ok_or_else(|| anyhow!("no pad token"))?;
    let mut rows: Vec<Vec<u32>> = Vec::new();
    for l in labels {
        rows.push(tok.encode(*l, true).map_err(|e| anyhow!("{e}"))?.get_ids().to_vec());
    }
    let max = rows.iter().map(|r| r.len()).max().unwrap_or(1);
    for r in rows.iter_mut() {
        r.resize(max, pad);
    }
    Ok(Tensor::new(rows, device)?)
}

/// Centre-crop to a square, resize to 224 and normalise the way CLIP was trained.
fn preprocess(img: &RgbImage, size: usize, device: &Device) -> Result<Tensor> {
    let (w, h) = img.dimensions();
    let side = w.min(h);
    let crop = image::imageops::crop_imm(img, (w - side) / 2, (h - side) / 2, side, side).to_image();
    let small = image::imageops::resize(&crop, size as u32, size as u32, FilterType::Triangle);
    let mean = [0.48145466f32, 0.4578275, 0.40821073];
    let std = [0.26862954f32, 0.26130258, 0.27577711];
    let mut data = vec![0f32; 3 * size * size];
    for (x, y, p) in small.enumerate_pixels() {
        for c in 0..3 {
            data[c * size * size + y as usize * size + x as usize] = (p.0[c] as f32 / 255.0 - mean[c]) / std[c];
        }
    }
    Ok(Tensor::from_vec(data, (1, 3, size, size), device)?)
}

pub fn heuristic(img: &RgbImage) -> Classification {
    let small = image::imageops::resize(img, 96, 54, FilterType::Triangle);
    let n = (96 * 54) as f32;
    let lum = small.pixels().map(|p| p.0.iter().map(|&v| v as f32).sum::<f32>() / 765.0).sum::<f32>() / n;
    let top: Vec<_> = small.enumerate_pixels().filter(|(_, y, _)| *y < 18).map(|(_, _, p)| p.0).collect();
    let avg = |c: usize| top.iter().map(|p| p[c] as f32).sum::<f32>() / top.len() as f32;
    let (r, g, b) = (avg(0), avg(1), avg(2));
    let phase = if lum < 0.18 {
        "night"
    } else if r > b * 1.25 && r > g * 1.1 {
        "sunset"
    } else if lum < 0.3 && b > r {
        "evening_twilight"
    } else {
        "noon"
    };
    Classification {
        scene: GENERAL.key.into(),
        scene_confidence: 0.0,
        original_phase: phase.into(),
        time_confidence: 0.3,
        method: "heuristic".into(),
    }
}
