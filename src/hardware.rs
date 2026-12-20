//! Detects the GPU and recommends a model tier.

use std::process::Command;

#[derive(Debug, Clone, Default)]
pub struct Hardware {
    pub gpu_name: Option<String>,
    /// Memory the model can use: the card's VRAM, or on Apple Silicon the share of unified
    /// memory macOS lets the GPU have.
    pub vram_gb: Option<f32>,
    /// "cuda" (NVIDIA on Windows), "vulkan" (AMD/Intel, and NVIDIA on Linux), "metal" (Apple
    /// Silicon) or "cpu".
    pub backend: &'static str,
    /// A GPU built into the processor that shares system memory (and whose size is unknown).
    /// Too slow for FLUX, so it gets colour grading unless the user picks a model.
    pub integrated: bool,
}

impl Hardware {
    pub fn describe(&self) -> String {
        match (&self.gpu_name, self.vram_gb) {
            (Some(n), Some(v)) => format!("{n} ({v:.0} GB VRAM)"),
            (Some(n), None) => n.clone(),
            _ => "No supported GPU found (CPU only)".into(),
        }
    }
}

fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// stdout of a command that ran and succeeded.
#[allow(dead_code)] // unused on some targets
fn output_of(program: &str, args: &[&str]) -> Option<String> {
    let out = quiet(Command::new(program).args(args)).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// First line of `nvidia-smi --query-gpu=name,memory.total --format=csv,noheader,nounits`:
/// the name and VRAM in GB.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn parse_nvidia_smi(text: &str) -> Option<(String, Option<f32>)> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let mut parts = line.split(',').map(str::trim);
    let name = parts.next().filter(|n| !n.is_empty()).unwrap_or("NVIDIA GPU").to_string();
    let vram = parts.next().and_then(|v| v.parse::<f32>().ok()).filter(|m| *m > 0.0).map(|mib| mib / 1024.0);
    Some((name, vram))
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
fn nvidia() -> Option<(String, Option<f32>)> {
    parse_nvidia_smi(&output_of("nvidia-smi", &["--query-gpu=name,memory.total", "--format=csv,noheader,nounits"])?)
}

pub fn detect() -> Hardware {
    #[cfg(windows)]
    return detect_windows();
    #[cfg(target_os = "linux")]
    return detect_linux();
    #[cfg(target_os = "macos")]
    return detect_macos();
    #[allow(unreachable_code)]
    Hardware { backend: "cpu", ..Default::default() }
}

#[cfg(windows)]
fn detect_windows() -> Hardware {
    // NVIDIA: nvidia-smi ships with the driver.
    if let Some((name, vram)) = nvidia() {
        return Hardware { gpu_name: Some(name), vram_gb: vram, backend: "cuda", integrated: false };
    }
    // Other GPUs: ask Windows for adapter names. (Windows reports VRAM capped at 4 GB here,
    // so it's left unknown and the user can pick a tier.)
    if let Some(text) = output_of("powershell", &["-NoProfile", "-Command", "(Get-CimInstance Win32_VideoController).Name"]) {
        if let Some(name) = text.lines().map(str::trim).find(|n| {
            let l = n.to_lowercase();
            l.contains("radeon") || l.contains("amd") || l.contains("arc") || l.contains("intel")
        }) {
            return Hardware { gpu_name: Some(name.to_string()), vram_gb: None, backend: "vulkan", integrated: false };
        }
    }
    Hardware { backend: "cpu", ..Default::default() }
}

// ---------------------------------------------------------------------------------------------
// Linux

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)] // only read on Linux
struct VkDevice {
    name: String,
    vendor_id: u32,
    discrete: bool,
    integrated: bool,
}

