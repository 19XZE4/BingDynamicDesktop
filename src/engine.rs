//! The local AI image engine: stable-diffusion.cpp running FLUX.1 Kontext [dev].
//!
//! stable-diffusion.cpp is a native C++ engine (no Python). The app downloads a pinned release
//! for the computer's GPU (Windows: CUDA for NVIDIA, Vulkan for AMD/Intel; Linux: Vulkan for any
//! GPU; macOS: Metal on Apple Silicon; CPU otherwise) and the model files
//! for the chosen tier, then runs `sd-cli` once per time of day. Kontext is an instruction
//! editor: it is told "change the time of day to sunset" and keeps the picture's layout, which
//! is what lets the full-resolution detail be laid back on top afterwards.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};

use crate::classify::Scene;
use crate::phases::Phase;
use crate::{net, paths};

const SD_RELEASE: &str = "https://github.com/leejet/stable-diffusion.cpp/releases/download/master-1257-9496c7b";
/// The same release in GitHub's API, which lists each asset with the SHA-256 GitHub computed
/// when it was uploaded.
const SD_RELEASE_API: &str = "https://api.github.com/repos/leejet/stable-diffusion.cpp/releases/tags/master-1257-9496c7b";

/// One archive of an engine build, and where its checksum comes from.
enum Asset {
    /// Downloaded and hashed when the release was pinned.
    Pinned { name: &'static str, sha256: &'static str },
    /// Found in the release's asset list by `prefix` + a version-like middle + `suffix` (the
    /// middle is the OS version of upstream's CI runner, e.g. Ubuntu `24.04` or macOS `15.7.1`,
    /// which isn't knowable in advance), and checked against GitHub's recorded SHA-256.
    Listed { prefix: &'static str, suffix: &'static str },
}

struct EngineBuild {
    /// `std::env::consts::OS` and the `ARCH`es the build runs on.
    os: &'static str,
    archs: &'static [&'static str],
    backend: &'static str,
    files: &'static [Asset],
}

const BUILDS: &[EngineBuild] = &[
    EngineBuild {
        os: "windows",
        archs: &["x86_64"],
        backend: "cuda",
        files: &[
            Asset::Pinned { name: "sd-master-9496c7b-bin-win-cuda12-x64.zip", sha256: "5485716e4a4189011aa25c5b42eb9ff7c9793da511be2305a66292a1935b31cc" },
            Asset::Pinned { name: "cudart-sd-bin-win-cu12-x64.zip", sha256: "fe20366827d357c00797eebb58244dddab7fd9a348d70090c3871004c320f38d" },
        ],
    },
    EngineBuild {
        os: "windows",
        archs: &["x86_64"],
        backend: "vulkan",
        files: &[Asset::Pinned { name: "sd-master-9496c7b-bin-win-vulkan-x64.zip", sha256: "11626a67420f4b0d2683363d158d31d1cb5a5e5da4e59f8ae0f4cfadb3046ac8" }],
    },
    EngineBuild {
        os: "windows",
        archs: &["x86_64"],
        backend: "cpu",
        files: &[Asset::Pinned { name: "sd-master-9496c7b-bin-win-cpu-x64.zip", sha256: "292fa93e581235eae5ec506794f45e4537480259bea5e2e6e8317827a7e1f9e0" }],
    },
    // Linux: built on Ubuntu 24.04 x86_64 (`uname -s`-`lsb_release -si`-`lsb_release -sr`-`uname -m`).
    // Upstream has no Linux CUDA download, so NVIDIA cards use Vulkan.
    EngineBuild {
        os: "linux",
        archs: &["x86_64"],
        backend: "vulkan",
        files: &[Asset::Listed { prefix: "sd-master-9496c7b-bin-Linux-Ubuntu-", suffix: "-x86_64-vulkan.zip" }],
    },
    EngineBuild {
        os: "linux",
        archs: &["x86_64"],
        backend: "cpu",
        files: &[Asset::Listed { prefix: "sd-master-9496c7b-bin-Linux-Ubuntu-", suffix: "-x86_64.zip" }],
    },
    // macOS: built with Metal on an Apple Silicon runner (`uname -m` = arm64). Upstream builds it
    // universal (arm64 + x86_64), so the CPU entry lets Intel Macs try it too.
    EngineBuild {
        os: "macos",
        archs: &["aarch64"],
        backend: "metal",
        files: &[Asset::Listed { prefix: "sd-master-9496c7b-bin-Darwin-macOS-", suffix: "-arm64.zip" }],
    },
    EngineBuild {
        os: "macos",
        archs: &["aarch64", "x86_64"],
        backend: "cpu",
        files: &[Asset::Listed { prefix: "sd-master-9496c7b-bin-Darwin-macOS-", suffix: "-arm64.zip" }],
    },
];

