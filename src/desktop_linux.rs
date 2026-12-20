//! Linux desktop integration: wallpaper, lock screen, battery, start at login, folder picker.
//! Everything goes through the desktop's own command-line tools, so no extra libraries are needed.

use std::fmt::Write as _;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;
use std::{env, fs, thread};

/// Longest we wait for a desktop tool before giving up on it.
const TIMEOUT: Duration = Duration::from_secs(15);

/// Desktops with their own way of setting the wallpaper. Gnome also covers Unity, Budgie,
/// Pantheon and GNOME Flashback, which read the GNOME settings. Wlroots is any other Wayland
/// compositor that leaves the wallpaper to a helper (river, Wayfire, niri, labwc, Qtile...).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Desktop { Gnome, Cinnamon, Mate, Xfce, Kde, Lxqt, Lxde, Sway, Hyprland, Cosmic, Deepin, Wlroots, Other }

/// Name fragments, checked in order (so "xubuntu" is XFCE, not GNOME, and "LXDE-pi-wayfire"
/// is LXDE).
const DESKTOP_NAMES: [(&str, Desktop); 27] = [
    ("cinnamon", Desktop::Cinnamon), ("mate", Desktop::Mate), ("xfce", Desktop::Xfce), ("xubuntu", Desktop::Xfce),
    ("kde", Desktop::Kde), ("plasma", Desktop::Kde), ("kubuntu", Desktop::Kde), ("lxqt", Desktop::Lxqt),
    ("lubuntu", Desktop::Lxqt), ("lxde", Desktop::Lxde), ("sway", Desktop::Sway), ("hyprland", Desktop::Hyprland),
    ("cosmic", Desktop::Cosmic), ("deepin", Desktop::Deepin), ("dde", Desktop::Deepin), ("gnome", Desktop::Gnome),
    ("unity", Desktop::Gnome), ("budgie", Desktop::Gnome), ("pantheon", Desktop::Gnome), ("ubuntu", Desktop::Gnome),
    ("river", Desktop::Wlroots), ("wayfire", Desktop::Wlroots), ("niri", Desktop::Wlroots), ("labwc", Desktop::Wlroots),
    ("qtile", Desktop::Wlroots), ("dwl", Desktop::Wlroots), ("hikari", Desktop::Wlroots),
];

/// The desktop from XDG_CURRENT_DESKTOP (colon-separated, first known name wins), else from
/// DESKTOP_SESSION. Short names ("dde", "dwl") must match a whole name, not part of one.
fn detect(current: &str, session: &str) -> Desktop {
    let known = |name: &str| {
        let name = name.to_ascii_lowercase();
        let base = name.rsplit('/').next().unwrap_or(&name).to_string();
        DESKTOP_NAMES
            .iter()
            .find(|(key, _)| if key.len() <= 3 { base == *key } else { name.contains(key) })
            .map(|&(_, d)| d)
    };
    let found = current.split(':').chain([session]).filter(|n| !n.is_empty()).find_map(known);
    // A Wayland session we don't know by name still has its own compositor; the helpers that
    // work on wlroots-style compositors are the best bet there.
    found.unwrap_or(Desktop::Other)
}

fn wayland_session() -> bool {
    env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland") || env::var_os("WAYLAND_DISPLAY").is_some()
}

fn current_desktop() -> Desktop {
    let var = |key| env::var(key).unwrap_or_default();
    detect(&var("XDG_CURRENT_DESKTOP"), &var("DESKTOP_SESSION"))
}

/// Position of a "Picture fit" choice in the tables below: fill, fit, stretch, centre, span.
fn fit_index(fit: &str) -> usize {
    match fit { "fit" => 1, "stretch" => 2, "centre" => 3, "span" => 4, _ => 0 }
}

/// picture-options for GNOME, Cinnamon and MATE.
const GNOME_OPTIONS: [&str; 5] = ["zoom", "scaled", "stretched", "centered", "spanned"];
/// xfdesktop image-style: 1 centered, 3 stretched, 4 scaled, 5 zoomed, 6 spanning.
const XFCE_STYLES: [&str; 5] = ["5", "4", "3", "1", "6"];
/// plasma-apply-wallpaperimage --fill-mode, and the same as a Plasma FillMode number.
const KDE_MODES: [(&str, u8); 5] =
    [("preserveAspectCrop", 2), ("preserveAspectFit", 1), ("stretch", 0), ("pad", 6), ("preserveAspectCrop", 2)];