/// The GPUs in `vulkaninfo --summary` (software renderers such as llvmpipe are left out).
#[allow(dead_code)]
fn parse_vulkaninfo_summary(text: &str) -> Vec<VkDevice> {
    let mut devices = Vec::new();
    let mut cur: Option<(Option<String>, u32, String)> = None; // (name, vendor, type)
    let finish = |cur: &mut Option<(Option<String>, u32, String)>, devices: &mut Vec<VkDevice>| {
        if let Some((Some(name), vendor_id, kind)) = cur.take() {
            if kind.contains("DISCRETE_GPU") || kind.contains("INTEGRATED_GPU") || kind.contains("VIRTUAL_GPU") {
                devices.push(VkDevice {
                    name,
                    vendor_id,
                    discrete: kind.contains("DISCRETE_GPU"),
                    integrated: kind.contains("INTEGRATED_GPU"),
                });
            }
        }
    };
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("GPU") && t.ends_with(':') && t[3..t.len() - 1].chars().all(|c| c.is_ascii_digit()) {
            finish(&mut cur, &mut devices);
            cur = Some((None, 0, String::new()));
            continue;
        }
        let Some(c) = cur.as_mut() else { continue };
        let Some((key, value)) = t.split_once('=') else { continue };
        let value = value.trim();
        match key.trim() {
            "deviceName" => c.0 = Some(value.to_string()),
            "vendorID" => c.1 = parse_hex(value).unwrap_or(0),
            "deviceType" => c.2 = value.to_string(),
            _ => {}
        }
    }
    finish(&mut cur, &mut devices);
    devices
}

#[allow(dead_code)]
fn parse_hex(s: &str) -> Option<u32> {
    let s = s.trim();
    u32::from_str_radix(s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s), 16).ok()
}

/// `/sys/class/drm/cardN/device/mem_info_vram_total` (bytes, amdgpu) in GB.
#[allow(dead_code)]
fn parse_sysfs_vram(text: &str) -> Option<f32> {
    let bytes: u64 = text.trim().parse().ok()?;
    (bytes > 0).then(|| bytes as f32 / (1024.0 * 1024.0 * 1024.0))
}

#[allow(dead_code)]
fn vendor_name(id: u32) -> Option<&'static str> {
    match id {
        0x1002 => Some("AMD"),
        0x8086 => Some("Intel"),
        0x10de => Some("NVIDIA"),
        _ => None,
    }
}

/// A GPU found under /sys/class/drm.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
struct DrmCard {
    vendor_id: u32,
    vram_gb: Option<f32>,
}

#[cfg(target_os = "linux")]
fn drm_cards() -> Vec<DrmCard> {
    let mut cards = Vec::new();
    let Ok(rd) = std::fs::read_dir("/sys/class/drm") else { return cards };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        // card0, card1... (card0-DP-1 and the like are connectors)
        if !name.strip_prefix("card").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
            continue;
        }
        let dev = e.path().join("device");
        let Some(vendor_id) = std::fs::read_to_string(dev.join("vendor")).ok().and_then(|v| parse_hex(&v)) else { continue };
        let vram_gb = std::fs::read_to_string(dev.join("mem_info_vram_total")).ok().and_then(|v| parse_sysfs_vram(&v));
        cards.push(DrmCard { vendor_id, vram_gb });
    }
    cards
}

/// Choose the GPU from what Vulkan and sysfs report (NVIDIA is handled before this).
#[allow(dead_code)]
fn pick_linux_gpu(vk: &[VkDevice], drm: &[DrmCard]) -> Hardware {
    let cpu = Hardware { backend: "cpu", ..Default::default() };
    // Prefer a discrete card, then an integrated one.
    let best_vk = vk.iter().find(|d| d.discrete).or_else(|| vk.iter().find(|d| !d.integrated)).or_else(|| vk.first());
    // VRAM: the largest amdgpu carve-out of the matching vendor (or any, without Vulkan).
    let vram_of = |vendor: Option<u32>| {
        drm.iter()
            .filter(|c| vendor.is_none_or(|v| v == c.vendor_id))
            .filter_map(|c| c.vram_gb)
            .fold(None, |m: Option<f32>, v| Some(m.map_or(v, |m| m.max(v))))
    };
    if let Some(d) = best_vk {
        let vram = vram_of(Some(d.vendor_id));
        // AMD APUs report a small carve-out as VRAM; that's fine, it keeps them on colour grading.
        let integrated = d.integrated && vram.is_none();
        return Hardware { gpu_name: Some(d.name.clone()), vram_gb: vram, backend: "vulkan", integrated };
    }
    // No vulkaninfo: go by the PCI vendor.
    let card = drm
        .iter()
        .filter(|c| vendor_name(c.vendor_id).is_some())
        .max_by(|a, b| a.vram_gb.unwrap_or(0.0).total_cmp(&b.vram_gb.unwrap_or(0.0)));
    match card {
        Some(c) => Hardware {
            gpu_name: Some(format!("{} graphics", vendor_name(c.vendor_id).unwrap_or("GPU"))),
            vram_gb: vram_of(Some(c.vendor_id)),
            backend: "vulkan",
            // Without VRAM figures an Intel GPU is most likely the one in the processor.
            integrated: c.vram_gb.is_none() && c.vendor_id == 0x8086,
        },
        None => cpu,
    }
}

