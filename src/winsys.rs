//! Desktop integration: wallpaper, lock screen, start with the computer, single instance.
//! Windows is handled here; Linux and macOS go to `desktop_linux` and `desktop_macos`.

use std::path::Path;

#[cfg(target_os = "linux")]
use crate::desktop_linux as other_os;
#[cfg(target_os = "macos")]
use crate::desktop_macos as other_os;

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

/// Registry WallpaperStyle and IActiveDesktop style for a "Picture fit" choice.
#[cfg_attr(not(windows), allow(dead_code))]
fn fit_styles(fit: &str) -> (&'static str, u32) {
    match fit {
        "fit" => ("6", 3),     // WPSTYLE_KEEPASPECT
        "stretch" => ("2", 2), // WPSTYLE_STRETCH
        "centre" => ("0", 0),  // WPSTYLE_CENTER
        "span" => ("22", 5),   // WPSTYLE_SPAN
        _ => ("10", 4),        // fill: WPSTYLE_CROPTOFIT
    }
}

/// Set the desktop wallpaper. Uses the Active Desktop interface first, which makes Windows
/// fade from the old picture to the new one; falls back to the plain (instant) way.
pub fn set_wallpaper(image: &Path, fit: &str) -> bool {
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
        let (reg_style, ad_style) = fit_styles(fit);
        if let Ok((key, _)) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(r"Control Panel\Desktop") {
            let _ = key.set_value("WallpaperStyle", &reg_style);
            let _ = key.set_value("TileWallpaper", &"0");
        }
        if active_desktop::set(&s, ad_style) {
            return true;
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
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    return other_os::set_wallpaper(image, fit);
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        log::info!("(unsupported system) would set wallpaper to {} ({fit})", image.display());
        false
    }
}

/// IActiveDesktop, called through its vtable (windows-sys has no COM interface types).
#[cfg(windows)]
mod active_desktop {
    use windows_sys::core::GUID;
    use windows_sys::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, SendMessageTimeoutW, SMTO_NORMAL};

    const CLSID_ACTIVE_DESKTOP: GUID = GUID::from_u128(0x75048700_ef1f_11d0_9888_006097deacf9);
    const IID_IACTIVE_DESKTOP: GUID = GUID::from_u128(0xf490eb00_1240_11d1_9888_006097deacf9);
    const AD_APPLY_ALL: u32 = 0x7;
    const AD_APPLY_FORCE: u32 = 0x8;

    #[repr(C)]
    struct WallpaperOpt {
        size: u32,
        style: u32,
    }

    type Release = unsafe extern "system" fn(*mut std::ffi::c_void) -> u32;
    type ApplyChanges = unsafe extern "system" fn(*mut std::ffi::c_void, u32) -> i32;
    type SetWallpaper = unsafe extern "system" fn(*mut std::ffi::c_void, *const u16, u32) -> i32;
    type SetWallpaperOptions = unsafe extern "system" fn(*mut std::ffi::c_void, *const WallpaperOpt, u32) -> i32;

    pub fn set(path: &str, style: u32) -> bool {
        unsafe {
            // Ask Explorer to create the window that draws the fade (what WinDynamicDesktop does).
            let progman = FindWindowW(super::wide("Progman").as_ptr(), std::ptr::null());
            if !progman.is_null() {
                let mut result = 0usize;
                SendMessageTimeoutW(progman, 0x052C, 0, 0, SMTO_NORMAL, 1000, &mut result);
            }
            CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
            let mut obj: *mut std::ffi::c_void = std::ptr::null_mut();
            let hr = CoCreateInstance(&CLSID_ACTIVE_DESKTOP, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, &IID_IACTIVE_DESKTOP, &mut obj);
            if hr < 0 || obj.is_null() {
                log::info!("Active Desktop unavailable (0x{hr:08x}); setting the wallpaper without a fade");
                return false;
            }
            let vtbl = *(obj as *const *const usize);
            let release: Release = std::mem::transmute(*vtbl.add(2));
            let apply: ApplyChanges = std::mem::transmute(*vtbl.add(3));
            let set_wp: SetWallpaper = std::mem::transmute(*vtbl.add(5));
            let set_opt: SetWallpaperOptions = std::mem::transmute(*vtbl.add(7));
            let w = super::wide(path);
            let opt = WallpaperOpt { size: std::mem::size_of::<WallpaperOpt>() as u32, style };
            let ok = set_wp(obj, w.as_ptr(), 0) >= 0
                && set_opt(obj, &opt, 0) >= 0
                && apply(obj, AD_APPLY_ALL | AD_APPLY_FORCE) >= 0;
            release(obj);
            ok
        }
    }
}