fn find_build(os: &str, arch: &str, backend: &str) -> Option<&'static EngineBuild> {
    BUILDS.iter().find(|b| b.os == os && b.archs.contains(&arch) && b.backend == backend)
}

/// The backend to use on `os`/`arch` for a requested one, when that one has no build here
/// (e.g. "cuda" on Linux runs as Vulkan, "vulkan" on a Mac as Metal). None: no build at all.
fn pick_backend(requested: &str, os: &str, arch: &str) -> Option<&'static str> {
    let order: &[&'static str] = match requested {
        "cpu" => &["cpu"],
        "cuda" => &["cuda", "vulkan", "metal", "cpu"],
        "metal" => &["metal", "vulkan", "cuda", "cpu"],
        _ => &["vulkan", "metal", "cuda", "cpu"],
    };
    order.iter().copied().find(|b| find_build(os, arch, b).is_some())
}

/// `requested`, or the nearest backend this computer has an engine build for.
pub fn available_backend(requested: &str) -> &'static str {
    pick_backend(requested, std::env::consts::OS, std::env::consts::ARCH).unwrap_or("cpu")
}

/// True when there is an engine download for this OS and processor at all.
pub fn engine_supported() -> bool {
    pick_backend("cpu", std::env::consts::OS, std::env::consts::ARCH).is_some()
}

/// The asset in `names` that is `prefix` + one version-like word + `suffix`.
fn match_asset<'a>(names: impl IntoIterator<Item = &'a str>, prefix: &str, suffix: &str) -> Option<&'a str> {
    names.into_iter().find(|n| {
        n.strip_prefix(prefix).and_then(|rest| rest.strip_suffix(suffix)).is_some_and(|middle| {
            !middle.is_empty() && middle.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
        })
    })
}

/// GitHub's asset digest ("sha256:<64 hex>") as lowercase hex.
fn parse_digest(digest: &str) -> Option<String> {
    let hex = digest.trim().strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit())).then(|| hex.to_ascii_lowercase())
}

#[derive(serde::Deserialize)]
struct GhRelease {
    assets: Vec<GhAsset>,
}

#[derive(serde::Deserialize)]
struct GhAsset {
    name: String,
    #[serde(default)]
    digest: Option<String>,
}

/// The asset's file name and SHA-256 for a build whose checksum comes from GitHub.
fn resolve_listed(release: &GhRelease, prefix: &str, suffix: &str) -> Result<(String, String)> {
    let name = match_asset(release.assets.iter().map(|a| a.name.as_str()), prefix, suffix)
        .ok_or_else(|| anyhow!("the engine release has no download named {prefix}*{suffix}"))?;
    let asset = release.assets.iter().find(|a| a.name == name).expect("matched above");
    let sha = asset
        .digest
        .as_deref()
        .and_then(parse_digest)
        .ok_or_else(|| anyhow!("GitHub lists no SHA-256 for {name}, so it can't be checked; not installing it"))?;
    Ok((name.to_string(), sha))
}

pub struct ModelFile {
    pub url: &'static str,
    pub name: &'static str,
}

pub struct Tier {
    pub key: &'static str,
    pub label: &'static str,
    #[allow(dead_code)]
    pub description: &'static str,
    #[allow(dead_code)]
    pub min_vram_gb: f32,
    pub kontext: Option<ModelFile>,
    pub t5: Option<ModelFile>,
    /// Pixels the model works at (about 0.6 or 1 megapixel).
    pub work_area: u32,
    pub steps: u32,
    pub text_encoders_on_cpu: bool,
}

