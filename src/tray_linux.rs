//! The system-tray icon and its menu (Linux).
//!
//! Linux panels show tray icons as AppIndicators: any click opens the menu,
//! and there are no click events and no tooltip, so "Open Bing Dynamic
//! Desktop" comes first in the menu. The icon needs GTK running on this
//! thread. With no display, or no AppIndicator library, the app keeps working
//! without an icon.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::daemon::{self, Daemon};
use crate::engine;

/// Kept to a minimum for now: open the window, or quit.
pub fn run(mut daemon: Daemon) {
    let tray = Tray::start();

    if !daemon.cfg.setup_done {
        daemon::open_settings();
    }

    match &tray {
        Some(tray) => tray.run(&mut daemon),
        None => run_without_icon(&mut daemon),
    }
    engine::kill_running();
    if let Some(tray) = tray {
        tray.remove();
    }
}

/// No icon, so nothing to pump: tick every second until asked to quit.
fn run_without_icon(daemon: &mut Daemon) {
    loop {
        daemon.tick();
        if daemon.quit_requested {
            return;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

struct Tray {
    icon: TrayIcon,
    open: MenuId,
    quit: MenuId,
    dir: PathBuf,
}

impl Tray {
    /// Starts GTK and shows the icon, or says in the log why there is none.
    fn start() -> Option<Tray> {
        if !appindicator_installed() {
            log::warn!(
                "No tray icon: the AppIndicator library is missing \
                 (install libayatana-appindicator3-1)."
            );
            return None;
        }
        // GTK would otherwise call setlocale() for the whole process.
        gtk::disable_setlocale();
        // Panels show this as the icon's name.
        gtk::glib::set_application_name("Bing Dynamic Desktop");
        if let Err(e) = gtk::init() {
            log::warn!("No tray icon: GTK could not start ({e}). Is there a display?");
            return None;
        }
        match catch_unwind(AssertUnwindSafe(Tray::build)) {
            Ok(Ok(tray)) => Some(tray),
            Ok(Err(e)) => {
                log::warn!("No tray icon: {e}");
                None
            }
            Err(_) => {
                log::warn!("No tray icon: the AppIndicator library failed to load.");
                None
            }
        }
    }

    fn build() -> Result<Tray, String> {
        let open = MenuItem::new("Open Bing Dynamic Desktop", true, None);
        let quit = MenuItem::new("Quit", true, None);
        let menu = Menu::new();
        menu.append_items(&[&open, &PredefinedMenuItem::separator(), &quit])
            .map_err(|e| e.to_string())?;
        // tray-icon hands the panel a PNG file, by default under a name that
        // every tray-icon app shares. Give it a folder of this process's own,
        // so an old copy quitting during an update can't delete our icon.
        let dir = dirs::runtime_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("bing-dynamic-desktop-tray-{}", std::process::id()));
        let icon = TrayIconBuilder::new()
            .with_id("bing-dynamic-desktop")
            .with_menu(Box::new(menu))
            .with_icon(sun_icon(64)?)
            .with_temp_dir_path(&dir)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Tray { icon, open: open.id().clone(), quit: quit.id().clone(), dir })
    }

    /// Pumps GTK so the icon and its menu work, and ticks the daemon every second.
    fn run(&self, daemon: &mut Daemon) {
        let menu_rx = MenuEvent::receiver();
        let tray_rx = TrayIconEvent::receiver();
        let mut next_tick = Instant::now();
        loop {
            // Bounded, so a busy GTK can't hold up the daemon.
            for _ in 0..100 {
                if !gtk::events_pending() {
                    break;
                }
                gtk::main_iteration_do(false);
            }
            while let Ok(ev) = menu_rx.try_recv() {
                if ev.id == self.open {
                    daemon::open_settings();
                } else if ev.id == self.quit {
                    return;
                }
            }
            // AppIndicator sends no clicks today. If a panel ever does, a left
            // click opens the window, as on Windows.
            while let Ok(ev) = tray_rx.try_recv() {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                    daemon::open_settings();
                }
            }
            if Instant::now() >= next_tick {
                next_tick = Instant::now() + Duration::from_secs(1);
                daemon.tick();
                if daemon.quit_requested {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Takes the icon off the panel and deletes its PNG and folder.
    fn remove(self) {
        drop(self.icon);
        let _ = std::fs::remove_dir(&self.dir);
    }
}

/// tray-icon opens the AppIndicator library at run time and panics when it is
/// missing, so look for it first, under the same names it tries.
fn appindicator_installed() -> bool {
    use std::ffi::{c_char, c_int, c_void};
    extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    }
    const RTLD_LAZY: c_int = 1;
    // Left open on purpose: tray-icon opens the same library right after.
    [
        c"libayatana-appindicator3.so.1",
        c"libappindicator3.so.1",
        c"libayatana-appindicator3.so",
        c"libappindicator3.so",
    ]
    .iter()
    .any(|name| unsafe { !dlopen(name.as_ptr(), RTLD_LAZY).is_null() })
}

/// The Windows tray's sun, drawn at any size (its shapes sit on a 32-px grid).
/// 64 px keeps it sharp on HiDPI panels.
fn sun_icon(size: u32) -> Result<Icon, String> {
    Icon::from_rgba(crate::sun_icon::sun_rgba(size), size, size).map_err(|e| e.to_string())
}
