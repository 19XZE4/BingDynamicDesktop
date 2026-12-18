//! Windows integration: wallpaper, start with Windows, single instance.

use std::path::Path;

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

pub fn set_wallpaper(image: &Path) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SystemParametersInfoW, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_SETDESKWALLPAPER,
        };
        use winreg::{enums::HKEY_CURRENT_USER, RegKey};
        let path = std::fs::canonicalize(image).unwrap_or_else(|_| image.to_path_buf());
        let mut s = path.display().to_string();
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            s = stripped.to_string();
        }
        // "Fill": keeps the aspect ratio and covers every monitor.
        if let Ok((key, _)) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(r"Control Panel\Desktop") {
            let _ = key.set_value("WallpaperStyle", &"10");
            let _ = key.set_value("TileWallpaper", &"0");
        }
        let mut w = wide(&s);
        let ok = unsafe {
            SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, w.as_mut_ptr() as *mut _, SPIF_UPDATEINIFILE | SPIF_SENDCHANGE)
        };
        if ok == 0 {
            log::warn!("Windows refused to set the wallpaper to {s}");
        }
        ok != 0
    }
    #[cfg(not(windows))]
    {
        log::info!("(not Windows) would set wallpaper to {}", image.display());
        false
    }
}

#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_VALUE: &str = "BingDynamicDesktop";

pub fn set_run_at_startup(enabled: bool) {
    #[cfg(windows)]
    {
        use winreg::{enums::HKEY_CURRENT_USER, RegKey};
        let Ok((key, _)) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY) else { return };
        if enabled {
            if let Ok(exe) = std::env::current_exe() {
                let _ = key.set_value(RUN_VALUE, &format!("\"{}\" --background", exe.display()));
            }
        } else {
            let _ = key.delete_value(RUN_VALUE);
        }
    }
    #[cfg(not(windows))]
    let _ = enabled;
}

/// Returns false if another copy of the background app is already running.
pub fn acquire_single_instance() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        use windows_sys::Win32::System::Threading::CreateMutexW;
        let name = wide("Local\\BingDynamicDesktop.Background");
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        // The handle is deliberately kept open for the life of the process.
        !(handle.is_null() || unsafe { GetLastError() } == ERROR_ALREADY_EXISTS)
    }
    #[cfg(not(windows))]
    true
}

pub fn open_folder(path: &Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(not(windows))]
    let _ = path;
}