pub const TIERS: &[Tier] = &[
    Tier {
        key: "basic",
        label: "Basic (no AI)",
        description: "Colour grading only. Works on any PC, takes seconds, nothing to download.",
        min_vram_gb: 0.0, kontext: None, t5: None, work_area: 0, steps: 0,
        text_encoders_on_cpu: true,
    },
    Tier {
        key: "light",
        label: "Light: FLUX.1 Kontext, 3-bit",
        description: "For 4-6 GB graphics cards. Softer detail, about 1-2 minutes per image. ~9 GB download.",
        min_vram_gb: 3.5,
        kontext: Some(ModelFile { url: "https://huggingface.co/QuantStack/FLUX.1-Kontext-dev-GGUF/resolve/main/flux1-kontext-dev-Q3_K_S.gguf", name: "flux1-kontext-dev-Q3_K_S.gguf" }),
        t5: Some(ModelFile { url: "https://huggingface.co/city96/t5-v1_1-xxl-encoder-gguf/resolve/main/t5-v1_1-xxl-encoder-Q3_K_M.gguf", name: "t5-v1_1-xxl-encoder-Q3_K_M.gguf" }),
        work_area: 768 * 768, steps: 16, text_encoders_on_cpu: true,
    },
    Tier {
        key: "balanced",
        label: "Balanced: FLUX.1 Kontext, 4-bit",
        description: "For 8-12 GB graphics cards (e.g. RTX 2070/3060). About 2-4 minutes per image. ~12 GB download.",
        min_vram_gb: 7.5,
        kontext: Some(ModelFile { url: "https://huggingface.co/QuantStack/FLUX.1-Kontext-dev-GGUF/resolve/main/flux1-kontext-dev-Q4_K_M.gguf", name: "flux1-kontext-dev-Q4_K_M.gguf" }),
        t5: Some(ModelFile { url: "https://huggingface.co/city96/t5-v1_1-xxl-encoder-gguf/resolve/main/t5-v1_1-xxl-encoder-Q5_K_M.gguf", name: "t5-v1_1-xxl-encoder-Q5_K_M.gguf" }),
        work_area: 1024 * 1024, steps: 20, text_encoders_on_cpu: true,
    },
    Tier {
        key: "quality",
        label: "Quality: FLUX.1 Kontext, 8-bit",
        description: "For 16 GB+ graphics cards. Best detail, about 1 minute per image on a fast card. ~19 GB download.",
        min_vram_gb: 15.0,
        kontext: Some(ModelFile { url: "https://huggingface.co/QuantStack/FLUX.1-Kontext-dev-GGUF/resolve/main/flux1-kontext-dev-Q8_0.gguf", name: "flux1-kontext-dev-Q8_0.gguf" }),
        t5: Some(ModelFile { url: "https://huggingface.co/city96/t5-v1_1-xxl-encoder-gguf/resolve/main/t5-v1_1-xxl-encoder-Q8_0.gguf", name: "t5-v1_1-xxl-encoder-Q8_0.gguf" }),
        work_area: 1024 * 1024, steps: 28, text_encoders_on_cpu: false,
    },
];

const CLIP_L: ModelFile = ModelFile {
    url: "https://huggingface.co/comfyanonymous/flux_text_encoders/resolve/main/clip_l.safetensors",
    name: "clip_l.safetensors",
};
/// The FLUX VAE, from an ungated mirror (Comfy-Org repackages it with Lumina 2, which uses it).
const VAE: ModelFile = ModelFile {
    url: "https://huggingface.co/Comfy-Org/Lumina-Image-2/resolve/main/split_files/vae/ae.safetensors",
    name: "flux-ae.safetensors",
};

/// Approximate download size of a tier (engine + all model files), in GB.
pub fn download_gb(t: &Tier) -> f32 {
    match t.key {
        "light" => 9.0,
        "balanced" => 12.0,
        "quality" => 19.0,
        _ => 0.0,
    }
}

fn model_dir() -> PathBuf {
    paths::models_dir().join("flux-kontext")
}

/// True when every model file the tier needs is on disk.
pub fn tier_installed(t: &Tier) -> bool {
    let (Some(k), Some(t5)) = (&t.kontext, &t.t5) else { return true };
    let d = model_dir();
    [k.name, t5.name, CLIP_L.name, VAE.name].iter().all(|n| d.join(n).exists())
}