const LXQT_MODES: [&str; 5] = ["zoom", "fit", "stretch", "center", "zoom"];
const LXDE_MODES: [&str; 5] = ["crop", "fit", "stretch", "center", "screen"];
const SWAY_MODES: [&str; 5] = ["fill", "fit", "stretch", "center", "fill"];
/// feh with --no-xinerama treats all monitors as one picture, which is span.
const FEH_ARGS: [&[&str]; 5] = [&["--bg-fill"], &["--bg-max"], &["--bg-scale"], &["--bg-center"], &["--bg-fill", "--no-xinerama"]];
/// xwallpaper: one mode flag, then the file. --zoom fills, --maximize fits.
const XWALLPAPER_MODES: [&str; 5] = ["--zoom", "--maximize", "--stretch", "--center", "--zoom"];
/// nitrogen --set-*: zoom-fill fills, zoom fits.
const NITROGEN_MODES: [&str; 5] = ["--set-zoom-fill", "--set-zoom", "--set-scaled", "--set-centered", "--set-zoom-fill"];
/// swww img --resize: crop fills, fit fits, no centres (swww can't stretch, so fill).
const SWWW_RESIZE: [&str; 5] = ["crop", "fit", "crop", "no", "crop"];
/// hyprpaper fit prefixes (hyprpaper 0.7+): "" covers.
const HYPRPAPER_FIT: [&str; 5] = ["", "contain:", "", "", ""];
/// COSMIC scaling_mode.
const COSMIC_MODES: [&str; 5] = ["Zoom", "Fit((0.0, 0.0, 0.0))", "Stretch", "Fit((0.0, 0.0, 0.0))", "Zoom"];

/// Set the desktop wallpaper with the desktop's own tool. True if it worked.
///
/// GNOME (and the desktops built on it) cache the picture by its URI and ignore a "change" to
/// the same URI. That's fine here: the daemon passes a different file for each time of day and
/// each day, so the URI always changes. No query string is added to force a reload.
pub fn set_wallpaper(image: &Path, fit: &str) -> bool {
    let path = absolute(image);
    let file = path.to_string_lossy();
    let uri = file_uri(&path);
    let i = fit_index(fit);
    let desktop = current_desktop();
    let ok = match desktop {
        Desktop::Gnome => gnome_like("org.gnome.desktop.background", &uri, i, true),
        Desktop::Cinnamon => gnome_like("org.cinnamon.desktop.background", &uri, i, false),
        Desktop::Mate => gset("org.mate.background", "picture-options", GNOME_OPTIONS[i]) && gset("org.mate.background", "picture-filename", &file),
        Desktop::Xfce => xfce(&file, i),
        Desktop::Kde => kde(&file, &uri, i),
        Desktop::Lxqt => run("pcmanfm-qt", &["--set-wallpaper", &file, &format!("--wallpaper-mode={}", LXQT_MODES[i])]),
        Desktop::Lxde => run("pcmanfm", &["--set-wallpaper", &file, &format!("--wallpaper-mode={}", LXDE_MODES[i])]),
        Desktop::Sway => run("swaymsg", &["output", "*", "bg", &sway_path(&file), SWAY_MODES[i]]) || wayland_helper(&file, i),
        Desktop::Hyprland => hyprpaper(&file, i) || wayland_helper(&file, i),
        Desktop::Cosmic => cosmic(&path, i),
        Desktop::Deepin => deepin(&uri) || gnome_like("org.gnome.desktop.background", &uri, i, false),
        Desktop::Wlroots => wayland_helper(&file, i),
        // Unknown desktop: in a Wayland session only a Wayland helper can show anything; on X11
        // the root-window tools work with any window manager (i3, Openbox, bspwm, awesome...).
        Desktop::Other if wayland_session() => wayland_helper(&file, i),
        Desktop::Other => x11_root(&file, i),
    };
    if !ok {
        let name = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        log::warn!("Couldn't set the wallpaper on this desktop ({desktop:?}, XDG_CURRENT_DESKTOP={name:?})");
    }
    ok
}

/// GNOME-style schemas: picture-options, then picture-uri. GNOME 42+ also has
/// picture-uri-dark for dark mode; older versions lack the key, which is fine.
fn gnome_like(schema: &str, uri: &str, i: usize, dark: bool) -> bool {
    let ok = gset(schema, "picture-options", GNOME_OPTIONS[i]) && gset(schema, "picture-uri", uri);
    if ok && dark {
        gset(schema, "picture-uri-dark", uri);
    }
    ok
}

