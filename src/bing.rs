//! Downloads Bing's image of the day.

use std::path::PathBuf;

use anyhow::{anyhow, bail, Context, Result};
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

/// True for a date in Bing's YYYYMMDD form: exactly 8 digits.
fn valid_date(date: &str) -> bool {
    date.len() == 8 && date.bytes().all(|c| c.is_ascii_digit())
}

pub fn day_folder(date: &str) -> PathBuf {
    let d = if valid_date(date) {
        format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..])
    } else {
        // Whatever it is, it must stay a plain folder name inside the images folder.
        let safe: String = date.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        if safe.is_empty() { "unknown".to_string() } else { safe }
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
    // The date becomes a folder name (and that folder may get deleted below), so only accept
    // the plain YYYYMMDD form.
    if !valid_date(&meta.startdate) {
        let shown: String = meta.startdate.chars().take(20).collect();
        bail!("Bing sent an unexpected date ({shown:?})");
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_dates_become_folders() {
        assert!(valid_date("20261219"));
        for bad in ["2026121", "202612190", "../../x1", "2026-12-1", "２０２６", "2026121a", ""] {
            assert!(!valid_date(bad), "{bad:?}");
        }
        assert!(day_folder("20261219").ends_with("2026-12-19"));
        let odd = day_folder("../../Windows");
        assert_eq!(odd.parent().unwrap(), paths::images_dir());
        assert_eq!(odd.file_name().unwrap(), "Windows");
        assert_eq!(day_folder("C:\\").file_name().unwrap(), "C");
        assert_eq!(day_folder("/..").file_name().unwrap(), "unknown");
    }
}