/// Put the same picture on the lock screen (Windows.System.UserProfile.LockScreen, called
/// through Windows PowerShell because it is a WinRT API). Runs hidden; takes a second or two.
pub fn set_lock_screen(image: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$m = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 }
$opTask = ($m | Where-Object { $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
$actTask = ($m | Where-Object { $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncAction' })[0]
[Windows.Storage.StorageFile, Windows.Storage, ContentType = WindowsRuntime] | Out-Null
[Windows.System.UserProfile.LockScreen, Windows.System.UserProfile, ContentType = WindowsRuntime] | Out-Null
$t = $opTask.MakeGenericMethod([Windows.Storage.StorageFile]).Invoke($null, @([Windows.Storage.StorageFile]::GetFileFromPathAsync($env:BDD_LOCK_IMAGE)))
$t.Wait(-1) | Out-Null
$a = $actTask.Invoke($null, @([Windows.System.UserProfile.LockScreen]::SetImageFileAsync($t.Result)))
$a.Wait(-1) | Out-Null
"#;
        let path = std::fs::canonicalize(image).unwrap_or_else(|_| image.to_path_buf());
        let mut s = path.display().to_string();
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            s = stripped.to_string();
        }
        let out = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", SCRIPT])
            .env("BDD_LOCK_IMAGE", &s)
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .output();
        match out {
            Ok(o) if o.status.success() => log::info!("Lock screen -> {s}"),
            Ok(o) => log::warn!("Lock screen change failed: {}", String::from_utf8_lossy(&o.stderr).trim()),
            Err(e) => log::warn!("Couldn't start PowerShell for the lock screen: {e}"),
        }
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    other_os::set_lock_screen(image);
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    log::info!("(unsupported system) would set the lock screen to {}", image.display());
}

/// True when a laptop is running on its battery.
pub fn on_battery() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        let mut st: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
        unsafe { GetSystemPowerStatus(&mut st) != 0 && st.ACLineStatus == 0 }
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    return other_os::on_battery();
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    false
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
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    other_os::set_run_at_startup(enabled);
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let _ = enabled;
}

/// Keep a single-instance mutex handle, or close it again when another copy already holds the
/// mutex (a leaked handle would keep the mutex alive after that copy quits).
#[cfg(windows)]
fn claim(handle: windows_sys::Win32::Foundation::HANDLE, exists: bool) -> bool {
    if handle.is_null() {
        return false;
    }
    if exists {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(handle) };
        return false;
    }
    true
}

/// Wait up to `secs` for `acquire` to succeed (used right after an update, while the old copy
/// is still closing).
pub fn acquire_waiting(acquire: fn() -> bool, secs: u64) -> bool {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        if acquire() {
            return true;
        }
        if std::time::Instant::now() >= until {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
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
        claim(handle, unsafe { GetLastError() } == ERROR_ALREADY_EXISTS)
    }
    #[cfg(not(windows))]
    lock_file("background.lock")
}

