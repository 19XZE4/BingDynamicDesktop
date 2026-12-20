# Bing Dynamic Desktop

A tray app for Windows (with Mac and Linux versions) that downloads Bing's image of the day, uses a local AI model to make a
version of it for each of 11 times of day, and switches your wallpaper as the sun moves.

Midnight · Morning twilight · Sunrise · Early morning · Late morning · Noon · Afternoon ·
Late afternoon · Sunset · Evening twilight · Night

## Using it

1. Unzip, keeping `WebView2Loader.dll` next to the exe, and run `bing-dynamic-desktop.exe`. A sun icon appears in the tray and the main window opens.
2. Click the gear (under the pencil, right of the timeline) and enter your ZIP code under
   **Location**, so the times of day follow your sun.
3. Under **AI model**, pick a model. The recommended one for your graphics card is marked;
   *Install* downloads it with a progress bar under its name. *Colour grading* needs no download.
4. Close the window. The app keeps running in the tray and makes the new set
   when the daily picture is posted (or at a time you choose).

### On a Mac

Unzip and drag **Bing Dynamic Desktop.app** to Applications. The app isn't notarized by Apple,
so the first time, right-click it and choose **Open**, then **Open** again (or run
`xattr -dr com.apple.quarantine "/Applications/Bing Dynamic Desktop.app"`). It lives in the
menu bar (a sun), not the Dock, and keeps its data in `~/Library/Application Support/BingDynamicDesktop`.
The AI models are Windows-only for now, so a Mac uses colour grading.

### On Linux

Unzip anywhere and run `./bing-dynamic-desktop`. It adds itself to your app menu and shows a
sun in the tray where the desktop has one (KDE, XFCE, Cinnamon, MATE, Budgie, LXQt; on GNOME
install the AppIndicator extension, which Ubuntu has already). Without a tray, open it again
from the app menu. Data lives in a `data` folder next to the program.

You need WebKitGTK 4.1 and GTK 3 (Ubuntu/Debian: `sudo apt install libwebkit2gtk-4.1-0
libayatana-appindicator3-1`; Fedora: `webkit2gtk4.1 libayatana-appindicator-gtk3`; Arch:
`webkit2gtk-4.1 libayatana-appindicator`). The folder picker uses zenity or kdialog.

Wallpaper works on X11 and Wayland with: GNOME (and Ubuntu, Budgie, Pantheon, Flashback), KDE
Plasma 5/6, XFCE, Cinnamon, MATE, LXQt, LXDE, COSMIC, Deepin, Sway, Hyprland (hyprpaper),
and other wlroots compositors such as river, Wayfire, niri and labwc (through `swww` if it's
running, else `swaybg`). On X11 window managers (i3, Openbox, bspwm, awesome...) it uses
`xwallpaper`, `feh`, `nitrogen` or `hsetroot`, whichever is installed. The lock screen follows
along on GNOME, KDE and MATE (Cinnamon and XFCE lock screens show the desktop picture anyway).
To check your desktop: `./bing-dynamic-desktop --set-wallpaper some-picture.jpg`.
The AI models are Windows-only for now, so Linux uses colour grading.

### The main window

* The wallpaper fills the window, with the time of day's name and its hours top left.
* **Timeline:** a glass bar of the whole day. Grey sections turn into colour as each picture is
  made. Drag the scrubber or click a section to preview it; the desktop follows. The side arrows
  (move the mouse near an edge) or the ← → keys step through the times of day.
  *Back to live time* returns to following the sun.
* **Edit mode (pencil):** drag the edges between times of day (5-minute steps), click an edge to
  type an exact time, right-click a section (or squeeze it very narrow) to remove it from every
  day. *Restore removed times* brings them back (hover it to pick one). *Match the sun again*
  undoes hand-set times. All of this is saved.
* **Past week** (button at the top): the last days' pictures, oldest on the left. Click one to
  see its set.
* Under the timeline: what the AI is doing, *Pause/Resume*, and *Remake today's set*.

### Settings