/// Delete the tier's own model files (shared files stay while another tier uses them).
pub fn uninstall(t: &Tier) {
    let (Some(k), Some(t5)) = (&t.kontext, &t.t5) else { return };
    let d = model_dir();
    for name in [k.name, t5.name] {
        let p = d.join(name);
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(p.with_extension("gguf.part"));
    }
    let others = TIERS.iter().any(|o| o.key != t.key && o.kontext.is_some() && tier_installed(o));
    if !others {
        for name in [CLIP_L.name, VAE.name] {
            let _ = std::fs::remove_file(d.join(name));
        }
    }
    log::info!("Removed model files for {}", t.key);
}

/// Set to stop a model download started from Settings.
pub static INSTALL_CANCEL: AtomicBool = AtomicBool::new(false);

pub fn tier(key: &str) -> &'static Tier {
    TIERS.iter().find(|t| t.key == key).unwrap_or(&TIERS[0])
}

/// Set when the app is quitting or the user cancels, so a running generation stops.
pub static CANCEL: AtomicBool = AtomicBool::new(false);
static CHILD: Mutex<Option<Child>> = Mutex::new(None);

pub fn kill_running() {
    CANCEL.store(true, Ordering::SeqCst);
    if let Ok(mut guard) = CHILD.lock() {
        if let Some(child) = guard.as_mut() {
            let _ = child.kill();
        }
    }
}

pub type Progress<'a> = &'a mut dyn FnMut(&str, u64, Option<u64>);

fn find_exe(dir: &Path) -> Option<PathBuf> {
    let names = ["sd-cli.exe", "sd.exe", "sd-cli", "sd"];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name().and_then(|n| n.to_str()).is_some_and(|n| names.contains(&n)) {
                return Some(p);
            }
        }
    }
    None
}

/// Make sure the stable-diffusion.cpp build for `backend` is downloaded; returns sd-cli's path.
pub fn ensure_engine(backend: &str, progress: Progress, cancel: &AtomicBool) -> Result<PathBuf> {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let build = find_build(os, arch, backend).ok_or_else(|| anyhow!("there is no {backend} build of the AI engine for {os} on {arch}"))?;
    let dir = paths::engine_dir().join(backend);
    if let Some(exe) = find_exe(&dir) {
        if dir.join(".complete").exists() {
            return Ok(exe);
        }
    }
    std::fs::create_dir_all(&dir)?;
    let mut release: Option<GhRelease> = None;
    for asset in build.files {
        let (name, sha) = match asset {
            Asset::Pinned { name, sha256 } => (name.to_string(), sha256.to_string()),
            Asset::Listed { prefix, suffix } => {
                if release.is_none() {
                    release = Some(net::get_json(SD_RELEASE_API).context("looking up the AI engine release on GitHub")?);
                }
                resolve_listed(release.as_ref().expect("fetched above"), prefix, suffix)?
            }
        };
        log::info!("Engine archive {name}, sha256 {sha}");
        let zip_path = paths::engine_dir().join(&name);
        let url = format!("{SD_RELEASE}/{name}");
        net::download_cancellable(&url, &zip_path, Some(&sha), |d, t| progress("Downloading AI engine", d, t), Some(cancel))?;
        // Later archives (the CUDA runtime DLLs) go next to sd-cli.exe so Windows finds them.
        let target = find_exe(&dir).and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_else(|| dir.clone());
        extract_zip(&zip_path, &target)?;
        let _ = std::fs::remove_file(&zip_path);
    }
    let exe = find_exe(&dir).ok_or_else(|| anyhow!("sd-cli not found in the engine download"))?;
    prepare_unix(&dir, &exe)?;
    std::fs::write(dir.join(".complete"), SD_RELEASE)?;
    Ok(exe)
}

/// Make sd-cli executable (in case the archive didn't record it) and, on a Mac, clear the
/// quarantine flag so Gatekeeper doesn't stop the engine or its libraries.
#[cfg(unix)]
fn prepare_unix(dir: &Path, exe: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perm = std::fs::metadata(exe)?.permissions();
    perm.set_mode(perm.mode() | 0o755);
    std::fs::set_permissions(exe, perm)?;
    if cfg!(target_os = "macos") {
        let _ = Command::new("/usr/bin/xattr").args(["-dr", "com.apple.quarantine"]).arg(dir).status();
    }
    Ok(())
}

