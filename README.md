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
The AI models run on Apple Silicon (M1 and later) through Metal; the recommended one depends on
how much memory the Mac has (about two thirds of it can go to the GPU). Intel Macs use colour grading.

### On Linux

Unzip anywhere and run `./bing-dynamic-desktop`. It adds itself to your app menu and shows a
sun in the tray where the desktop has one (KDE, XFCE, Cinnamon, MATE, Budgie, LXQt; on GNOME
install the AppIndicator extension, which Ubuntu has already, or the app's own [GNOME extension](#gnome-extension)). Without a tray, open it again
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
The AI models run on x86_64 Linux through Vulkan, on NVIDIA, AMD and Intel graphics alike: you
need the Vulkan loader and your GPU's Vulkan driver (Ubuntu/Debian: `libvulkan1 mesa-vulkan-drivers`,
Fedora: `vulkan-loader mesa-vulkan-drivers`, Arch: `vulkan-icd-loader` plus `vulkan-radeon` or
`vulkan-intel`; NVIDIA's own driver includes it). `vulkaninfo` (from `vulkan-tools`) helps it
name your card; AMD VRAM is read from `/sys`.

### GNOME extension

On GNOME there's also a top-bar menu (a sun) as a GNOME Shell extension, for GNOME 45 to 49.
It shows the time of day and when it changes, today's picture, a progress line while the
pictures are being made, and has *Open Bing Dynamic Desktop*, *Make today's set again*, *Back
to live time*, *Check for new picture* and, when the app isn't running, *Start the app*.

* **From extensions.gnome.org** (once it's published): search for "Bing Dynamic Desktop" at
  <https://extensions.gnome.org/> or in the *Extension Manager* app, and switch it on.
* **By hand:** download `bing-dynamic-desktop@19xze4.github.io.shell-extension.zip` from the
  release, run `gnome-extensions install --force bing-dynamic-desktop@19xze4.github.io.shell-extension.zip`,
  log out and back in (on X11, Alt+F2 then `r` is enough), then
  `gnome-extensions enable bing-dynamic-desktop@19xze4.github.io`.

The extension is a separate, GPL-2.0-or-later program (in `gnome-extension/`) that only reads
the app's `status.json` and writes requests to its `command.txt`. It finds the app from the
app-menu entry the app adds the first time it runs
(`~/.local/share/applications/bing-dynamic-desktop.desktop`), and the data in the `data`
folder next to the program, else `~/.local/share/BingDynamicDesktop`. If the app lives
somewhere else, set the program and data folder in the extension's settings. The extension
itself still needs the app; it doesn't replace it.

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
  see its set, or drag the row sideways to spin through them.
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

On Windows NVIDIA cards use the CUDA build and AMD/Intel use Vulkan; on Linux every GPU uses
Vulkan (stable-diffusion.cpp has no Linux CUDA download); on Apple Silicon Macs it's Metal, with
about 65% of unified memory counted as VRAM. Engine downloads are checked against a pinned SHA-256
on Windows and against the SHA-256 GitHub records for the release asset on Mac and Linux.
If the AI step fails, that day falls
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
made automatically by GitHub Actions (see [Releasing](#releasing)).

## The window

The window is HTML/CSS (in `ui/`, built into the exe) shown by [Tauri](https://tauri.app): WebView2 on
Windows (built into Windows 10 and 11), WKWebView on macOS, WebKitGTK on Linux. The Rust side
(`src/window.rs`) gives the page its data and serves the pictures. That keeps the frosted
glass, blur and animations from the design, and makes macOS and Linux ports mostly a matter of
wallpaper and tray code.

The glass is drawn on the GPU. On Linux the app asks WebKitGTK to composite on the GPU, and only
turns off its DMA-BUF renderer (`WEBKIT_DISABLE_DMABUF_RENDERER=1`) with NVIDIA's driver or
without a GPU render node; a value you set yourself is kept. Where there's no GPU (software
WebGL, a VM, Xvfb, or slow first frames) the window switches to a low-effects look: plain
see-through panels instead of blurs, and no endless animations. `BDD_EFFECTS=low` or `full`
forces either look. The shared sizes, glass and button styles are CSS variables and classes at
the top of `ui/index.html` (`.glass`, `.pop`, `.btn`, `.btn-pill`, `.tint`, `.chip`, `.card`).

On a Mac the same page has a Liquid Glass look (`html.mac` at the end of the styles in
`ui/index.html`). `ui/glass.js` draws the wallpaper and the glass over it with WebGL, because
WebKit can't bend a background with CSS; without WebGL it falls back to plain blurred glass.
`BDD_LOOK=mac` shows this look on Windows or Linux, for testing.

## Building

```sh
cargo build --release                                   # on Windows
cargo build --release --target x86_64-pc-windows-gnu    # cross-compile from Linux (needs mingw-w64)
cargo test
```

On Linux you need the WebKitGTK dev packages (`libwebkit2gtk-4.1-dev`). Tauri crates are pinned
in `Cargo.lock` (newer tauri-macros/codegen releases don't match tauri 2.11.6).

Command-line options: `--settings`, `--background`, `--once [--force]`, `--schedule`,
`--process-folder <dir>`, `--set-wallpaper <picture> [fit]`.

### Releasing

Releases are automatic. Every push to `main` builds Windows, macOS and Linux on GitHub Actions
(workflow "Build and release"). When the `version` in `Cargo.toml` has no `vX.Y.Z` tag yet,
the same run tags that commit and publishes the release with
`BingDynamicDesktop-vX.Y.Z-windows.zip`, `-macos.zip` and `-linux.zip`, which installed copies
pick up through "Check for updates". So to release: bump `version` in `Cargo.toml`, build once
so `Cargo.lock` follows, optionally write `release-notes/vX.Y.Z.md`, commit and push.

The zips can also be built by hand with `packaging/windows/build.sh` (cross-compiles on Linux
with mingw-w64), `packaging/linux/build.sh` and `packaging/macos/build.sh` (on a Mac).

The release also carries the GNOME extension's zip, built by `packaging/gnome/build.sh`
(`dist/bing-dynamic-desktop@19xze4.github.io.shell-extension.zip`; its name has no `-linux`, so
the app's updater ignores it). Bump `version-name` in `gnome-extension/metadata.json` when the
extension changes.

**Publishing the extension:** sign in at <https://extensions.gnome.org/> (make an account the
first time), choose **Upload** (<https://extensions.gnome.org/upload/>), pick the
`.shell-extension.zip` from the release, accept the licence terms and send it. A volunteer
reviews it, usually within a few days; after that it shows up in search and in Extension
Manager. Each new version is uploaded the same way.

## Licence

© 2026 Ziobro Industries Corp. All rights reserved. The source is here to read, and the
released program is free to download and use. It is not open source: see [LICENSE](LICENSE).
