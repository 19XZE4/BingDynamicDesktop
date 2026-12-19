//! HTTP helpers: a shared client and resumable, verified downloads with progress.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::Agent;

/// Says what the app is and where to find it (Wikimedia refuses requests without this).
pub const USER_AGENT: &str =
    concat!("BingDynamicDesktop/", env!("CARGO_PKG_VERSION"), " (+https://github.com/19XZE4/BingDynamicDesktop)");

pub fn agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            .tls_config(
                // The system's own certificate store (on Windows, schannel with ureq's bundled roots
                // swapped in can reject valid sites).
                TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build(),
            )
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_body(Some(Duration::from_secs(120)))
            .user_agent(USER_AGENT)
            .build()
            .into()
    })
}

pub fn get_json<T: serde::de::DeserializeOwned>(url: &str) -> Result<T> {
    let mut resp = agent().get(url).call().with_context(|| format!("GET {url}"))?;
    Ok(resp.body_mut().with_config().limit(32 * 1024 * 1024).read_json::<T>()?)
}

pub fn get_text(url: &str) -> Result<String> {
    let mut resp = agent().get(url).call().with_context(|| format!("GET {url}"))?;
    Ok(resp.body_mut().with_config().limit(4 * 1024 * 1024).read_to_string()?)
}

/// Download `url` to `dest`, resuming a previous partial download (`dest.part`).
/// `progress(done, total)` is called as bytes arrive. If `sha256` is given the file is verified.
pub fn download(
    url: &str,
    dest: &Path,
    sha256: Option<&str>,
    progress: impl FnMut(u64, Option<u64>),
) -> Result<()> {
    download_cancellable(url, dest, sha256, progress, None)
}

/// Like `download`, but stops (keeping the partial file for later) when `cancel` is set.
pub fn download_cancellable(
    url: &str,
    dest: &Path,
    sha256: Option<&str>,
    mut progress: impl FnMut(u64, Option<u64>),
    cancel: Option<&AtomicBool>,
) -> Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let part = dest.with_extension(format!(
        "{}.part",
        dest.extension().and_then(|e| e.to_str()).unwrap_or("")
    ));
    let mut have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);

    let mut req = agent().get(url);
    if have > 0 {
        req = req.header("Range", &format!("bytes={have}-"));
    }
    let resp = req.call().with_context(|| format!("GET {url}"))?;
    let resumed = resp.status().as_u16() == 206;
    if !resumed {
        have = 0;
    }
    let remaining: Option<u64> = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok());
    let total = remaining.map(|r| r + have);

    let mut file: File = if resumed {
        OpenOptions::new().append(true).open(&part)?
    } else {
        File::create(&part)?
    };
    let mut reader = resp.into_body().into_reader();
    let mut buf = vec![0u8; 1 << 20];
    let mut done = have;
    let mut last_report = 0u64;
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            bail!("cancelled");
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        done += n as u64;
        if done - last_report > 2 << 20 {
            progress(done, total);
            last_report = done;
        }
    }
    file.flush()?;
    drop(file);
    progress(done, total);
    if let Some(t) = total {
        if done != t {
            bail!("download of {url} stopped early ({done} of {t} bytes); it will resume next time");
        }
    }
    if let Some(expected) = sha256 {
        let actual = sha256_file(&part)?;
        if !actual.eq_ignore_ascii_case(expected) {
            let _ = std::fs::remove_file(&part);
            bail!("checksum mismatch for {url}");
        }
    }
    std::fs::rename(&part, dest)?;
    Ok(())
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}
