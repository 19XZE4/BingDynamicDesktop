//! Self-updates from the project's GitHub Releases: find a newer release, download its zip for
//! this system, and swap the new exe (and WebView2Loader.dll) in next to the running one.
//! A running exe can be renamed but not overwritten, so the old files become `*.old` and are
//! deleted on the next start.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;

use crate::{net, paths};

pub const REPO: &str = "19XZE4/BingDynamicDesktop";

#[derive(Debug, Clone, serde::Serialize)]
pub struct Release {
    /// "0.3.1" (no leading v).
    pub version: String,
    pub tag: String,
    pub notes: String,
    /// The release's page on GitHub.
    pub url: String,
    pub asset_url: String,
    pub asset_name: String,
    pub size: u64,
    pub sha256: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    /// "sha256:<hex>" on newer GitHub releases.
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

/// The key used in asset names for this system: windows, linux or macos.
fn os_key() -> &'static str {
    match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "macos",
        _ => "linux",
    }
}

/// The binary's name inside a release zip.
fn binary_name(os: &str) -> &'static str {
    if os == "windows" {
        "bing-dynamic-desktop.exe"
    } else {
        "bing-dynamic-desktop"
    }
}

/// Turn a GitHub release into a `Release` with the zip for `os`, if it has one.
fn pick(rel: &GhRelease, os: &str) -> Option<Release> {
    if rel.draft || rel.prerelease {
        return None;
    }
    let asset = rel.assets.iter().find(|a| {
        let n = a.name.to_lowercase();
        n.ends_with(".zip") && n.contains(&format!("-{os}"))
    })?;
    Some(Release {
        version: rel.tag_name.trim_start_matches(['v', 'V']).to_string(),
        tag: rel.tag_name.clone(),
        notes: rel.body.clone().unwrap_or_default(),
        url: rel.html_url.clone(),
        asset_url: asset.browser_download_url.clone(),
        asset_name: asset.name.clone(),
        size: asset.size,
        sha256: asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).map(str::to_string),
    })
}

/// Split "v1.2.3-beta" into ([1, 2, 3], has_suffix).
fn parts(v: &str) -> ([u64; 3], bool) {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let (core, suffix) = match v.split_once(['-', '+']) {
        Some((c, s)) => (c, !s.is_empty()),
        None => (v, false),
    };
    let mut out = [0u64; 3];
    for (slot, p) in out.iter_mut().zip(core.split('.')) {
        *slot = p.trim().parse().unwrap_or(0);
    }
    (out, suffix)
}

/// True when version `a` is newer than `b` ("0.3.1-beta" counts as older than "0.3.1").
pub fn is_newer(a: &str, b: &str) -> bool {
    let (pa, sa) = parts(a);
    let (pb, sb) = parts(b);
    if pa != pb {
        return pa > pb;
    }
    !sa && sb
}

/// The latest release, if it's newer than this build and has a download for this system.
pub fn check() -> Result<Option<Release>> {
    let mut url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    if let Some(u) = test_url() {
        url = u;
    }
    let rel: GhRelease = match net::get_json(&url) {
        Ok(r) => r,
        Err(e) if e.chain().any(|c| matches!(c.downcast_ref::<ureq::Error>(), Some(ureq::Error::StatusCode(404)))) => {
            return Ok(None); // no releases yet
        }
        Err(e) => return Err(e.context("checking GitHub for updates")),
    };
    Ok(pick(&rel, os_key()).filter(|r| is_newer(&r.version, env!("CARGO_PKG_VERSION"))))
}

/// Testing aid: `BDD_UPDATE_URL` points the check at a server on this computer (any URL in
/// debug builds). Release builds only accept 127.0.0.1, so it can't be used to fetch from elsewhere.
pub fn test_url() -> Option<String> {
    let u = std::env::var("BDD_UPDATE_URL").ok()?;
    (cfg!(debug_assertions) || u.starts_with("http://127.0.0.1:")).then_some(u)
}

fn update_dir() -> PathBuf {
    paths::data_dir().join("update")
}

