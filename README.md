# Bing Dynamic Desktop

A Windows tray app that downloads Bing's image of the day, uses a local AI model to make a
version of it for each of 11 times of day, and switches your wallpaper as the sun moves.

Midnight · Morning twilight · Sunrise · Early morning · Late morning · Noon · Afternoon ·
Late afternoon · Sunset · Evening twilight · Night

## Using it

1. Run `bing-dynamic-desktop.exe`. A sun icon appears in the tray and the settings window opens.
2. **Location:** enter your zipcode (and country code) and press *Look up*, or choose fixed
   sunrise/sunset times instead. The schedule for today is shown underneath.
3. **Images:** the app detects your graphics card and recommends a model. Change it if you like.
4. Press **Save and start**. The first run downloads the AI engine and model (about 12 GB for
   the Balanced model), then makes the 11 images, starting with the one for right now.

After that it runs quietly in the tray and starts with Windows. Double-click the tray icon, or
right-click it, for settings, "check for a new image now", "remake today's images", pause and quit.

## How it works

| Step | What happens |
| --- | --- |
| Download | Every 30 minutes it asks Bing (`HPImageArchive.aspx`) for the day's image and downloads the 4K version once. |
| Classify | OpenAI CLIP (ViT-B/32, ~600 MB, on the CPU) labels the scene (mountains, city, coast, wildlife, underwater…) and which time of day the photo already shows. The scene shapes the edit prompt and how strongly it's applied, and the untouched photo is used for the time of day it already shows. |
| Generate | [stable-diffusion.cpp](https://github.com/leejet/stable-diffusion.cpp) runs **FLUX.1 Kontext [dev]**, an instruction-based image editor ("change the time of day of this mountain landscape to sunset…, keep the same composition"). It runs at about 1 megapixel, then the original's full-resolution detail is laid back on top so the result is still sharp at 4K. |
| Schedule | Sun elevation is computed for your location every day (NOAA formulas), so phase times follow the seasons and daylight saving automatically. |
| Switch | Every 20 seconds it checks the phase and sets the wallpaper when it changes. |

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

Near the poles, events that don't happen that day are skipped. Fixed-time mode uses the same
layout around your sunrise and sunset.

### Model tiers

| Tier | For | Model | Download |
| --- | --- | --- | --- |
| Basic | any PC | colour grading, no AI | none |
| Light | 4–6 GB VRAM | Kontext Q3_K_S + T5 Q3, ~0.6 MP | ~9 GB |
| Balanced | 8–12 GB VRAM | Kontext Q4_K_M + T5 Q5, 1 MP | ~12 GB |
| Quality | 16 GB+ VRAM | Kontext Q8_0 + T5 Q8, 1 MP | ~19 GB |

NVIDIA cards use the CUDA build, AMD/Intel use Vulkan. If the AI step fails, that day falls
back to colour grading and the error shows in the settings window. FLUX.1 [dev] weights are
under a non-commercial licence.

## Files

* Settings: `%APPDATA%\BingDynamicDesktop\config.json`
* Images, engine, models, logs: `%LOCALAPPDATA%\BingDynamicDesktop\`
  (`app.log`, `engine.log` for the last AI run)

## Building

```sh
cargo build --release                                   # on Windows
cargo build --release --target x86_64-pc-windows-gnu    # cross-compile from Linux (needs mingw-w64)
cargo test
```

Command-line options: `--settings`, `--background`, `--once [--force]`, `--schedule`,
`--process-folder <dir>`.