/// XFCE keeps a picture per monitor and workspace: set every .../last-image that xfconf
/// lists, and the image-style next to it.
fn xfce(file: &str, i: usize) -> bool {
    let list = output("xfconf-query", &["-c", "xfce4-desktop", "-l"]).unwrap_or_default();
    let mut ok = false;
    for prop in xfce_image_props(&list) {
        let style = format!("{}/image-style", prop.strip_suffix("/last-image").unwrap_or(prop));
        run("xfconf-query", &["-c", "xfce4-desktop", "-p", &style, "-n", "-t", "int", "-s", XFCE_STYLES[i]]);
        ok |= run("xfconf-query", &["-c", "xfce4-desktop", "-p", prop, "-s", file]);
    }
    ok
}

/// The .../last-image properties in `xfconf-query -c xfce4-desktop -l` output.
fn xfce_image_props(list: &str) -> Vec<&str> {
    list.lines().map(str::trim).filter(|l| l.starts_with("/backdrop/") && l.ends_with("/last-image")).collect()
}

/// KDE Plasma: plasma-apply-wallpaperimage (its --fill-mode is recent), else Plasma's script
/// interface over D-Bus, else the tool without a fill mode.
fn kde(file: &str, uri: &str, i: usize) -> bool {
    let (mode, number) = KDE_MODES[i];
    if run("plasma-apply-wallpaperimage", &["--fill-mode", mode, file]) {
        return true;
    }
    let script = kde_script(uri, number);
    let call = ["org.kde.plasmashell", "/PlasmaShell", "org.kde.PlasmaShell.evaluateScript", script.as_str()];
    run("qdbus6", &call)
        || run("qdbus", &call)
        || run("dbus-send", &["--session", "--print-reply", "--dest=org.kde.plasmashell", call[1], call[2], &format!("string:{script}")])
        || run("plasma-apply-wallpaperimage", &[file])
}

/// Plasma desktop script that puts the picture on every desktop. The URI is percent-encoded,
/// so it can't break out of the quotes.
fn kde_script(uri: &str, fill_mode: u8) -> String {
    format!(
        "var ds = desktops(); for (var i = 0; i < ds.length; i++) {{ var d = ds[i]; \
         d.wallpaperPlugin = 'org.kde.image'; d.currentConfigGroup = ['Wallpaper', 'org.kde.image', 'General']; \
         d.writeConfig('Image', '{uri}'); d.writeConfig('FillMode', {fill_mode}); }}"
    )
}

/// Hyprland's own wallpaper daemon, if it's running: load the picture, show it on every
/// monitor, then drop the pictures no longer shown.
fn hyprpaper(file: &str, i: usize) -> bool {
    if !run("hyprctl", &["hyprpaper", "listloaded"]) {
        return false;
    }
    run("hyprctl", &["hyprpaper", "preload", file]);
    let ok = run("hyprctl", &["hyprpaper", "wallpaper", &format!(",{}{file}", HYPRPAPER_FIT[i])])
        || run("hyprctl", &["hyprpaper", "wallpaper", &format!(",{file}")]);
    if ok {
        run("hyprctl", &["hyprpaper", "unload", "unused"]);
    }
    ok
}

/// Wallpaper helpers that work on any wlroots-style Wayland compositor: swww (with a fade) if
/// its daemon is running, else swaybg, which this app keeps running itself.
fn wayland_helper(file: &str, i: usize) -> bool {
    if run("swww", &["query"]) {
        return run("swww", &["img", file, "--resize", SWWW_RESIZE[i], "--transition-type", "fade", "--transition-duration", "1.5"]);
    }
    swaybg(file, SWAY_MODES[i])
}