/// Download the release's zip and unpack the program files into `update/<version>-<pid>/`.
/// Each process gets its own file names, so a manual update and the automatic one never
/// write to the same files.
pub fn download(rel: &Release, progress: impl FnMut(u64, Option<u64>), cancel: &AtomicBool) -> Result<PathBuf> {
    let dir = update_dir();
    std::fs::create_dir_all(&dir)?;
    let tag = format!("{}-{}", rel.version, std::process::id());
    let zip_path = dir.join(format!("{tag}.zip"));
    net::download_cancellable(&rel.asset_url, &zip_path, rel.sha256.as_deref(), progress, Some(cancel))?;
    let staged = dir.join(&tag);
    let _ = std::fs::remove_dir_all(&staged);
    std::fs::create_dir_all(&staged)?;
    let found = extract_program(&zip_path, &staged, binary_name(os_key()));
    let _ = std::fs::remove_file(&zip_path);
    if !found? {
        bail!("the update download has no {}", binary_name(os_key()));
    }
    Ok(staged)
}

/// Pull the binary and WebView2Loader.dll out of the zip (whatever folder they're in).
/// Returns whether the binary was found.
fn extract_program(zip_path: &Path, dest: &Path, binary: &str) -> Result<bool> {
    let file = std::fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file).context("the update download isn't a valid zip")?;
    let mut found = false;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let Some(name) = entry.enclosed_name().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string())) else {
            continue;
        };
        if name.eq_ignore_ascii_case("WebView2Loader.dll") {
            // A loader DLL built for another CPU stops the app from starting at all (0xc000007b),
            // so keep the one that's already installed rather than swap in a wrong one.
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut bytes)?;
            if pe_machine(&bytes) != Some(NATIVE_PE_MACHINE) {
                log::warn!("The update's WebView2Loader.dll is for another CPU; keeping the current one");
                continue;
            }
            std::fs::write(dest.join(&name), &bytes)?;
        } else if name.eq_ignore_ascii_case(binary) {
            let mut f = std::fs::File::create(dest.join(&name))?;
            std::io::copy(&mut entry, &mut f)?;
            found = true;
        }
    }
    Ok(found)
}

/// The PE "Machine" value for the CPU this build runs on.
const NATIVE_PE_MACHINE: u16 = if cfg!(target_arch = "aarch64") {
    0xAA64
} else if cfg!(target_arch = "x86") {
    0x014C
} else {
    0x8664
};

/// The CPU a Windows PE file (exe/dll) was built for, or None if it isn't one.
fn pe_machine(bytes: &[u8]) -> Option<u16> {
    if bytes.get(0..2)? != b"MZ" {
        return None;
    }
    let off = u32::from_le_bytes(bytes.get(0x3C..0x40)?.try_into().ok()?) as usize;
    if bytes.get(off..off + 4)? != b"PE\0\0" {
        return None;
    }
    Some(u16::from_le_bytes(bytes.get(off + 4..off + 6)?.try_into().ok()?))
}

/// What `install` changed, so it can be undone if the new version won't start.
#[derive(Debug, Default)]
pub struct Installed {
    /// (old file moved aside, its original place)
    moved: Vec<(PathBuf, PathBuf)>,
    /// New files now in place.
    written: Vec<PathBuf>,
}

/// Swap the staged files in next to the running exe.
pub fn install(staged: &Path) -> Result<Installed> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().ok_or_else(|| anyhow!("can't tell where the program is"))?;
    let exe_name = exe.file_name().ok_or_else(|| anyhow!("can't tell the program's name"))?.to_string_lossy().to_string();
    install_into(staged, dir, &exe_name)
}

/// Put the old files back (when the new version couldn't be started).
pub fn rollback(done: &Installed) {
    for w in &done.written {
        let _ = std::fs::remove_file(w);
    }
    for (old, orig) in done.moved.iter().rev() {
        let _ = std::fs::rename(old, orig);
    }
}

/// Move `path` out of the way as `<name>.old` (or a numbered name if that one is locked).
fn move_aside(path: &Path) -> Result<PathBuf> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
    let mut target = path.with_file_name(format!("{name}.old"));
    if target.exists() && std::fs::remove_file(&target).is_err() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        target = path.with_file_name(format!("{name}.old2-{stamp}"));
    }
    std::fs::rename(path, &target).with_context(|| format!("moving {} aside", path.display()))?;
    Ok(target)
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
    p.with_file_name(format!("{name}{suffix}"))
}