/// Single instance elsewhere: hold a lock on a file in the data folder for the life of the
/// process (the system drops it when the process ends, even after a crash).
#[cfg(not(windows))]
fn lock_file(name: &str) -> bool {
    crate::paths::ensure_dirs();
    let path = crate::paths::data_dir().join(name);
    let Ok(f) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path) else {
        return true; // can't make the file: don't stop the app over it
    };
    match f.try_lock() {
        Ok(()) => {
            std::mem::forget(f); // keep the lock until the process exits
            true
        }
        Err(std::fs::TryLockError::WouldBlock) => false,
        Err(std::fs::TryLockError::Error(e)) => {
            log::warn!("Couldn't lock {}: {e}", path.display());
            true
        }
    }
}

/// True while the window is open (in another process). Used to hold off an automatic update
/// until the window is closed.
pub fn window_open() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::OpenMutexW;
        const SYNCHRONIZE: u32 = 0x0010_0000;
        let name = wide("Local\\BingDynamicDesktop.Window");
        let handle = unsafe { OpenMutexW(SYNCHRONIZE, 0, name.as_ptr()) };
        if handle.is_null() {
            return false;
        }
        unsafe { CloseHandle(handle) };
        true
    }
    #[cfg(not(windows))]
    {
        let path = crate::paths::data_dir().join("window.lock");
        let Ok(f) = std::fs::OpenOptions::new().write(true).open(&path) else { return false };
        matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock))
    }
}

/// Ask Windows for a folder (the Browse buttons). Uses the standard folder picker via
/// PowerShell so no extra libraries are needed. None if cancelled.
pub fn pick_folder(start: &str) -> Option<String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const SCRIPT: &str = r#"
Add-Type -AssemblyName System.Windows.Forms
$d = New-Object System.Windows.Forms.FolderBrowserDialog
$d.SelectedPath = $env:BDD_START
if ($d.ShowDialog() -eq 'OK') { [Console]::Out.Write($d.SelectedPath) }
"#;
        let out = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-STA", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", SCRIPT])
            .env("BDD_START", start)
            .creation_flags(0x0800_0000)
            .output()
            .ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!s.is_empty()).then_some(s)
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    return other_os::pick_folder(start);
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = start;
        None
    }
}

/// Give the borderless window Windows' own border, rounded corners (Windows 11) and shadow.
#[cfg(windows)]
#[allow(dead_code)] // the Tauri window gets its border and shadow from Tauri now
pub fn native_window_frame(hwnd: isize) {
    use windows_sys::Win32::Graphics::Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE};
    use windows_sys::Win32::UI::Controls::MARGINS;
    let hwnd = hwnd as windows_sys::Win32::Foundation::HWND;
    unsafe {
        let round: u32 = 2; // DWMWCP_ROUND
        DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &round as *const u32 as *const _, 4);
        let m = MARGINS { cxLeftWidth: 1, cxRightWidth: 1, cyTopHeight: 1, cyBottomHeight: 1 };
        DwmExtendFrameIntoClientArea(hwnd, &m);
    }
}

/// Returns false if the window is already open in another process.
pub fn acquire_window_instance() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        use windows_sys::Win32::System::Threading::CreateMutexW;
        let name = wide("Local\\BingDynamicDesktop.Window");
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        claim(handle, unsafe { GetLastError() } == ERROR_ALREADY_EXISTS)
    }
    #[cfg(not(windows))]
    lock_file("window.lock")
}

/// Bring the already-open window to the front.
pub fn focus_existing_window() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE};
        let hwnd = FindWindowW(std::ptr::null(), wide("Bing Dynamic Desktop").as_ptr());
        if !hwnd.is_null() {
            ShowWindow(hwnd, SW_RESTORE);
            SetForegroundWindow(hwnd);
        }
    }
}

pub fn open_folder(path: &Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    other_os::open_folder(path);
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let _ = path;
}

/// Open a web page in the default browser.
pub fn open_url(url: &str) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(url).spawn();
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    other_os::open_url(url);
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let _ = url;
}
