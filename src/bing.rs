//! Downloads Bing's image of the day.

use std::path::PathBuf;

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};

use crate::{net, paths};

#[derive(Debug, Deserialize)]
struct Archive {
    images: Vec<ArchiveImage>,
}

#[derive(Debug, Deserialize)]
struct ArchiveImage {
    startdate: String,
    url: String,
    urlbase: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    copyright: String,
}

/// What we keep about a day's image, saved as bing.json next to original.jpg.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DayInfo {
    pub date: String, // YYYYMMDD
    /// bing | wikipedia | apod | custom
    #[serde(default = "default_source")]
    pub source: String,
    pub title: String,
    pub copyright: String,
    pub url: String,
}

fn default_source() -> String {
    "bing".into()
}

pub fn read_info(folder: &std::path::Path) -> Option<DayInfo> {
    std::fs::read_to_string(folder.join("bing.json")).ok().and_then(|t| serde_json::from_str(&t).ok())
}

pub fn day_folder(date: &str) -> PathBuf {
    let d = if date.len() == 8 {
        format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..])
    } else {
        date.to_string()
    };
    paths::images_dir().join(d)
}

fn fetch_meta(market: &str) -> Result<ArchiveImage> {
    let url = format!("https://www.bing.com/HPImageArchive.aspx?format=js&idx=0&n=1&mkt={market}");
    let archive: Archive = net::get_json(&url).context("asking Bing for today's image")?;
    archive.images.into_iter().next().ok_or_else(|| anyhow!("Bing returned no image"))
}

/// Download today's image once; later calls reuse the local copy. Returns the day folder.
pub fn download_today(market: &str, uhd: bool) -> Result<(PathBuf, DayInfo)> {
    let meta = fetch_meta(market)?;
    let folder = day_folder(&meta.startdate);
    let info_file = folder.join("bing.json");
    let original = folder.join("original.jpg");
    if original.exists() {
        if let Some(info) = read_info(&folder) {
            if info.source == "bing" {
                return Ok((folder, info));
            }
        }
        // Another source's picture is there: Bing's replaces it.
        let _ = std::fs::remove_dir_all(&folder);
    }
    std::fs::create_dir_all(&folder)?;
    let base = format!("https://www.bing.com{}", meta.urlbase);
    let mut candidates = Vec::new();
    if uhd {
        candidates.push(format!("{base}_UHD.jpg"));
    }
    candidates.push(format!("{base}_1920x1080.jpg"));
    candidates.push(format!("https://www.bing.com{}", meta.url));

    let mut last_err = None;
    for url in candidates {
        match net::download(&url, &original, None, |_, _| {}) {
            Ok(()) => {
                let info = DayInfo {
                    date: meta.startdate.clone(),
                    source: "bing".into(),
                    title: meta.title.clone(),
                    copyright: meta.copyright.clone(),
                    url,
                };
                std::fs::write(&info_file, serde_json::to_string_pretty(&info)?)?;
                log::info!("Downloaded Bing image {}: {}", info.date, info.copyright);
                return Ok((folder, info));
            }
            Err(e) => {
                log::info!("Download failed for {url}: {e:#}");
                last_err = Some(e);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("no download candidates")))
}

/// Local day folders that have an original, newest first.
pub fn local_days() -> Vec<PathBuf> {
    let mut days: Vec<PathBuf> = std::fs::read_dir(paths::images_dir())
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.join("original.jpg").exists())
                .collect()
        })
        .unwrap_or_default();
    days.sort();
    days.reverse();
    days
}

/// A short title for a day, e.g. "Lake Bled, Slovenia".
pub fn short_title(info: &DayInfo) -> String {
    let t = if info.title.is_empty() { &info.copyright } else { &info.title };
    t.split(" (©").next().unwrap_or(t).trim().to_string()
}

/// Delete day folders beyond the newest `keep`.
pub fn cleanup(keep: usize) {
    for old in local_days().into_iter().skip(keep.max(1)) {
        log::info!("Removing old images {}", old.display());
        let _ = std::fs::remove_dir_all(old);
    }
}