/// Start swaybg with the new picture, then stop the one this app started before (its PID is
/// kept in the data folder, so this works across restarts and updates). swaybg is left running
/// when the app quits, so the wallpaper stays.
fn swaybg(file: &str, mode: &str) -> bool {
    let child = Command::new("swaybg")
        .args(["-o", "*", "-i", file, "-m", mode])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(_) => return false,
    };
    // swaybg exits straight away if it can't reach the compositor.
    thread::sleep(Duration::from_millis(400));
    if let Ok(Some(_)) = child.try_wait() {
        return false;
    }
    let pid_file = crate::paths::data_dir().join("swaybg.pid");
    if let Some(old) = fs::read_to_string(&pid_file).ok().and_then(|s| s.trim().parse::<u32>().ok()) {
        let is_swaybg = fs::read(format!("/proc/{old}/comm")).is_ok_and(|c| c.starts_with(b"swaybg"));
        if old != child.id() && is_swaybg {
            thread::sleep(Duration::from_millis(300));
            _ = Command::new("kill").arg(old.to_string()).status();
        }
    }
    let _ = fs::write(&pid_file, child.id().to_string());
    // Reap it whenever it ends, so it never lingers as a zombie of this process.
    thread::spawn(move || child.wait());
    true
}

/// X11 with a plain window manager: draw on the root window with whichever tool is installed.
fn x11_root(file: &str, i: usize) -> bool {
    let mut feh = FEH_ARGS[i].to_vec();
    feh.push(file);
    // xwallpaper first: feh can exit with success without setting anything (seen on Xvfb).
    run("xwallpaper", &[XWALLPAPER_MODES[i], file])
        || run("feh", &feh)
        || run("nitrogen", &[NITROGEN_MODES[i], "--save", file])
        || run("hsetroot", &[if i == 1 { "-full" } else { "-fill" }, file])
        || run("xsetbg", &[file])
}

/// COSMIC: cosmic-bg watches its config, so writing the "all displays" entry is enough.
fn cosmic(path: &Path, i: usize) -> bool {
    let Some(dir) = config_home().map(|c| c.join("cosmic/com.system76.CosmicBackground/v1")) else { return false };
    let write = || -> io::Result<()> {
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("same-on-all"), "true")?;
        fs::write(dir.join("all"), cosmic_entry(path, i))
    };
    match write() {
        Ok(()) => true,
        Err(e) => {
            log::warn!("Couldn't write the COSMIC background settings: {e}");
            false
        }
    }
}

fn cosmic_entry(path: &Path, i: usize) -> String {
    let p = path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "(\n    output: \"all\",\n    source: Path(\"{p}\"),\n    filter_by_theme: false,\n    rotation_frequency: 300,\n    \
         filter_method: Lanczos,\n    scaling_mode: {},\n    sampling_method: Alphanumeric,\n)",
        COSMIC_MODES[i]
    )
}

/// Deepin (DDE): its appearance service, under its newer (DDE 23) or older name.
fn deepin(uri: &str) -> bool {
    run("dbus-send", &["--session", "--print-reply", "--dest=org.deepin.dde.Appearance1", "/org/deepin/dde/Appearance1", "org.deepin.dde.Appearance1.Set", "string:background", &format!("string:{uri}")])
        || run("dbus-send", &["--session", "--print-reply", "--dest=com.deepin.daemon.Appearance", "/com/deepin/daemon/Appearance", "com.deepin.daemon.Appearance.Set", "string:background", &format!("string:{uri}")])
}

/// $XDG_CONFIG_HOME, else ~/.config.
fn config_home() -> Option<PathBuf> {
    let config = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    config.or_else(|| env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| PathBuf::from(h).join(".config")))
}

/// Quote a path for `swaymsg output * bg`. Sway splits the command at unquoted spaces, strips
/// the quotes from an argument that starts with one, turns $$ into $, then expands the path
/// like a shell (wordexp). So the path goes in shell single quotes, after its leading "/".
fn sway_path(file: &str) -> String {
    let (lead, rest) = file.strip_prefix('/').map_or(("", file), |rest| ("/", rest));
    format!("{lead}'{}'", rest.replace('\'', r"'\''").replace('$', "$$"))
}

/// Put the same picture on the lock screen where the desktop has a setting for it (GNOME,
/// MATE, KDE). Cinnamon's lock screen already shows the desktop picture; others: nothing.
pub fn set_lock_screen(image: &Path) {
    let path = absolute(image);
    let uri = file_uri(&path);
    let ok = match current_desktop() {
        Desktop::Gnome => gset("org.gnome.desktop.screensaver", "picture-uri", &uri),
        Desktop::Mate => gset("org.mate.screensaver", "picture-filename", &path.to_string_lossy()),
        Desktop::Kde => {
            let groups = ["--group", "Greeter", "--group", "Wallpaper", "--group", "org.kde.image", "--group", "General"];
            let args = [&["--file", "kscreenlockerrc"][..], &groups, &["--key", "Image", &uri]].concat();
            run("kwriteconfig6", &args) || run("kwriteconfig5", &args)
        }
        _ => return,
    };
    if ok {
        log::info!("Lock screen -> {}", path.display());
    }
}