fn install_into(staged: &Path, target_dir: &Path, exe_name: &str) -> Result<Installed> {
    let binary = binary_name(os_key());
    let mut files: Vec<(PathBuf, PathBuf)> = Vec::new(); // (new file, where it goes)
    for entry in std::fs::read_dir(staged)? {
        let src = entry?.path();
        let Some(name) = src.file_name().map(|n| n.to_string_lossy().to_string()) else { continue };
        let dest_name = if name.eq_ignore_ascii_case(binary) { exe_name.to_string() } else { name };
        files.push((src, target_dir.join(dest_name)));
    }
    if !files.iter().any(|(_, d)| d.file_name().is_some_and(|n| n.to_string_lossy() == exe_name)) {
        bail!("the staged update has no program file");
    }
    // 1. Copy every new file in beside its target as "<name>.new". This is the slow part (and
    //    where antivirus scanning happens); nothing the app needs is touched yet.
    let mut fresh: Vec<PathBuf> = Vec::new();
    let copied = (|| -> Result<()> {
        for (src, dest) in &files {
            let tmp = with_suffix(dest, ".new");
            let _ = std::fs::remove_file(&tmp);
            std::fs::copy(src, &tmp).with_context(|| format!("copying in {}", dest.display()))?;
            fresh.push(tmp.clone());
            #[cfg(unix)]
            if dest.file_name().is_some_and(|n| n.to_string_lossy() == exe_name) {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
            }
        }
        Ok(())
    })();
    if let Err(e) = copied {
        for f in &fresh {
            let _ = std::fs::remove_file(f);
        }
        return Err(e);
    }
    // 2. Swap: move each old file aside and rename the new one into place (two quick renames
    //    per file). Undone in reverse if anything fails.
    let mut done = Installed::default();
    let swapped = (|| -> Result<()> {
        for (_, dest) in &files {
            if dest.exists() {
                done.moved.push((move_aside(dest)?, dest.clone()));
            }
            std::fs::rename(with_suffix(dest, ".new"), dest).with_context(|| format!("putting {} in place", dest.display()))?;
            done.written.push(dest.clone());
        }
        Ok(())
    })();
    if let Err(e) = swapped {
        rollback(&done);
        for f in &fresh {
            let _ = std::fs::remove_file(f);
        }
        return Err(e);
    }
    Ok(done)
}

/// Remove files left by an update: the app's own `.old`/`.new` files next to the exe, and
/// downloads or staged folders in `update/` that aren't newer than this build.
pub fn cleanup() {
    if let Ok(exe) = std::env::current_exe() {
        if let (Some(dir), Some(name)) = (exe.parent(), exe.file_name()) {
            cleanup_dir(dir, &name.to_string_lossy());
        }
    }
    if let Ok(rd) = std::fs::read_dir(update_dir()) {
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            let stem = name.trim_end_matches(".part").trim_end_matches(".zip");
            if !is_newer(stem, env!("CARGO_PKG_VERSION")) {
                let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            }
        }
    }
}

