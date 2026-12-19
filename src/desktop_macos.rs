//! macOS integration: wallpaper, run at login, folder picker, battery. Shells out to
//! osascript, pmset and open, so it needs no extra crates.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

const AGENT_LABEL: &str = "io.github.bingdynamicdesktop";

/// Quote text as an AppleScript string literal. Backslashes and double quotes are escaped, and
/// so are line breaks and tabs, so the literal holds exactly the original text.
fn applescript_str(s: &str) -> String {
    // Backslashes first, so the ones added after aren't escaped again.
    let s = s.replace('\\', r"\\").replace('"', r#"\""#);
    format!("\"{}\"", s.replace('\n', r"\n").replace('\r', r"\r").replace('\t', r"\t"))
}

/// Run an AppleScript. The script is a single argument and never goes through a shell. Returns
/// what it printed, or its error text (which ends in the error number, "(-128)" for Cancel).
fn osascript(script: &str) -> Result<String> {
    let out = Command::new("/usr/bin/osascript").arg("-e").arg(script).output().context("couldn't start osascript")?;
    if !out.status.success() {
        bail!("osascript failed ({}): {}", out.status, String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// NSImageScaling and "allow clipping" for a "Picture fit" choice, the pair System Settings
/// uses. macOS can't stretch one picture across displays, so span fills each one.
fn scaling(fit: &str) -> (u8, bool) {
    match fit {
        "fit" => (3, false),    // proportionally up or down, letterboxed
        "stretch" => (1, true), // axes independently
        "centre" => (2, true),  // no scaling, cropped if too big
        _ => (3, true),         // fill and span: proportionally up or down, cropped
    }
}

/// Set the picture on every display through NSWorkspace (AppleScriptObjC): it honours the fit
/// and needs no Automation permission, unlike scripting System Events.
fn wallpaper_script(path: &str, fit: &str) -> String {
    let (scale, clip) = scaling(fit);
    format!(
        r#"use AppleScript version "2.4"
use framework "AppKit"
set u to current application's NSURL's fileURLWithPath:{path}
set opts to current application's NSDictionary's dictionaryWithObjects:{{{scale}, {clip}}} forKeys:{{current application's NSWorkspaceDesktopImageScalingKey, current application's NSWorkspaceDesktopImageAllowClippingKey}}
set ws to current application's NSWorkspace's sharedWorkspace()
repeat with s in ((current application's NSScreen's screens()) as list)
	set {{ok, err}} to (ws's setDesktopImageURL:u forScreen:(contents of s) options:opts |error|:(reference))
	if not ok then error (err's localizedDescription() as text)
end repeat"#,
        path = applescript_str(path)
    )
}

/// The classic System Events one-liner, kept as a fallback. It ignores the fit, and the first
/// time it runs macOS asks for permission to control System Events.
fn system_events_script(path: &str) -> String {
    format!(r#"tell application "System Events" to tell every desktop to set picture to {}"#, applescript_str(path))
}

/// Set the wallpaper on every display (on each one's current Space; macOS offers no way to
/// reach the others). macOS caches pictures by path, so the same path with new content may not
/// refresh. The daemon passes a different file for each time of day, which avoids that.
pub fn set_wallpaper(image: &Path, fit: &str) -> bool {
    let path = std::fs::canonicalize(image).unwrap_or_else(|_| image.to_path_buf());
    let path = path.to_string_lossy();
    if let Err(e) = osascript(&wallpaper_script(&path, fit)) {
        log::warn!("NSWorkspace couldn't set the wallpaper ({e}); trying System Events, which ignores the fit");
        if let Err(e) = osascript(&system_events_script(&path)) {
            log::warn!("Couldn't set the wallpaper to {path}: {e}");
            return false;
        }
    }
    log::info!("Wallpaper -> {path} ({fit})");
    true
}

/// Nothing to do: the macOS lock screen already shows the desktop picture.
pub fn set_lock_screen(image: &Path) {
    log::debug!("Lock screen follows the desktop picture on macOS ({})", image.display());
}

/// True when `pmset -g batt` output says the Mac draws from its battery. The first line names
/// the source, e.g. "Now drawing from 'Battery Power'".
fn parse_on_battery(pmset: &str) -> bool {
    pmset.lines().next().is_some_and(|l| l.contains("'Battery Power'"))
}

/// True when a laptop is running on its battery.
pub fn on_battery() -> bool {
    match Command::new("/usr/bin/pmset").args(["-g", "batt"]).output() {
        Ok(out) => parse_on_battery(&String::from_utf8_lossy(&out.stdout)),
        Err(e) => {
            log::debug!("Couldn't run pmset: {e}");
            false
        }
    }
}

/// Escape text for XML.
fn xml_escape(s: &str) -> String {
    // Ampersands first, so the entities added after aren't escaped again.
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// The LaunchAgent that starts the app in the tray at login.
fn launch_agent_plist(exe: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{AGENT_LABEL}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{}</string>
		<string>--background</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
</dict>
</plist>
"#,
        xml_escape(exe)
    )
}

fn launch_agent_file() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    Some(Path::new(&home).join("Library/LaunchAgents").join(format!("{AGENT_LABEL}.plist")))
}

/// Start in the tray at login, through a LaunchAgent. It takes effect from the next login:
/// launchctl is left alone, because loading the agent now would start a second copy and
/// unloading it would stop this one. Rewritten when the exe has moved (the app is portable).
pub fn set_run_at_startup(enabled: bool) {
    let Some(file) = launch_agent_file() else {
        log::warn!("HOME isn't set, so run at startup can't be changed");
        return;
    };
    if !enabled {
        match std::fs::remove_file(&file) {
            Ok(()) => log::info!("Removed {}", file.display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => log::warn!("Couldn't remove {}: {e}", file.display()),
        }
        return;
    }
    let exe = match std::env::current_exe().and_then(std::fs::canonicalize) {
        Ok(exe) => exe,
        Err(e) => {
            log::warn!("Can't find the app's own path for run at startup: {e}");
            return;
        }
    };
    let plist = launch_agent_plist(&exe.to_string_lossy());
    if std::fs::read_to_string(&file).is_ok_and(|old| old == plist) {
        return; // unchanged, so it isn't rewritten on every start
    }
    let written = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&file, plist));
    match written {
        Ok(()) => log::info!("Run at startup -> {}", file.display()),
        Err(e) => log::warn!("Couldn't write {}: {e}", file.display()),
    }
}

/// AppleScript for the folder picker, starting in `start` unless that's empty.
fn picker_script(start: &str) -> String {
    let at = if start.is_empty() { String::new() } else { format!(" default location (POSIX file {})", applescript_str(start)) };
    format!(r#"POSIX path of (choose folder with prompt "Choose a folder"{at})"#)
}

/// The picked folder from osascript's output, without the newline and the trailing slash.
fn picked_folder(out: &str) -> Option<String> {
    let s = out.strip_suffix('\n').unwrap_or(out);
    let s = if s.len() > 1 { s.strip_suffix('/').unwrap_or(s) } else { s };
    (!s.is_empty()).then(|| s.to_string())
}

/// Ask for a folder with the standard macOS picker (the Browse buttons). None if cancelled.
pub fn pick_folder(start: &str) -> Option<String> {
    let start = if Path::new(start).is_dir() { start } else { "" };
    match osascript(&picker_script(start)) {
        Ok(out) => picked_folder(&out),
        Err(e) if e.to_string().contains("(-128)") => None, // Cancel
        Err(e) => {
            log::warn!("Folder picker failed: {e}");
            None
        }
    }
}

/// Run /usr/bin/open without waiting for it. A thread waits instead, so no zombie is left
/// behind and a failure still gets logged.
fn run_open(args: &[&OsStr]) {
    let what = args.last().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
    match Command::new("/usr/bin/open").args(args).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || match child.wait() {
                Ok(status) if !status.success() => log::warn!("open {what} failed ({status})"),
                _ => {}
            });
        }
        Err(e) => log::warn!("Couldn't run open for {what}: {e}"),
    }
}

/// Show a folder in Finder. A file is revealed rather than opened, so nothing gets launched.
pub fn open_folder(path: &Path) {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    if path.is_dir() {
        run_open(&[path.as_os_str()]);
    } else {
        run_open(&[OsStr::new("-R"), path.as_os_str()]);
    }
}

/// Open a web page in the default browser. Only http(s): for other URLs `open` would launch
/// files and apps.
pub fn open_url(url: &str) {
    if url.starts_with("https://") || url.starts_with("http://") {
        run_open(&[OsStr::new(url)]);
    } else {
        log::warn!("Not opening {url}: only http(s) links are allowed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read an AppleScript string literal back the way the compiler does. None if the literal
    /// closes before its last character (whatever followed would run as code).
    fn unquote(lit: &str) -> Option<String> {
        let mut chars = lit.strip_prefix('"')?.chars();
        let mut out = String::new();
        while let Some(c) = chars.next() {
            match c {
                '\\' => out.push(match chars.next()? { 'n' => '\n', 'r' => '\r', 't' => '\t', c => c }),
                '"' => return chars.next().is_none().then_some(out),
                c => out.push(c),
            }
        }
        None
    }

    #[test]
    fn escapes_applescript_strings() {
        assert_eq!(applescript_str("/Users/nick/Pictures"), r#""/Users/nick/Pictures""#);
        assert_eq!(applescript_str(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(applescript_str(r"back\slash\"), r#""back\\slash\\""#);
        assert_eq!(applescript_str("My Pictures/día 1 🌅 壁紙"), "\"My Pictures/día 1 🌅 壁紙\"");
        assert_eq!(applescript_str("a\nb\tc\r"), r#""a\nb\tc\r""#);
        let nasty = [
            "",
            r#"x" & (do shell script "touch /tmp/pwned") & ""#,
            r#"\""#,
            r#"ends with backslash\"#,
            "line\nbreak \"quoted\" \\n literal",
            "/Volumes/Ünïcødé Disk/Bing Wallpapers/2026-12-19 dawn.jpg",
        ];
        for s in nasty {
            assert_eq!(unquote(&applescript_str(s)).as_deref(), Some(s), "{s:?}");
        }
    }

    #[test]
    fn builds_wallpaper_scripts() {
        let path = r#"/Users/nick/Bing "Daily"\dawn.jpg"#;
        let s = wallpaper_script(path, "fit");
        assert!(s.starts_with("use AppleScript version \"2.4\"\nuse framework \"AppKit\"\n"));
        assert!(s.contains(r#"fileURLWithPath:"/Users/nick/Bing \"Daily\"\\dawn.jpg""#));
        assert!(s.contains("dictionaryWithObjects:{3, false} forKeys:{current application's NSWorkspaceDesktopImageScalingKey, current application's NSWorkspaceDesktopImageAllowClippingKey}"));
        assert!(s.contains("setDesktopImageURL:u forScreen:(contents of s) options:opts |error|:(reference)"));
        assert!(s.ends_with("end repeat"));
        for (fit, pair) in [("fill", "{3, true}"), ("fit", "{3, false}"), ("stretch", "{1, true}"), ("centre", "{2, true}"), ("span", "{3, true}"), ("bogus", "{3, true}")] {
            assert!(wallpaper_script("/a.jpg", fit).contains(&format!("dictionaryWithObjects:{pair} ")), "{fit}");
        }
        assert_eq!(
            system_events_script(path),
            r#"tell application "System Events" to tell every desktop to set picture to "/Users/nick/Bing \"Daily\"\\dawn.jpg""#
        );
    }

    #[test]
    fn reads_pmset_output() {
        let ac = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=4653155)\t100%; charged; 0:00 remaining present: true\n";
        let battery = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=4653155)\t85%; discharging; 4:20 remaining present: true\n";
        let desktop = "Now drawing from 'AC Power'\n";
        let ups = "Now drawing from 'UPS Power'\n -UPS CP1500 (id=123)\t90%; discharging; (no estimate) present: true\n";
        assert!(parse_on_battery(battery));
        assert!(![ac, desktop, ups, ""].into_iter().any(parse_on_battery));
    }

    #[test]
    fn writes_launch_agent_plist() {
        let p = launch_agent_plist(r#"/Applications/Tom & Jerry's <Apps>/"BDD"/bing-dynamic-desktop"#);
        assert!(p.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC"));
        assert!(p.contains("<key>Label</key>\n\t<string>io.github.bingdynamicdesktop</string>"));
        let exe = "<string>/Applications/Tom &amp; Jerry&apos;s &lt;Apps&gt;/&quot;BDD&quot;/bing-dynamic-desktop</string>";
        let args = format!("<key>ProgramArguments</key>\n\t<array>\n\t\t{exe}\n\t\t<string>--background</string>\n\t</array>");
        assert!(p.contains(&args), "{p}");
        assert!(p.contains("<key>RunAtLoad</key>\n\t<true/>\n</dict>\n</plist>\n"));
        assert_eq!(xml_escape("a&b<c>d\"e'f"), "a&amp;b&lt;c&gt;d&quot;e&apos;f");
        assert!(launch_agent_file().is_none_or(|f| f.ends_with("Library/LaunchAgents/io.github.bingdynamicdesktop.plist")));
    }

    #[test]
    fn builds_picker_script_and_reads_the_answer() {
        assert_eq!(picker_script(""), r#"POSIX path of (choose folder with prompt "Choose a folder")"#);
        assert_eq!(
            picker_script(r#"/Users/nick/My "Pics""#),
            r#"POSIX path of (choose folder with prompt "Choose a folder" default location (POSIX file "/Users/nick/My \"Pics\""))"#
        );
        assert_eq!(picked_folder("/Users/nick/Pictures/\n").as_deref(), Some("/Users/nick/Pictures"));
        assert_eq!(picked_folder("/Volumes/Photos 2026 /\n").as_deref(), Some("/Volumes/Photos 2026 "));
        assert_eq!(picked_folder("/\n").as_deref(), Some("/"));
        assert_eq!(picked_folder("\n"), None);
        assert_eq!(picked_folder(""), None);
    }
}