/// True when a laptop is running on its battery.
pub fn on_battery() -> bool {
    on_battery_at(Path::new("/sys/class/power_supply"))
}

/// On battery when there's a system battery and either every mains/USB supply is offline, or
/// there are no such supplies and the battery is discharging. Batteries in mice and keyboards
/// (scope "Device") don't count.
fn on_battery_at(root: &Path) -> bool {
    let read = |dir: &Path, name: &str| fs::read_to_string(dir.join(name)).map(|s| s.trim().to_string()).unwrap_or_default();
    let (mut supplies, mut online, mut battery, mut discharging) = (false, false, false, false);
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let dir = entry.path();
        let kind = read(&dir, "type");
        if kind == "Mains" || kind.starts_with("USB") {
            supplies = true;
            online |= read(&dir, "online").parse::<u8>().is_ok_and(|v| v > 0);
        } else if kind == "Battery" && read(&dir, "scope") != "Device" {
            battery = true;
            discharging |= read(&dir, "status") == "Discharging";
        }
    }
    battery && if supplies { !online } else { discharging }
}

/// Start at login with an XDG autostart entry; turning it off removes the file.
pub fn set_run_at_startup(enabled: bool) {
    let Some(file) = autostart_file() else {
        log::warn!("No HOME or XDG_CONFIG_HOME; can't change start at login");
        return;
    };
    let result = if enabled {
        let Some(exe) = app_path() else { return };
        file.parent().map_or(Ok(()), fs::create_dir_all).and_then(|_| fs::write(&file, desktop_entry(&exe)))
    } else {
        fs::remove_file(&file).or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
    };
    if let Err(e) = result {
        log::warn!("Couldn't update {}: {e}", file.display());
    }
}

/// $XDG_CONFIG_HOME/autostart/bing-dynamic-desktop.desktop, else under ~/.config.
fn autostart_file() -> Option<PathBuf> {
    Some(config_home()?.join("autostart").join("bing-dynamic-desktop.desktop"))
}

/// What to start at login: the AppImage when running from one, else this executable.
fn app_path() -> Option<String> {
    if let Some(appimage) = env::var("APPIMAGE").ok().filter(|p| p.starts_with('/')) {
        return Some(appimage);
    }
    let exe = env::current_exe().ok()?.to_string_lossy().into_owned();
    // After an update replaced the file, Linux reports the running one as "... (deleted)".
    Some(exe.strip_suffix(" (deleted)").unwrap_or(&exe).to_string())
}

fn desktop_entry(exe: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Bing Dynamic Desktop\n\
         Comment=Daily Bing wallpaper, re-lit for every time of day\n\
         Exec={} --background\nIcon={ICON_NAME}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        exec_quote(exe)
    )
}

const ICON_NAME: &str = "bing-dynamic-desktop";

/// The app-menu entry (GNOME's Activities, KDE's launcher, XFCE's Whisker menu...), with the
/// sun icon. Opening it opens the window. Rewritten only when it changes (the app moved).
pub fn install_menu_entry() {
    let Some(data) = env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| PathBuf::from(h).join(".local/share")))
    else {
        return;
    };
    let Some(exe) = app_path() else { return };
    let icon = data.join("icons/hicolor/256x256/apps").join(format!("{ICON_NAME}.png"));
    if !icon.exists() {
        let size = 256;
        let img = image::RgbaImage::from_raw(size, size, crate::sun_icon::sun_rgba(size));
        if let Some(img) = img {
            let _ = icon.parent().map(fs::create_dir_all);
            if let Err(e) = img.save(&icon) {
                log::warn!("Couldn't save the menu icon: {e}");
            }
        }
    }
    let file = data.join("applications").join(format!("{ICON_NAME}.desktop"));
    let entry = menu_entry(&exe);
    if fs::read_to_string(&file).ok().as_deref() != Some(entry.as_str()) {
        let _ = file.parent().map(fs::create_dir_all);
        if let Err(e) = fs::write(&file, entry) {
            log::warn!("Couldn't add the app-menu entry: {e}");
        }
    }
}