#[cfg(target_os = "linux")]
fn detect_linux() -> Hardware {
    // NVIDIA: nvidia-smi ships with the driver. stable-diffusion.cpp has no Linux CUDA download,
    // so it runs through Vulkan (which NVIDIA's driver includes).
    if let Some((name, vram)) = nvidia() {
        return Hardware { gpu_name: Some(name), vram_gb: vram, backend: "vulkan", integrated: false };
    }
    let vk = output_of("vulkaninfo", &["--summary"]).map(|t| parse_vulkaninfo_summary(&t)).unwrap_or_default();
    pick_linux_gpu(&vk, &drm_cards())
}

// ---------------------------------------------------------------------------------------------
// macOS

/// Share of unified memory treated as VRAM: macOS lets the GPU wire about two thirds of RAM.
const UNIFIED_GPU_SHARE: f32 = 0.65;

/// From `sysctl -n hw.memsize` (bytes), `machdep.cpu.brand_string` and whether the Mac has
/// Apple Silicon (`hw.optional.arm64` = 1, also true under Rosetta).
#[allow(dead_code)]
fn mac_hardware(memsize: &str, brand: &str, apple_silicon: bool) -> Hardware {
    if !apple_silicon {
        // Intel Macs: no Metal build worth running FLUX on; colour grading.
        return Hardware { backend: "cpu", ..Default::default() };
    }
    let total_gb = memsize.trim().parse::<u64>().ok().filter(|b| *b > 0).map(|b| b as f32 / (1024.0 * 1024.0 * 1024.0));
    let chip = Some(brand.trim()).filter(|b| !b.is_empty()).unwrap_or("Apple Silicon");
    let name = match total_gb {
        Some(t) => format!("{chip}, {t:.0} GB unified memory"),
        None => chip.to_string(),
    };
    Hardware { gpu_name: Some(name), vram_gb: total_gb.map(|t| t * UNIFIED_GPU_SHARE), backend: "metal", integrated: false }
}

#[cfg(target_os = "macos")]
fn detect_macos() -> Hardware {
    let sysctl = |key: &str| output_of("/usr/sbin/sysctl", &["-n", key]).unwrap_or_default();
    let apple_silicon = cfg!(target_arch = "aarch64") || sysctl("hw.optional.arm64").trim() == "1";
    mac_hardware(&sysctl("hw.memsize"), &sysctl("machdep.cpu.brand_string"), apple_silicon)
}

