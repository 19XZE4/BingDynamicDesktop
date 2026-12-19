//! The system-tray icon and its menu (Windows).

use std::time::{Duration, Instant};

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE, WM_QUIT,
};

use crate::daemon::{self, Daemon};
use crate::engine;

/// A small sun drawn in code, so the exe needs no icon file.
fn sun_icon() -> Icon {
    let size = 32u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let c = (size as f32 - 1.0) / 2.0;
    for y in 0..size {
        for x in 0..size {
            let (dx, dy) = (x as f32 - c, y as f32 - c);
            let d = (dx * dx + dy * dy).sqrt();
            let angle = dy.atan2(dx);
            let ray = (angle * 8.0).cos() > 0.6 && d > 10.0 && d < 15.5;
            let i = ((y * size + x) * 4) as usize;
            if d < 8.5 {
                rgba[i..i + 4].copy_from_slice(&[255, 190, 40, 255]);
            } else if d < 9.5 {
                rgba[i..i + 4].copy_from_slice(&[240, 140, 20, 255]);
            } else if ray {
                rgba[i..i + 4].copy_from_slice(&[255, 170, 30, 255]);
            }
        }
    }
    Icon::from_rgba(rgba, size, size).expect("icon")
}

/// Kept to a minimum for now: open the window, or quit.
pub fn run(mut daemon: Daemon) {
    let open = MenuItem::new("Open Bing Dynamic Desktop", true, None);
    let quit = MenuItem::new("Quit", true, None);
    let menu = Menu::new();
    let _ = menu.append_items(&[&open, &PredefinedMenuItem::separator(), &quit]);
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("Bing Dynamic Desktop")
        .with_icon(sun_icon())
        .build()
        .expect("tray icon");

    if !daemon.cfg.setup_done {
        daemon::open_settings();
    }

    let menu_rx = MenuEvent::receiver();
    let tray_rx = TrayIconEvent::receiver();
    let mut next_tick = Instant::now();
    let mut last_tooltip = String::new();
    loop {
        // Pump Windows messages so the tray icon and menu work.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    engine::kill_running();
                    return;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        while let Ok(ev) = menu_rx.try_recv() {
            if ev.id == open.id() {
                daemon::open_settings();
            } else if ev.id == quit.id() {
                engine::kill_running();
                return;
            }
        }
        while let Ok(ev) = tray_rx.try_recv() {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                daemon::open_settings();
            }
        }
        if Instant::now() >= next_tick {
            next_tick = Instant::now() + Duration::from_secs(1);
            daemon.tick();
            if daemon.quit_requested {
                engine::kill_running();
                return;
            }
            let tip = daemon.tooltip();
            if tip != last_tooltip {
                let _ = tray.set_tooltip(Some(&tip));
                last_tooltip = tip;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
