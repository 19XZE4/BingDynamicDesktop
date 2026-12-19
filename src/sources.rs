//! Where the daily picture comes from: Bing (default), Wikipedia's picture of the day,
//! NASA's Astronomy Picture of the Day, or the user's own web address or folder.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use chrono::{Datelike, Local};
use image::imageops::FilterType;
use serde::Deserialize;

use crate::bing::{self, DayInfo};
use crate::config::Config;
use crate::{net, pipeline};

pub const SOURCES: &[(&str, &str)] = &[
    ("bing", "Bing"),
    ("wikipedia", "Wikipedia picture of the day"),
    ("apod", "NASA picture of the day"),
    ("custom", "My own source"),
];

/// Largest width kept for a source picture (some Wikipedia files are enormous).
const MAX_WIDTH: u32 = 3840;

/// Today's picture, from the chosen source or (if allowed) the next one that has a picture.
pub fn fetch_today(cfg: &Config) -> Result<(PathBuf, DayInfo)> {
    let mut order: Vec<&str> = vec![cfg.source.as_str()];
    if cfg.source_fallback {
        for (k, _) in SOURCES {
            if *k != "custom" && !order.contains(k) {
                order.push(k);
            }
        }
    }
    let mut last = None;
    for src in order {
        match fetch_from(cfg, src) {
            Ok(v) => return Ok(v),
            Err(e) => {
                log::warn!("No picture from {src}: {e:#}");
                last = Some(e.context(format!("getting today's picture from {}", label(src))));
            }
        }
    }
    Err(last.unwrap_or_else(|| anyhow!("no picture source")))
}

pub fn label(key: &str) -> &'static str {
    SOURCES.iter().find(|(k, _)| *k == key).map(|(_, l)| *l).unwrap_or("Bing")
}

/// Check that a source works without saving anything (the "Test it" button).
pub fn test(cfg: &Config, key: &str) -> Result<String> {
    let found = resolve(cfg, key)?;
    Ok(format!("Works: {}", if found.title.is_empty() { found.location } else { found.title }))
}

struct Found {
    date: String,
    title: String,
    copyright: String,
    /// A web address or a local file.
    location: String,
}

fn today() -> String {
    Local::now().format("%Y%m%d").to_string()
}

fn fetch_from(cfg: &Config, key: &str) -> Result<(PathBuf, DayInfo)> {
    if key == "bing" {
        return bing::download_today(&cfg.bing_market, cfg.download_uhd);
    }
    // Reuse today's picture if it already came from this source.
    let folder = bing::day_folder(&today());
    if folder.join("original.jpg").exists() {
        if let Some(info) = bing::read_info(&folder) {
            if info.source == key {
                return Ok((folder, info));
            }
        }
    }
    let found = resolve(cfg, key)?;
    let tmp_dir = folder.with_extension("incoming");
    std::fs::create_dir_all(&tmp_dir)?;
    let incoming = tmp_dir.join("picture");
    if found.location.starts_with("http://") || found.location.starts_with("https://") {
        net::download(&found.location, &incoming, None, |_, _| {})?;
    } else {
        std::fs::copy(&found.location, &incoming).with_context(|| format!("copying {}", found.location))?;
    }
    let result = (|| -> Result<(PathBuf, DayInfo)> {
        let img = image::ImageReader::open(&incoming)?.with_guessed_format()?.decode()
            .context("the source didn't give a picture Bing Dynamic Desktop can read (JPEG or PNG)")?
            .to_rgb8();
        let img = if img.width() > MAX_WIDTH {
            let h = (img.height() as f32 * MAX_WIDTH as f32 / img.width() as f32).round() as u32;
            image::imageops::resize(&img, MAX_WIDTH, h, FilterType::Lanczos3)
        } else {
            img
        };
        if img.width() < 640 || img.height() < 360 {
            bail!("the picture is too small for a wallpaper ({}x{})", img.width(), img.height());
        }
        if folder.exists() {
            let _ = std::fs::remove_dir_all(&folder);
        }
        std::fs::create_dir_all(&folder)?;
        pipeline::save_jpeg(&img, &folder.join("original.jpg"), 94)?;
        let info = DayInfo {
            date: found.date.clone(),
            source: key.to_string(),
            title: found.title.clone(),
            copyright: found.copyright.clone(),
            url: found.location.clone(),
        };
        std::fs::write(folder.join("bing.json"), serde_json::to_string_pretty(&info)?)?;
        log::info!("Got today's picture from {key}: {}", info.title);
        Ok((folder.clone(), info))
    })();
    let _ = std::fs::remove_dir_all(&tmp_dir);
    result
}