pub fn recommend_tier(hw: &Hardware) -> &'static str {
    if !crate::engine::engine_supported() {
        return "basic"; // no AI engine download for this OS and processor
    }
    match (hw.backend, hw.vram_gb) {
        ("cpu", _) => "basic",
        (_, Some(v)) if v >= 15.0 => "quality",
        (_, Some(v)) if v >= 7.5 => "balanced",
        (_, Some(v)) if v >= 3.5 => "light",
        (_, Some(_)) => "basic",
        (_, None) if hw.integrated => "basic",
        (_, None) => "light",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvidia_smi_line() {
        let (name, vram) = parse_nvidia_smi("NVIDIA GeForce RTX 3060, 12288\n").unwrap();
        assert_eq!(name, "NVIDIA GeForce RTX 3060");
        assert_eq!(vram, Some(12.0));
        let (_, vram) = parse_nvidia_smi("Tesla T4, [N/A]\n").unwrap();
        assert_eq!(vram, None);
        assert!(parse_nvidia_smi("").is_none());
    }

    const VK: &str = "\
==========
VULKANINFO
==========

Vulkan Instance Version: 1.3.275

Devices:
========
GPU0:
\tapiVersion         = 1.3.274
\tdriverVersion      = 24.0.5
\tvendorID           = 0x8086
\tdeviceID           = 0x4680
\tdeviceType         = PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU
\tdeviceName         = Intel(R) UHD Graphics 770 (ADL-S GT1)
\tdriverID           = DRIVER_ID_INTEL_OPEN_SOURCE_MESA
GPU1:
\tapiVersion         = 1.3.274
\tvendorID           = 0x1002
\tdeviceID           = 0x73bf
\tdeviceType         = PHYSICAL_DEVICE_TYPE_DISCRETE_GPU
\tdeviceName         = AMD Radeon RX 6800 XT (RADV NAVI21)
GPU2:
\tvendorID           = 0x10005
\tdeviceType         = PHYSICAL_DEVICE_TYPE_CPU
\tdeviceName         = llvmpipe (LLVM 17.0.6, 256 bits)
";

    #[test]
    fn vulkaninfo_summary() {
        let d = parse_vulkaninfo_summary(VK);
        assert_eq!(d.len(), 2, "llvmpipe is skipped: {d:?}");
        assert_eq!(d[0].name, "Intel(R) UHD Graphics 770 (ADL-S GT1)");
        assert!(d[0].integrated && !d[0].discrete);
        assert_eq!(d[1].vendor_id, 0x1002);
        assert!(d[1].discrete);
    }

    #[test]
    fn linux_prefers_discrete_with_sysfs_vram() {
        let vk = parse_vulkaninfo_summary(VK);
        let drm = [
            DrmCard { vendor_id: 0x8086, vram_gb: None },
            DrmCard { vendor_id: 0x1002, vram_gb: parse_sysfs_vram("17163091968\n") },
        ];
        let hw = pick_linux_gpu(&vk, &drm);
        assert_eq!(hw.gpu_name.as_deref(), Some("AMD Radeon RX 6800 XT (RADV NAVI21)"));
        assert_eq!(hw.backend, "vulkan");
        assert!((hw.vram_gb.unwrap() - 15.98).abs() < 0.01);
        assert!(!hw.integrated);
    }

    #[test]
    fn linux_integrated_only_and_fallbacks() {
        let vk = &parse_vulkaninfo_summary(VK)[..1];
        let hw = pick_linux_gpu(vk, &[DrmCard { vendor_id: 0x8086, vram_gb: None }]);
        assert!(hw.integrated);
        assert_eq!(hw.backend, "vulkan");
        // No vulkaninfo installed: AMD card found through sysfs.
        let hw = pick_linux_gpu(&[], &[DrmCard { vendor_id: 0x1002, vram_gb: Some(8.0) }]);
        assert_eq!(hw.gpu_name.as_deref(), Some("AMD graphics"));
        assert_eq!(hw.vram_gb, Some(8.0));
        // Nothing at all.
        assert_eq!(pick_linux_gpu(&[], &[]).backend, "cpu");
        assert_eq!(parse_sysfs_vram("0"), None);
        assert_eq!(parse_sysfs_vram("junk"), None);
    }

    #[test]
    fn mac_unified_memory() {
        let hw = mac_hardware("17179869184\n", "Apple M2 Pro\n", true);
        assert_eq!(hw.backend, "metal");
        assert_eq!(hw.gpu_name.as_deref(), Some("Apple M2 Pro, 16 GB unified memory"));
        assert!((hw.vram_gb.unwrap() - 10.4).abs() < 0.01);
        let intel = mac_hardware("17179869184", "Intel(R) Core(TM) i7-9750H", false);
        assert_eq!(intel.backend, "cpu");
        assert_eq!(intel.gpu_name, None);
    }

    #[test]
    fn tiers_from_hardware() {
        // Only meaningful where an engine build exists (this test runs on Linux x86_64 in CI).
        if !crate::engine::engine_supported() {
            return;
        }
        let mac = |gb: u64| recommend_tier(&mac_hardware(&(gb << 30).to_string(), "Apple M3", true));
        assert_eq!(mac(8), "light");
        assert_eq!(mac(16), "balanced");
        assert_eq!(mac(24), "quality");
        let gpu = |vram, integrated| Hardware { gpu_name: Some("x".into()), vram_gb: vram, backend: "vulkan", integrated };
        assert_eq!(recommend_tier(&gpu(None, true)), "basic");
        assert_eq!(recommend_tier(&gpu(None, false)), "light");
        assert_eq!(recommend_tier(&gpu(Some(2.0), false)), "basic");
        assert_eq!(recommend_tier(&Hardware { backend: "cpu", ..Default::default() }), "basic");
    }
}