fn menu_entry(exe: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Bing Dynamic Desktop\n\
         Comment=Daily Bing wallpaper, re-lit for every time of day\n\
         Exec={}\nIcon={ICON_NAME}\nTerminal=false\nCategories=Utility;GTK;\n\
         StartupWMClass=bing-dynamic-desktop\nKeywords=wallpaper;background;bing;dynamic;\n",
        exec_quote(exe)
    )
}

/// Quote one Exec argument per the Desktop Entry spec: double quotes, with " ` $ \ escaped by a
/// backslash; then the file's own string escaping doubles every backslash again. % becomes %%.
fn exec_quote(arg: &str) -> String {
    let mut out = String::from("\"");
    for c in arg.chars() {
        match c {
            '"' | '`' | '$' => _ = write!(out, r"\\{c}"),
            '\\' => out.push_str(r"\\\\"),
            '%' => out.push_str("%%"),
            '\n' => out.push_str(r"\n"),
            '\t' => out.push_str(r"\t"),
            '\r' => out.push_str(r"\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Ask for a folder with whichever dialog tool is installed (KDE and LXQt try kdialog first).
/// Blocks until the user answers. None if there's no tool or the user cancelled.
pub fn pick_folder(start: &str) -> Option<String> {
    let home = env::var("HOME").unwrap_or_default();
    let start = if start.is_empty() { home.as_str() } else { start };
    let filename = format!("--filename={}/", start.trim_end_matches('/'));
    let zenity = ("zenity", vec!["--file-selection", "--directory", "--title=Choose a folder", &filename]);
    let kdialog = ("kdialog", vec!["--title", "Choose a folder", "--getexistingdirectory", start]);
    let yad = ("yad", vec!["--file", "--directory", "--title=Choose a folder", &filename]);
    let order = match current_desktop() {
        Desktop::Kde | Desktop::Lxqt => [kdialog, zenity, yad],
        _ => [zenity, kdialog, yad],
    };
    for (cmd, args) in order {
        let out = match Command::new(cmd).args(&args).stdin(Stdio::null()).output() {
            Ok(out) => out,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => {
                log::warn!("Couldn't run {cmd}: {e}");
                continue;
            }
        };
        let picked = String::from_utf8_lossy(&out.stdout).trim_end_matches(['\r', '\n']).to_string();
        return (out.status.success() && !picked.is_empty()).then_some(picked);
    }
    log::warn!("No folder picker found; install zenity, kdialog or yad");
    None
}

/// Show a folder in the file manager.
pub fn open_folder(path: &Path) {
    spawn_opener(path.as_os_str());
}

/// Open a web page in the default browser.
pub fn open_url(url: &str) {
    spawn_opener(url.as_ref());
}

/// xdg-open without waiting; a thread reaps it so it doesn't linger as a zombie.
fn spawn_opener(target: &std::ffi::OsStr) {
    match Command::new("xdg-open").arg(target).stdin(Stdio::null()).stdout(Stdio::null()).spawn() {
        Ok(mut child) => {
            thread::spawn(move || child.wait());
        }
        Err(e) => log::warn!("Couldn't run xdg-open: {e}"),
    }
}

fn absolute(path: &Path) -> PathBuf {
    fs::canonicalize(path).or_else(|_| std::path::absolute(path)).unwrap_or_else(|_| path.to_path_buf())
}

/// A file:// URI with everything but unreserved characters and "/" percent-encoded.
fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            uri.push(b as char);
        } else {
            _ = write!(uri, "%{b:02X}");
        }
    }
    uri
}

fn gset(schema: &str, key: &str, value: &str) -> bool {
    run("gsettings", &["set", schema, key, &gvariant_str(value)])
}

/// A GVariant text string: single quotes, with ' and \ escaped.
fn gvariant_str(s: &str) -> String {
    let mut out = String::from("'");
    for c in s.chars() {
        match c {
            '\'' | '\\' => _ = write!(out, "\\{c}"),
            c if c.is_ascii_control() => _ = write!(out, "\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

fn run(cmd: &str, args: &[&str]) -> bool {
    output(cmd, args).is_some()
}

/// Run a tool and return its output if it succeeded. A tool that isn't installed just gives
/// None; one that hangs is stopped after TIMEOUT.
fn output(cmd: &str, args: &[&str]) -> Option<String> {
    let spawned = Command::new(cmd).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let child = match spawned {
        Ok(child) => child,
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                log::warn!("Couldn't run {cmd}: {e}");
            }
            return None;
        }
    };
    let pid = child.id().to_string();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || tx.send(child.wait_with_output()));
    let what = args.iter().take(3).copied().collect::<Vec<_>>().join(" ");
    match rx.recv_timeout(TIMEOUT) {
        Ok(Ok(out)) if out.status.success() => return Some(String::from_utf8_lossy(&out.stdout).into_owned()),
        Ok(Ok(out)) => log::info!("{cmd} {what} failed: {}", String::from_utf8_lossy(&out.stderr).trim()),
        Ok(Err(e)) => log::warn!("{cmd} {what} failed: {e}"),
        Err(_) => {
            log::warn!("{cmd} {what} didn't finish within {}s; stopping it", TIMEOUT.as_secs());
            _ = Command::new("kill").arg(&pid).status();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_desktops() {
        use Desktop::*;
        let cases = [
            ("ubuntu:GNOME", "ubuntu", Gnome), ("Budgie:GNOME", "", Gnome), ("Unity:Unity7:ubuntu", "", Gnome),
            ("Pantheon", "", Gnome), ("X-Cinnamon", "cinnamon", Cinnamon), ("MATE", "", Mate), ("XFCE", "xubuntu", Xfce),
            ("KDE", "plasma", Kde), ("LXQt", "Lubuntu", Lxqt), ("LXDE-pi-wayfire", "", Lxde), ("sway", "", Sway),
            ("", "mate", Mate), ("", "plasmawayland", Kde), ("", "xubuntu", Xfce), ("", "/usr/share/xsessions/gnome", Gnome),
            ("Hyprland", "hyprland", Hyprland), ("COSMIC", "cosmic", Cosmic), ("Deepin", "", Deepin), ("DDE", "", Deepin),
            ("river", "", Wlroots), ("wayfire", "", Wlroots), ("niri", "", Wlroots), ("labwc:wlroots", "", Wlroots),
            ("GNOME-Flashback:GNOME", "", Gnome), ("", "i3", Other), ("hidden", "", Other), ("", "", Other),
        ];
        for (current, session, want) in cases {
            assert_eq!(detect(current, session), want, "{current:?} / {session:?}");
        }
    }

    #[test]
    fn maps_fit_choices_for_each_desktop() {
        // fit: GNOME/Cinnamon/MATE, XFCE, KDE, LXQt, LXDE, sway, feh
        let rows = [
            ("fill", "zoom", "5", ("preserveAspectCrop", 2), "zoom", "crop", "fill", &["--bg-fill"][..]),
            ("fit", "scaled", "4", ("preserveAspectFit", 1), "fit", "fit", "fit", &["--bg-max"]),
            ("stretch", "stretched", "3", ("stretch", 0), "stretch", "stretch", "stretch", &["--bg-scale"]),
            ("centre", "centered", "1", ("pad", 6), "center", "center", "center", &["--bg-center"]),
            ("span", "spanned", "6", ("preserveAspectCrop", 2), "zoom", "screen", "fill", &["--bg-fill", "--no-xinerama"]),
        ];
        for (fit, gnome, xfce, kde, lxqt, lxde, sway, feh) in rows {
            let i = fit_index(fit);
            let got = (GNOME_OPTIONS[i], XFCE_STYLES[i], KDE_MODES[i], LXQT_MODES[i], LXDE_MODES[i], SWAY_MODES[i], FEH_ARGS[i]);
            assert_eq!(got, (gnome, xfce, kde, lxqt, lxde, sway, feh), "{fit}");
        }
        assert_eq!(fit_index("something else"), fit_index("fill"));
    }

    #[test]
    fn writes_cosmic_entries() {
        let e = cosmic_entry(Path::new(r#"/home/a "b"/x.jpg"#), 0);
        assert!(e.contains(r#"source: Path("/home/a \"b\"/x.jpg"),"#), "{e}");
        assert!(e.contains("scaling_mode: Zoom,"));
        assert!(cosmic_entry(Path::new("/x.jpg"), 1).contains("scaling_mode: Fit((0.0, 0.0, 0.0)),"));
    }

    #[test]
    fn encodes_file_uris() {
        assert_eq!(file_uri(Path::new("/home/a b/ü.jpg")), "file:///home/a%20b/%C3%BC.jpg");
        assert_eq!(file_uri(Path::new("/x/it's #1 (50%)?.jpg")), "file:///x/it%27s%20%231%20%2850%25%29%3F.jpg");
        assert_eq!(file_uri(Path::new("/a-b_c.d~e/F9.png")), "file:///a-b_c.d~e/F9.png");
    }

    #[test]
    fn quotes_values_for_tools() {
        assert_eq!(gvariant_str(r"/a b/it's\x.jpg"), r"'/a b/it\'s\\x.jpg'");
        assert_eq!(gvariant_str("a\nb"), r"'a\u000ab'");
        assert_eq!(sway_path("/a b/c (1);d$e.jpg"), "/'a b/c (1);d$$e.jpg'");
        assert_eq!(sway_path(r#"/it's "x".jpg"#), r#"/'it'\''s "x".jpg'"#);
        let script = kde_script("file:///a%20b.jpg", 6);
        assert!(script.contains("d.writeConfig('Image', 'file:///a%20b.jpg'); d.writeConfig('FillMode', 6);"));
    }

    #[test]
    fn writes_the_autostart_entry() {
        assert_eq!(exec_quote("/opt/My Apps/bdd"), r#""/opt/My Apps/bdd""#);
        assert_eq!(exec_quote(r#"/o/a"b`c$d\e%f"#), r#""/o/a\\"b\\`c\\$d\\\\e%%f""#);
        let entry = desktop_entry("/opt/My Apps/bdd");
        assert!(entry.starts_with("[Desktop Entry]\nType=Application\nName=Bing Dynamic Desktop\n"));
        assert!(entry.contains("\nExec=\"/opt/My Apps/bdd\" --background\n"));
        assert!(entry.ends_with("\nX-GNOME-Autostart-enabled=true\n"));
        let menu = menu_entry("/opt/bdd");
        assert!(menu.contains("\nExec=\"/opt/bdd\"\nIcon=bing-dynamic-desktop\n"), "{menu}");
    }

    #[test]
    fn finds_xfce_image_properties() {
        let list = "/backdrop/screen0/monitor0/image-path\n/backdrop/screen0/monitor0/workspace0/last-image\n\
                    /backdrop/screen0/monitoreDP-1/workspace0/image-style\n/backdrop/screen0/monitoreDP-1/workspace0/last-image\n\
                    /backdrop/screen0/monitoreDP-1/workspace1/last-image\n/backdrop/single-workspace-mode\n/desktop-icons/last-image\n";
        let want = ["/backdrop/screen0/monitor0/workspace0/last-image", "/backdrop/screen0/monitoreDP-1/workspace0/last-image", "/backdrop/screen0/monitoreDP-1/workspace1/last-image"];
        assert_eq!(xfce_image_props(list), want);
    }

    /// Build a fake /sys/class/power_supply ("type=Mains online=0" per supply) and check it.
    fn battery_case(tag: &str, supplies: &[(&str, &str)]) -> bool {
        let root = env::temp_dir().join(format!("bdd-power-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        for (name, attrs) in supplies {
            fs::create_dir_all(root.join(name)).unwrap();
            for (key, value) in attrs.split_whitespace().filter_map(|a| a.split_once('=')) {
                fs::write(root.join(name).join(key), format!("{value}\n")).unwrap();
            }
        }
        let result = on_battery_at(&root);
        fs::remove_dir_all(&root).unwrap();
        result
    }

    #[test]
    fn reads_battery_state_from_sysfs() {
        let bat = ("BAT0", "type=Battery status=Discharging");
        assert!(battery_case("unplugged", &[("AC", "type=Mains online=0"), bat]));
        assert!(!battery_case("plugged", &[("AC", "type=Mains online=1"), ("BAT0", "type=Battery status=Charging")]));
        // An empty USB-C port must not count as "unplugged" while the mains adapter is in.
        assert!(!battery_case("idle-usb-c", &[("AC", "type=Mains online=1"), ("ucsi-source-psy-USBC000:001", "type=USB online=0"), bat]));
        assert!(!battery_case("usb-c-charger", &[("ucsi-source-psy-USBC000:001", "type=USB online=2"), bat]));
        assert!(battery_case("no-mains", &[bat]));
        assert!(!battery_case("no-mains-full", &[("BAT0", "type=Battery status=Full")]));
        assert!(!battery_case("desktop", &[]));
        assert!(!battery_case("mouse", &[("hidpp_battery_0", "type=Battery status=Discharging scope=Device")]));
        assert!(!battery_case("no-battery", &[("AC", "type=Mains online=0")]));
        assert!(!on_battery_at(Path::new("/nonexistent/power_supply")));
    }
}
