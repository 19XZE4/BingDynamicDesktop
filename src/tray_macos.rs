//! The menu-bar icon and its menu (macOS).
//!
//! The background app has no Dock icon (the bundle sets LSUIElement); it lives in the menu
//! bar instead. AppKit needs its event loop pumped on the main thread for the icon and menu
//! to work, so this pumps it in short slices and ticks the daemon every second.

use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSEventMask};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::daemon::{self, Daemon};
use crate::engine;

/// `open_window`: opening the app from Finder or Launchpad shows the window straight away,
/// since a menu-bar icon alone is easy to miss.
pub fn run(mut daemon: Daemon, open_window: bool) {
    let Some(mtm) = MainThreadMarker::new() else {
        log::warn!("No menu-bar icon: not on the main thread");
        return run_without_icon(&mut daemon);
    };
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();

    let tray = match Tray::build() {
        Ok(t) => Some(t),
        Err(e) => {
            log::warn!("No menu-bar icon: {e}");
            None
        }
    };
    if open_window || !daemon.cfg.setup_done {
        daemon::open_settings();
    }
    let menu_rx = MenuEvent::receiver();
    let mut next_tick = Instant::now();
    loop {
        // Handle AppKit events for up to 50 ms, then do our own work.
        let until = NSDate::dateWithTimeIntervalSinceNow(0.05);
        loop {
            let ev = unsafe { app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&until), NSDefaultRunLoopMode, true) };
            match ev {
                Some(ev) => app.sendEvent(&ev),
                None => break,
            }
        }
        if let Some(t) = &tray {
            while let Ok(ev) = menu_rx.try_recv() {
                if ev.id == t.open {
                    daemon::open_settings();
                } else if ev.id == t.quit {
                    daemon.quit_requested = true;
                }
            }
        }
        if Instant::now() >= next_tick {
            next_tick = Instant::now() + Duration::from_secs(1);
            if !daemon.quit_requested {
                daemon.tick();
            }
            if daemon.quit_requested {
                break;
            }
        }
    }
    engine::kill_running();
    drop(tray);
}

fn run_without_icon(daemon: &mut Daemon) {
    loop {
        daemon.tick();
        if daemon.quit_requested {
            engine::kill_running();
            return;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

struct Tray {
    _icon: TrayIcon,
    open: MenuId,
    quit: MenuId,
}

impl Tray {
    fn build() -> Result<Tray, String> {
        let open = MenuItem::new("Open Bing Dynamic Desktop", true, None);
        let quit = MenuItem::new("Quit Bing Dynamic Desktop", true, None);
        let menu = Menu::new();
        menu.append_items(&[&open, &PredefinedMenuItem::separator(), &quit]).map_err(|e| e.to_string())?;
        let size = 44; // 22 pt menu bar at 2x
        let icon = Icon::from_rgba(crate::sun_icon::sun_rgba(size), size, size).map_err(|e| e.to_string())?;
        let icon = TrayIconBuilder::new()
            .with_id("bing-dynamic-desktop")
            .with_tooltip("Bing Dynamic Desktop")
            .with_menu(Box::new(menu))
            .with_icon(icon)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Tray { _icon: icon, open: open.id().clone(), quit: quit.id().clone() })
    }
}