#[cfg(not(unix))]
fn prepare_unix(_dir: &Path, _exe: &Path) -> Result<()> {
    Ok(())
}

fn extract_zip(zip_path: &Path, dest: &Path) -> Result<()> {
    let file = std::fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let Some(rel) = entry.enclosed_name() else { continue };
        let out = dest.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out)?;
        } else {
            if let Some(p) = out.parent() {
                std::fs::create_dir_all(p)?;
            }
            let mut f = std::fs::File::create(&out)?;
            std::io::copy(&mut entry, &mut f)?;
            // Keep the executable bits the archive recorded (Linux/macOS builds).
            #[cfg(unix)]
            if let Some(mode) = entry.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&out, std::fs::Permissions::from_mode((mode & 0o777) | 0o600))?;
            }
        }
    }
    Ok(())
}

pub struct ModelPaths {
    pub kontext: PathBuf,
    pub t5: PathBuf,
    pub clip_l: PathBuf,
    pub vae: PathBuf,
}

/// Download the tier's model files if needed.
pub fn ensure_models(tier: &Tier, progress: Progress, cancel: &AtomicBool) -> Result<ModelPaths> {
    let (Some(k), Some(t5)) = (&tier.kontext, &tier.t5) else {
        bail!("tier {} has no AI model", tier.key)
    };
    let dir = model_dir();
    let mut get = |m: &ModelFile, what: &str| -> Result<PathBuf> {
        let p = dir.join(m.name);
        if !p.exists() {
            log::info!("Downloading {}", m.url);
            net::download_cancellable(m.url, &p, None, |d, t| progress(what, d, t), Some(cancel))
                .with_context(|| format!("downloading {}", m.name))?;
        }
        Ok(p)
    };
    Ok(ModelPaths {
        vae: get(&VAE, "Downloading image decoder")?,
        clip_l: get(&CLIP_L, "Downloading text encoder (CLIP)")?,
        t5: get(t5, "Downloading text encoder (T5)")?,
        kontext: get(k, "Downloading FLUX.1 Kontext")?,
    })
}

pub fn prompt(phase: &Phase, scene: &Scene) -> String {
    let mut p = format!(
        "Change the time of day of this {} to {}. Keep the same composition, framing, subjects and details.",
        scene.subject, phase.look
    );
    if phase.lights && scene.city_lights {
        p.push_str(" Windows and street lights are glowing.");
    }
    p
}