One scrolling page: when to make new wallpapers and what to show until they're ready (with a
live picture of tonight), the AI model, where the daily picture comes from (Bing, Wikipedia's
picture of the day, NASA's astronomy picture, or your own web address or folder), how many days
to keep, 12/24-hour clock, picture fit, lock screen, start with Windows, only run the AI while
plugged in, location, and updates.

The tray menu is just *Open* and *Quit* for now. Left-click the icon to open the window.

## How it works

| Step | What happens |
| --- | --- |
| Download | Every 30 minutes (or from the chosen time) it asks the picture source for the day's image and downloads it once: Bing's 4K version, Wikipedia's featured picture, NASA's APOD, or your own URL/folder, falling back to the next source if allowed. |
| Classify | OpenAI CLIP (ViT-B/32, ~600 MB, on the CPU) labels the scene (mountains, city, coast, wildlife, underwater…) and which time of day the photo already shows. The scene shapes the edit prompt and how strongly it's applied, and the untouched photo is used for the time of day it already shows. |
| Generate | [stable-diffusion.cpp](https://github.com/leejet/stable-diffusion.cpp) runs **FLUX.1 Kontext [dev]**, an instruction-based image editor ("change the time of day of this mountain landscape to sunset…, keep the same composition"). It runs at about 1 megapixel, then the original's full-resolution detail is laid back on top so the result is still sharp at 4K. |
| Schedule | Sun elevation is computed for your location every day (NOAA formulas), so phase times follow the seasons and daylight saving automatically. |
| Switch | Every 20 seconds it checks the phase and sets the wallpaper when it changes, with Windows' own fade (Active Desktop), the chosen picture fit, and optionally the lock screen too. Each time of day keeps the previous day's version until its new one is made. |

### Phase boundaries

| Phase starts | When |
| --- | --- |
| Morning twilight | sun rises past −12° (nautical dawn) |
| Sunrise | official sunrise (−0.833°) |
| Early morning | sun rises past +6° (end of golden hour) |
| Late morning | halfway between early morning and noon |
| Noon | 1 hour before solar noon |
| Afternoon | 1 hour after solar noon |
| Late afternoon | halfway between afternoon and sunset |
| Sunset | sun sinks past +6° (start of golden hour) |
| Evening twilight | official sunset |
| Night | sun sinks past −12° (nautical dusk) |
| Midnight | 1 hour before solar midnight |

Near the poles, events that don't happen that day are skipped. Until a location is set, a
typical 07:00 sunrise / 17:30 sunset day is used.

### Model tiers

| Tier | For | Model | Download |
| --- | --- | --- | --- |
| Basic | any PC | colour grading, no AI | none |
| Light | 4–6 GB VRAM | Kontext Q3_K_S + T5 Q3, ~0.6 MP | ~9 GB |
| Balanced | 8–12 GB VRAM | Kontext Q4_K_M + T5 Q5, 1 MP | ~12 GB |
| Quality | 16 GB+ VRAM | Kontext Q8_0 + T5 Q8, 1 MP | ~19 GB |

NVIDIA cards use the CUDA build, AMD/Intel use Vulkan. If the AI step fails, that day falls
back to colour grading and the error shows under the timeline. FLUX.1 [dev] weights are
under a non-commercial licence.

## Files

It's portable: settings, pictures, the AI engine, models and logs all go in a `data` folder next
to the exe (`config.json`, `images\`, `engine\`, `models\`, `update\`, `app.log`, and
`engine.log` for the last AI run). Move or delete the folder to move or remove the app.
"Start with Windows" (off by default) is the only thing it writes outside that folder. If the
exe's folder isn't writable, it uses `%LOCALAPPDATA%\BingDynamicDesktop\` instead.

## Updates

In Settings, under **Updates**, *Check for updates* looks for a newer release on GitHub and, if
there is one, downloads it, installs it and restarts the app. With *Install updates
automatically* on (the default), the app in the tray does the same by itself about twice a day,
then installs it once no pictures are being made and the window is closed.

Downloads go in `data\update\`. The replaced exe and `WebView2Loader.dll` stay next to the new
ones as `.old` files until the next start. Only release zips named
`BingDynamicDesktop-vX.Y.Z-windows.zip` (or `-linux`, `-macos`) are picked up, so releases are
made with `scripts/release.sh` (see [Releasing](#releasing)).

## The window

The window is HTML/CSS (in `ui/`, built into the exe) shown by [Tauri](https://tauri.app): WebView2 on
Windows (built into Windows 10 and 11), WKWebView on macOS, WebKitGTK on Linux. The Rust side
(`src/window.rs`) gives the page its data and serves the pictures. That keeps the frosted
glass, blur and animations from the design, and makes macOS and Linux ports mostly a matter of
wallpaper and tray code.

## Building

```sh
cargo build --release                                   # on Windows
cargo build --release --target x86_64-pc-windows-gnu    # cross-compile from Linux (needs mingw-w64)
cargo test
```

On Linux you need the WebKitGTK dev packages (`libwebkit2gtk-4.1-dev`). Tauri crates are pinned
in `Cargo.lock` (newer tauri-macros/codegen releases don't match tauri 2.11.6).

On a Mac, `packaging/macos/build.sh` builds the app for Apple Silicon and Intel and zips it as
`dist/BingDynamicDesktop-vX.Y.Z-macos.zip`, and `packaging/linux/build.sh` makes
`dist/BingDynamicDesktop-vX.Y.Z-linux.zip`. GitHub Actions runs both on every push to `main`
(workflows "macOS build" and "Linux build", the Linux one on Ubuntu 22.04 for older distros);
the zips are under each run's **Artifacts**.

Command-line options: `--settings`, `--background`, `--once [--force]`, `--schedule`,
`--process-folder <dir>`, `--set-wallpaper <picture> [fit]`.

### Releasing

Installed copies update from GitHub releases, so make each one with `scripts/release.sh`, on
Linux with mingw-w64, `zip` and a signed-in `gh`. Bump `version` in `Cargo.toml`, build once so
`Cargo.lock` follows, commit, then:

```sh
scripts/release.sh 0.3.2 --dry-run          # checks and zips, only prints the git/GitHub steps
scripts/release.sh 0.3.2 --notes notes.md   # the real thing (--linux adds a Linux zip)
```

It checks that the version matches `Cargo.toml` and is newer than the last release, that `main`
is clean and up to date with GitHub, and that the tag is new. Then it builds the Windows exe,
zips it with `WebView2Loader.dll` and this README as `BingDynamicDesktop-vX.Y.Z-windows.zip` in
place of the old zip in `dist/`, commits ("Add Windows build vX.Y.Z"), tags `vX.Y.Z`, pushes,
creates the GitHub release with the zips, and checks that GitHub lists it as the latest release.
Without `--notes`, the release text is the list of commits since the last tag. `SKIP_BUILD=1`
makes a dry run skip the builds.

## Licence

© 2026 Ziobro Industries Corp. All rights reserved. The source is here to read, and the
released program is free to download and use. It is not open source: see [LICENSE](LICENSE).
