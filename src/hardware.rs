//! Detects the GPU and recommends a model tier.

use std::process::Command;

#[derive(Debug, Clone, Default)]
pub struct Hardware {
    pub gpu_name: Option<String>,
    pub vram_gb: Option<f32>,
    /// "cuda" (NVIDIA), "vulkan" (AMD/Intel) or "cpu".
    pub backend: &'static str,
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

pub fn detect() -> Hardware {
    // NVIDIA: nvidia-smi ships with the driver.
    if let Ok(out) = quiet(Command::new("nvidia-smi").args([
        "--query-gpu=name,memory.total",
        "--format=csv,noheader,nounits",
    ]))
    .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(line) = text.lines().next() {
                let mut parts = line.split(',').map(str::trim);
                let name = parts.next().unwrap_or("NVIDIA GPU").to_string();
                let mib: f32 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
                return Hardware { gpu_name: Some(name), vram_gb: Some(mib / 1024.0), backend: "cuda" };
            }
        }
    }
    // Other GPUs: ask Windows for adapter names. (Windows reports VRAM capped at 4 GB here,
    // so it's left unknown and the user can pick a tier.)
    #[cfg(windows)]
    if let Ok(out) = quiet(Command::new("powershell").args([
        "-NoProfile",
        "-Command",
        "(Get-CimInstance Win32_VideoController).Name",
    ]))
    .output()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        if let Some(name) = text.lines().map(str::trim).find(|n| {
            let l = n.to_lowercase();
            l.contains("radeon") || l.contains("amd") || l.contains("arc") || l.contains("intel")
        }) {
            return Hardware { gpu_name: Some(name.to_string()), vram_gb: None, backend: "vulkan" };
        }
    }
    Hardware { gpu_name: None, vram_gb: None, backend: "cpu" }
}

pub fn recommend_tier(hw: &Hardware) -> &'static str {
    if !cfg!(windows) {
        return "basic"; // the AI engine download is only set up for Windows so far
    }
    match (hw.backend, hw.vram_gb) {
        ("cpu", _) => "basic",
        (_, Some(v)) if v >= 15.0 => "quality",
        (_, Some(v)) if v >= 7.5 => "balanced",
        (_, Some(v)) if v >= 3.5 => "light",
        (_, Some(_)) => "basic",
        (_, None) => "light",
    }
}