/// Run one edit. `input` must already be at the work size (sides multiple of 16).
#[allow(clippy::too_many_arguments)]
pub fn run(
    exe: &Path,
    models: &ModelPaths,
    tier: &Tier,
    input: &Path,
    output: &Path,
    size: (u32, u32),
    prompt: &str,
    seed: u64,
    extra_args: &str,
) -> Result<()> {
    let mut cmd = Command::new(exe);
    cmd.arg("--diffusion-model").arg(&models.kontext)
        .arg("--vae").arg(&models.vae)
        .arg("--clip_l").arg(&models.clip_l)
        .arg("--t5xxl").arg(&models.t5)
        .arg("-r").arg(input)
        .arg("-p").arg(prompt)
        .args(["--cfg-scale", "1.0", "--sampling-method", "euler"])
        .arg("--steps").arg(tier.steps.to_string())
        .arg("--seed").arg(seed.to_string())
        .arg("-W").arg(size.0.to_string())
        .arg("-H").arg(size.1.to_string())
        .arg("-o").arg(output)
        .arg("-v");
    if tier.text_encoders_on_cpu {
        cmd.arg("--clip-on-cpu");
    }
    cmd.args(extra_args.split_whitespace());
    if let Some(dir) = exe.parent() {
        // So the libraries next to it are found: the CUDA runtime DLLs on Windows, ggml's
        // backend .so/.dylib files on Linux and macOS.
        cmd.current_dir(dir);
        #[cfg(target_os = "linux")]
        cmd.env("LD_LIBRARY_PATH", prepend_path(dir, std::env::var_os("LD_LIBRARY_PATH")));
        #[cfg(target_os = "macos")]
        {
            cmd.env("DYLD_LIBRARY_PATH", prepend_path(dir, std::env::var_os("DYLD_LIBRARY_PATH")));
            cmd.env("DYLD_FALLBACK_LIBRARY_PATH", prepend_path(dir, std::env::var_os("DYLD_FALLBACK_LIBRARY_PATH")));
        }
    }
    let log_path = paths::data_dir().join("engine.log");
    let log_file = std::fs::File::create(&log_path)?;
    cmd.stdout(Stdio::from(log_file.try_clone()?)).stderr(Stdio::from(log_file)).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS: invisible, and polite to games and apps.
        cmd.creation_flags(0x0800_0000 | 0x0000_4000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setpriority is async-signal-safe and touches no memory of the parent.
        // Niceness 10: polite to games and apps, like BELOW_NORMAL on Windows.
        unsafe {
            cmd.pre_exec(|| {
                libc::setpriority(libc::PRIO_PROCESS, 0, 10);
                Ok(())
            });
        }
    }
    let _ = std::fs::remove_file(output);
    log::info!("Running engine: {:?}", cmd);
    let child = cmd.spawn().with_context(|| format!("starting {}", exe.display()))?;
    *CHILD.lock().unwrap() = Some(child);
    let status = loop {
        if CANCEL.load(Ordering::SeqCst) {
            kill_running();
        }
        let mut guard = CHILD.lock().unwrap();
        match guard.as_mut().map(|c| c.try_wait()) {
            Some(Ok(Some(status))) => {
                *guard = None;
                break status;
            }
            Some(Ok(None)) => {}
            Some(Err(e)) => return Err(e.into()),
            None => bail!("engine process lost"),
        }
        drop(guard);
        std::thread::sleep(Duration::from_millis(500));
    };
    if CANCEL.load(Ordering::SeqCst) {
        bail!("cancelled");
    }
    if !status.success() || !output.exists() {
        let tail = std::fs::read_to_string(&log_path).unwrap_or_default();
        let tail: String = tail.lines().rev().take(15).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
        bail!("the AI engine failed ({status}). Last output:\n{tail}");
    }
    Ok(())
}