/// Only ever touches the app's own leftovers (the exe may sit in a folder full of other files).
fn cleanup_dir(dir: &Path, exe_name: &str) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let ours = [exe_name, "WebView2Loader.dll"].iter().any(|own| {
            let n = name.to_lowercase();
            let o = own.to_lowercase();
            n == format!("{o}.old") || n == format!("{o}.new") || n.starts_with(&format!("{o}.old2-"))
        });
        if ours {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// After `install`: start the new background app (it waits for this copy to quit) and, if asked,
/// reopen the window. `exe` is the program's path from before the swap. Fails only if the new
/// background app couldn't be started (then the caller should `rollback`).
pub fn relaunch(exe: &Path, window_too: bool) -> std::io::Result<()> {
    std::process::Command::new(exe).args(["--background", "--wait-instance"]).spawn()?;
    if window_too {
        if let Err(e) = std::process::Command::new(exe).args(["--settings", "--wait-instance"]).spawn() {
            log::warn!("Couldn't reopen the window after the update: {e}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pe_machine_reads_cpu() {
        // Minimal PE headers: "MZ", e_lfanew at 0x3C, then "PE\0\0" + machine.
        let pe = |machine: u16| {
            let mut b = vec![0u8; 0x48];
            b[0..2].copy_from_slice(b"MZ");
            b[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
            b[0x40..0x44].copy_from_slice(b"PE\0\0");
            b[0x44..0x46].copy_from_slice(&machine.to_le_bytes());
            b
        };
        assert_eq!(pe_machine(&pe(0x8664)), Some(0x8664));
        assert_eq!(pe_machine(&pe(0x014C)), Some(0x014C));
        assert_eq!(pe_machine(b"not a dll"), None);
        assert_eq!(pe_machine(&pe(0x8664)[..0x44]), None);
    }

    #[test]
    fn versions() {
        assert!(is_newer("0.3.1", "0.3.0"));
        assert!(is_newer("v1.0", "0.9.9"));
        assert!(is_newer("0.10.0", "0.9.0"));
        assert!(!is_newer("0.3.0", "0.3.0"));
        assert!(!is_newer("0.2.9", "0.3.0"));
        assert!(!is_newer("0.3.1-beta", "0.3.1"));
        assert!(is_newer("0.3.1", "0.3.1-beta"));
        assert!(!is_newer("0.3", "0.3.0"));
    }

    const SAMPLE: &str = r#"{
        "tag_name": "v0.3.1", "body": "Fixes", "html_url": "https://github.com/x/y/releases/tag/v0.3.1",
        "draft": false, "prerelease": false,
        "assets": [
            {"name": "BingDynamicDesktop-v0.3.1-linux.zip", "browser_download_url": "https://e/l.zip", "size": 5},
            {"name": "BingDynamicDesktop-v0.3.1-windows.zip", "browser_download_url": "https://e/w.zip", "size": 7,
             "digest": "sha256:abcd"}
        ]}"#;

    #[test]
    fn picks_asset_for_os() {
        let rel: GhRelease = serde_json::from_str(SAMPLE).unwrap();
        let w = pick(&rel, "windows").unwrap();
        assert_eq!(w.version, "0.3.1");
        assert_eq!(w.asset_url, "https://e/w.zip");
        assert_eq!(w.sha256.as_deref(), Some("abcd"));
        assert_eq!(pick(&rel, "linux").unwrap().sha256, None);
        assert!(pick(&rel, "macos").is_none());
        let mut draft: GhRelease = serde_json::from_str(SAMPLE).unwrap();
        draft.prerelease = true;
        assert!(pick(&draft, "windows").is_none());
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bdd-update-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn installs_and_cleans_up() {
        let root = temp("ok");
        let (staged, target) = (root.join("staged"), root.join("app"));
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(staged.join(binary_name(os_key())), b"new").unwrap();
        std::fs::write(staged.join("WebView2Loader.dll"), b"newdll").unwrap();
        std::fs::write(target.join("my-app.exe"), b"old").unwrap();
        std::fs::write(target.join("WebView2Loader.dll"), b"olddll").unwrap();
        std::fs::write(target.join("taxes.xlsx.old"), b"not ours").unwrap();
        let done = install_into(&staged, &target, "my-app.exe").unwrap();
        assert_eq!(std::fs::read(target.join("my-app.exe")).unwrap(), b"new");
        assert_eq!(std::fs::read(target.join("my-app.exe.old")).unwrap(), b"old");
        assert_eq!(std::fs::read(target.join("WebView2Loader.dll")).unwrap(), b"newdll");
        assert!(!target.join("my-app.exe.new").exists());
        assert_eq!(done.written.len(), 2);
        cleanup_dir(&target, "my-app.exe");
        assert!(!target.join("my-app.exe.old").exists());
        assert!(!target.join("WebView2Loader.dll.old").exists());
        assert!(target.join("taxes.xlsx.old").exists(), "someone else's file must stay");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rolls_back_when_a_copy_fails() {
        let root = temp("fail");
        let (staged, target) = (root.join("staged"), root.join("app"));
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(staged.join(binary_name(os_key())), b"new").unwrap();
        // A folder named like a file can't be copied, so this one fails.
        std::fs::create_dir_all(staged.join("WebView2Loader.dll")).unwrap();
        std::fs::write(target.join("my-app.exe"), b"old").unwrap();
        std::fs::write(target.join("WebView2Loader.dll"), b"olddll").unwrap();
        assert!(install_into(&staged, &target, "my-app.exe").is_err());
        assert_eq!(std::fs::read(target.join("my-app.exe")).unwrap(), b"old");
        assert_eq!(std::fs::read(target.join("WebView2Loader.dll")).unwrap(), b"olddll");
        assert!(!target.join("my-app.exe.old").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rollback_restores_the_old_version() {
        let root = temp("undo");
        let (staged, target) = (root.join("staged"), root.join("app"));
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(staged.join(binary_name(os_key())), b"new").unwrap();
        std::fs::write(target.join("my-app.exe"), b"old").unwrap();
        let done = install_into(&staged, &target, "my-app.exe").unwrap();
        rollback(&done);
        assert_eq!(std::fs::read(target.join("my-app.exe")).unwrap(), b"old");
        assert!(!target.join("my-app.exe.old").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_staging_without_program() {
        let root = temp("empty");
        let (staged, target) = (root.join("staged"), root.join("app"));
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(staged.join("WebView2Loader.dll"), b"x").unwrap();
        assert!(install_into(&staged, &target, "my-app.exe").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