fn resolve(cfg: &Config, key: &str) -> Result<Found> {
    match key {
        "bing" => {
            #[derive(Deserialize)]
            struct A {
                images: Vec<I>,
            }
            #[derive(Deserialize)]
            struct I {
                startdate: String,
                url: String,
                #[serde(default)]
                title: String,
                #[serde(default)]
                copyright: String,
            }
            let url = format!("https://www.bing.com/HPImageArchive.aspx?format=js&idx=0&n=1&mkt={}", cfg.bing_market);
            let a: A = net::get_json(&url)?;
            let i = a.images.into_iter().next().ok_or_else(|| anyhow!("Bing returned no image"))?;
            Ok(Found { date: i.startdate, title: i.title, copyright: i.copyright, location: format!("https://www.bing.com{}", i.url) })
        }
        "wikipedia" => wikipedia(),
        "apod" => apod(),
        "custom" => custom(&cfg.custom_source),
        other => bail!("unknown picture source {other}"),
    }
}

fn wikipedia() -> Result<Found> {
    #[derive(Deserialize)]
    struct Feed {
        image: Option<Img>,
    }
    #[derive(Deserialize)]
    struct Img {
        #[serde(default)]
        title: String,
        image: Option<Src>,
        thumbnail: Option<Src>,
        description: Option<Text>,
        artist: Option<Text>,
    }
    #[derive(Deserialize)]
    struct Src {
        source: String,
        #[serde(default)]
        width: u32,
    }
    #[derive(Deserialize)]
    struct Text {
        #[serde(default)]
        text: String,
    }
    let d = Local::now();
    let url = format!("https://en.wikipedia.org/api/rest_v1/feed/featured/{}/{:02}/{:02}", d.year(), d.month(), d.day());
    let feed: Feed = net::get_json(&url)?;
    let img = feed.image.ok_or_else(|| anyhow!("Wikipedia has no picture of the day yet"))?;
    let full = img.image.ok_or_else(|| anyhow!("Wikipedia's picture of the day has no file"))?;
    let lower = full.source.to_ascii_lowercase();
    let location = if lower.ends_with(".jpg") || lower.ends_with(".jpeg") || lower.ends_with(".png") {
        full.source
    } else if let Some(t) = img.thumbnail {
        // Not a photo file (e.g. TIFF or SVG): ask Wikimedia for a large JPEG/PNG rendering.
        let w = full.width.clamp(1, MAX_WIDTH);
        match t.source.rfind('/').and_then(|i| t.source[i..].find("px-").map(|j| (i, i + j))) {
            Some((slash, px)) => format!("{}/{w}{}", &t.source[..slash], &t.source[px..]),
            None => t.source,
        }
    } else {
        bail!("Wikipedia's picture of the day isn't a photo today");
    };
    let title = img.description.map(|t| t.text).filter(|t| !t.is_empty()).unwrap_or_else(|| {
        img.title.trim_start_matches("File:").rsplit_once('.').map(|(a, _)| a.to_string()).unwrap_or(img.title.clone())
    });
    let title: String = title.chars().take(90).collect();
    Ok(Found { date: today(), title, copyright: img.artist.map(|a| a.text).unwrap_or_default(), location })
}

fn apod() -> Result<Found> {
    #[derive(Deserialize)]
    struct Apod {
        media_type: String,
        url: String,
        #[serde(default)]
        hdurl: Option<String>,
        #[serde(default)]
        title: String,
        #[serde(default)]
        copyright: String,
    }
    let a: Apod = net::get_json("https://api.nasa.gov/planetary/apod?api_key=DEMO_KEY")?;
    if a.media_type != "image" {
        bail!("NASA's picture of the day is a {} today, not a picture", a.media_type);
    }
    Ok(Found { date: today(), title: a.title, copyright: a.copyright.trim().to_string(), location: a.hdurl.unwrap_or(a.url) })
}

fn is_picture(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png"))
}

fn custom(src: &str) -> Result<Found> {
    let src = src.trim().trim_matches('"');
    if src.is_empty() {
        bail!("enter a web address or a folder for your own source first");
    }
    if src.starts_with("http://") || src.starts_with("https://") {
        let name = src.rsplit('/').next().unwrap_or(src);
        return Ok(Found { date: today(), title: name.to_string(), copyright: String::new(), location: src.to_string() });
    }
    let p = Path::new(src);
    if p.is_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(p)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|f| f.is_file() && is_picture(f))
            .collect();
        files.sort();
        if files.is_empty() {
            bail!("no JPEG or PNG pictures in {src}");
        }
        // A different picture each day, going through the folder in order.
        let day = Local::now().date_naive().num_days_from_ce() as usize;
        let f = &files[day % files.len()];
        let title = f.file_stem().and_then(|s| s.to_str()).unwrap_or("").replace(['_', '-'], " ");
        return Ok(Found { date: today(), title, copyright: String::new(), location: f.display().to_string() });
    }
    if p.is_file() && is_picture(p) {
        let title = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
        return Ok(Found { date: today(), title, copyright: String::new(), location: src.to_string() });
    }
    bail!("{src} isn't a web address, a picture or a folder of pictures")
}