/// `dir` followed by the paths already in `existing` (a PATH-style variable).
#[cfg(unix)]
#[allow(dead_code)] // used on Linux and macOS only
fn prepend_path(dir: &Path, existing: Option<std::ffi::OsString>) -> std::ffi::OsString {
    let mut paths = vec![dir.to_path_buf()];
    if let Some(e) = existing {
        paths.extend(std::env::split_paths(&e).filter(|p| !p.as_os_str().is_empty()));
    }
    std::env::join_paths(paths).unwrap_or_else(|_| dir.as_os_str().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: &[&str] = &[
        "cudart-sd-bin-win-cu12-x64.zip",
        "sd-master-9496c7b-bin-Darwin-macOS-15.7.1-arm64.zip",
        "sd-master-9496c7b-bin-Linux-Ubuntu-24.04-x86_64-rocm-7.1.1.zip",
        "sd-master-9496c7b-bin-Linux-Ubuntu-24.04-x86_64-vulkan.zip",
        "sd-master-9496c7b-bin-Linux-Ubuntu-24.04-x86_64.zip",
        "sd-master-9496c7b-bin-win-cpu-x64.zip",
        "sd-master-9496c7b-bin-win-vulkan-x64.zip",
    ];

    fn listed(os: &str, arch: &str, backend: &str) -> Option<&'static str> {
        let b = find_build(os, arch, backend)?;
        match b.files[0] {
            Asset::Listed { prefix, suffix } => match_asset(NAMES.iter().copied(), prefix, suffix),
            Asset::Pinned { name, .. } => Some(name),
        }
    }

    #[test]
    fn asset_names_per_os() {
        assert_eq!(listed("linux", "x86_64", "vulkan"), Some("sd-master-9496c7b-bin-Linux-Ubuntu-24.04-x86_64-vulkan.zip"));
        assert_eq!(listed("linux", "x86_64", "cpu"), Some("sd-master-9496c7b-bin-Linux-Ubuntu-24.04-x86_64.zip"));
        assert_eq!(listed("macos", "aarch64", "metal"), Some("sd-master-9496c7b-bin-Darwin-macOS-15.7.1-arm64.zip"));
        assert_eq!(listed("macos", "x86_64", "cpu"), Some("sd-master-9496c7b-bin-Darwin-macOS-15.7.1-arm64.zip"));
        assert_eq!(listed("windows", "x86_64", "vulkan"), Some("sd-master-9496c7b-bin-win-vulkan-x64.zip"));
        assert_eq!(listed("linux", "aarch64", "vulkan"), None);
        // A different runner OS version still matches; odd middles don't.
        let p = "sd-master-9496c7b-bin-Linux-Ubuntu-";
        assert!(match_asset(["sd-master-9496c7b-bin-Linux-Ubuntu-22.04-x86_64-vulkan.zip"], p, "-x86_64-vulkan.zip").is_some());
        assert_eq!(match_asset(["sd-master-9496c7b-bin-Linux-Ubuntu--x86_64-vulkan.zip"], p, "-x86_64-vulkan.zip"), None);
        assert_eq!(match_asset(["sd-master-9496c7b-bin-Linux-Ubuntu-24.04-extra-x86_64.zip"], p, "-x86_64.zip"), None);
        assert_eq!(match_asset(["sd-master-9496c7b-bin-Linux-Ubuntu-../x-x86_64.zip"], p, "-x86_64.zip"), None);
    }

    #[test]
    fn backend_fallbacks() {
        assert_eq!(pick_backend("cuda", "linux", "x86_64"), Some("vulkan"));
        assert_eq!(pick_backend("metal", "linux", "x86_64"), Some("vulkan"));
        assert_eq!(pick_backend("cuda", "windows", "x86_64"), Some("cuda"));
        assert_eq!(pick_backend("metal", "windows", "x86_64"), Some("vulkan"));
        assert_eq!(pick_backend("vulkan", "macos", "aarch64"), Some("metal"));
        assert_eq!(pick_backend("metal", "macos", "x86_64"), Some("cpu"));
        assert_eq!(pick_backend("cpu", "macos", "aarch64"), Some("cpu"));
        assert_eq!(pick_backend("vulkan", "linux", "aarch64"), None);
        assert_eq!(pick_backend("cpu", "freebsd", "x86_64"), None);
    }

    #[test]
    fn digests() {
        let hex = "11626a67420f4b0d2683363d158d31d1cb5a5e5da4e59f8ae0f4cfadb3046ac8";
        assert_eq!(parse_digest(&format!("sha256:{hex}")).as_deref(), Some(hex));
        assert_eq!(parse_digest(&format!("sha256:{}", hex.to_uppercase())).as_deref(), Some(hex));
        assert_eq!(parse_digest(hex), None);
        assert_eq!(parse_digest("sha512:abcd"), None);
        assert_eq!(parse_digest("sha256:1234"), None);
        assert_eq!(parse_digest(&format!("sha256:{}", "g".repeat(64))), None);
    }

    #[test]
    fn release_json() {
        let json = r#"{"tag_name":"master-1257-9496c7b","assets":[
            {"name":"sd-master-9496c7b-bin-Linux-Ubuntu-24.04-x86_64-vulkan.zip","size":1,"digest":"sha256:11626a67420f4b0d2683363d158d31d1cb5a5e5da4e59f8ae0f4cfadb3046ac8"},
            {"name":"sd-master-9496c7b-bin-Darwin-macOS-15.7.1-arm64.zip","size":1,"digest":null},
            {"name":"sd-master-9496c7b-bin-Linux-Ubuntu-24.04-x86_64.zip","size":1}]}"#;
        let rel: GhRelease = serde_json::from_str(json).unwrap();
        let (name, sha) = resolve_listed(&rel, "sd-master-9496c7b-bin-Linux-Ubuntu-", "-x86_64-vulkan.zip").unwrap();
        assert!(name.ends_with("-vulkan.zip"));
        assert!(sha.starts_with("11626a"));
        // No digest recorded: refuse.
        assert!(resolve_listed(&rel, "sd-master-9496c7b-bin-Darwin-macOS-", "-arm64.zip").is_err());
        assert!(resolve_listed(&rel, "sd-master-9496c7b-bin-Linux-Ubuntu-", "-x86_64.zip").is_err());
        assert!(resolve_listed(&rel, "nope-", ".zip").is_err());
    }
}
