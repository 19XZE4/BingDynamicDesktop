//! The local AI image engine: stable-diffusion.cpp running FLUX.1 Kontext [dev].
//!
//! stable-diffusion.cpp is a native C++ engine (no Python). The app downloads a pinned release
//! for the PC's GPU (CUDA for NVIDIA, Vulkan for AMD/Intel, CPU otherwise) and the model files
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

struct EngineBuild {
    backend: &'static str,
    files: &'static [(&'static str, &'static str)], // (asset, sha256)
}

const BUILDS: &[EngineBuild] = &[
    EngineBuild {
        backend: "cuda",
        files: &[
            ("sd-master-9496c7b-bin-win-cuda12-x64.zip", "5485716e4a4189011aa25c5b42eb9ff7c9793da511be2305a66292a1935b31cc"),
            ("cudart-sd-bin-win-cu12-x64.zip", "fe20366827d357c00797eebb58244dddab7fd9a348d70090c3871004c320f38d"),
        ],
    },
    EngineBuild {
        backend: "vulkan",
        files: &[("sd-master-9496c7b-bin-win-vulkan-x64.zip", "11626a67420f4b0d2683363d158d31d1cb5a5e5da4e59f8ae0f4cfadb3046ac8")],
    },
    EngineBuild {
        backend: "cpu",
        files: &[("sd-master-9496c7b-bin-win-cpu-x64.zip", "292fa93e581235eae5ec506794f45e4537480259bea5e2e6e8317827a7e1f9e0")],
    },
];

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
    let build = BUILDS.iter().find(|b| b.backend == backend).ok_or_else(|| anyhow!("unknown backend {backend}"))?;
    let dir = paths::engine_dir().join(backend);
    if let Some(exe) = find_exe(&dir) {
        if dir.join(".complete").exists() {
            return Ok(exe);
        }
    }
    if !cfg!(windows) {
        bail!("the AI engine download is only set up for Windows");
    }
    std::fs::create_dir_all(&dir)?;
    for (asset, sha) in build.files {
        let zip_path = paths::engine_dir().join(asset);
        let url = format!("{SD_RELEASE}/{asset}");
        net::download_cancellable(&url, &zip_path, Some(sha), |d, t| progress("Downloading AI engine", d, t), Some(cancel))?;
        // Later archives (the CUDA runtime DLLs) go next to sd-cli.exe so Windows finds them.
        let target = find_exe(&dir).and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_else(|| dir.clone());
        extract_zip(&zip_path, &target)?;
        let _ = std::fs::remove_file(&zip_path);
    }
    std::fs::write(dir.join(".complete"), SD_RELEASE)?;
    find_exe(&dir).ok_or_else(|| anyhow!("sd-cli.exe not found in the engine download"))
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
        cmd.current_dir(dir); // so the CUDA runtime DLLs next to it are found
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
