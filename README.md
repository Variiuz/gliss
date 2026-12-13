# Gliss

![Gliss — Native dark frosted glass Now Playing for Windows 11](assets/gliss_hero_banner.jpg)

A sleek, native Windows 11 frosted-glass **"Now Playing"** desktop fly-in written in pure Rust using only Microsoft's official `windows` crate — zero third-party runtimes or UI frameworks.

## Features

- **Real Windows 11 Frosted Glass Everywhere**: GPU-composited live desktop Gaussian blur (`Windows.UI.Composition` + `CreateHostBackdropBrush` + Direct2D Gaussian Blur) across the **Now Playing fly-in**, **frameless Main Menu**, and **frameless Setup installer** (custom draggable glass title bars, zero OS accent chrome).
- **Liquid-Glass Album Flow**: Multi-color album cover artwork softly diffuses and melts organically into the see-through frosted glass.
- **Built-In Form-Factor & Custom Themes**: Switch themes live from the Main Menu or Tray → **Theme** — themes change glass optics, shape, size, and layout:
  - **Liquid Glass** *(default)* — ultra see-through frosted crystal (`358×68`) with album art melting into the glass & glowing dot progress bar
  - **Dynamic Notch** — flush top-bezel docked notch (`332×58`, `dock_top = true`, flat top + curved `24px` bottom, circular album cover)
  - **Micro Pill** — ultra-slim single-line stadium capsule (`318×44`) with bottom-edge glowing progress hairline
  - **Vinyl Deck** — expansive frosted showcase card (`404×98`) with large `74×74` cover, album subtitle, dual elapsed/remaining timestamps, and 4-bar studio waveform
  - **Glassed OG** — deeper smoked obsidian glass with subtle radial album aura
  - **Windows 11** — authentic vanilla Fluent 2 dark acrylic (`8px` corners + live Windows DWM accent color)
  - **Frosted Light** — airy translucent light glass with crisp dark typography
  - **Custom Themes** — drop any `.ini` file into `%APPDATA%\Gliss\themes\` to customize glass, colors, layout, dimensions, corner radii, and top-bezel docking!
- **Adaptive Volume OSD Replacement**: Cleanly intercepts Windows volume keys (`WH_KEYBOARD_LL` + CoreAudio `IAudioEndpointVolume` in exact 2% steps) to suppress Windows 11's default bottom-center volume pop-in — morphing a live vector speaker & glowing volume bar right inside the Now Playing pill when playing, or sliding in a sleek themed Volume pill when idle (toggleable anytime in Main Menu or Tray).
- **Native Motion & Stay Duration**: DWM compositor-thread slide, micro-scale, and fade animations gliding smoothly from the top-center of whichever monitor holds your mouse cursor (`PerMonitorV2` DPI aware), with a live **Animations** toggle (smooth vs instant) and customizable **Stay Duration** (`1.5s – 10s`).
- **Native Zero-Dep Auto-Updater**: Uses Windows WinHTTP + CNG `BCrypt` SHA-256 verification to check Forgejo releases, download `gliss-setup.exe`, verify integrity, and atomically update when not in fullscreen (with manual **Update** button and **Auto-Update** toggle).
- **Rich Minimal Info & Featured Artists**: Rounded album artwork (decoded natively via WIC), `Segoe UI Variable` typography, full multi-artist/feature normalization with smooth glass-edge-fade marquee scrolling when credits overflow (zero change to stay timing), hairline progress bar, live tabular time remaining (`-M:SS`), and subtle animated acoustic waveform / pause state.
- **Non-Obstructive by Default**: 100% click-through (`WS_EX_TRANSPARENT`), zero focus stealing (`WS_EX_NOACTIVATE`), no taskbar/Alt+Tab entry — with a toggle to expose minimal interactive Prev / Play-Pause / Next controls.
- **Per-Monitor Fullscreen Suppression**: Automatically stays hidden whenever the target monitor is running an exclusive fullscreen game, borderless fullscreen game, fullscreen video, or presentation.
- **Spotify First, Zero API Keys**: Powered by Windows System Media Transport Controls (SMTC), filtered strictly to Spotify Desktop by default with a toggle for All Windows Media.
- **Native Frosted Glass Installer & Autostart**: Includes `gliss-setup.exe` with flowing glass header artwork, `%LOCALAPPDATA%\Gliss` install, Start Menu shortcut, Start with Windows, and Windows Settings → Installed Apps uninstall registration.

## One-Line Build

```powershell
.\build.ps1
```

Or directly via Cargo:

```powershell
cargo build --release -p gliss; cargo build --release -p gliss-setup
```

Outputs:
- `dist\gliss.exe` — standalone sleek executable
- `dist\gliss-setup.exe` — single-file native Windows 11 frosted glass installer

## Configuration & Custom Themes

Main config lives at `%APPDATA%\Gliss\config.ini`:

```ini
theme = liquid-glass
spotify_only = true
click_through = true
display_duration_ms = 3200
top_margin_dp = 14
show_time_remaining = true
animations = true
replace_volume_osd = true
paused = false
auto_update = true
```

To add your own theme, click **Themes** in the Gliss Main Menu (or open `%APPDATA%\Gliss\themes\`) and drop in a `.ini` file:

```ini
name = Crystal Clear
is_light = false
layout = standard          # standard | notch | compact | card
pill_width = 358.0
pill_height = 68.0
art_size = 48.0
art_radius = 12.0
dock_top = false           # true = flush with top monitor bezel (flat top corners)
# top_margin = 0.0         # optional top gap override
blur_radius = 8.0
tint_color = #0A0D14
tint_alpha = 0.14
menu_tint_alpha = 0.22
corner_radius = 24.0
menu_corner_radius = 20.0
album_flow = true
album_flow_opacity = 0.34
album_aura_opacity = 0.10
accent_mode = album        # album | system | custom
custom_accent = #60CDFF
text_primary = #F7F9FC
text_secondary = #C4CDDC
text_shadow_alpha = 0.52
rim_top_alpha = 0.48
rim_bottom_alpha = 0.14
sheen_alpha = 0.18
progress_dot = true
```

## CLI Flags

- `gliss.exe` — start quietly in tray (or open Main Menu if already running)
- `gliss.exe --menu` — open the frosted glass Control Center
- `gliss.exe --preview` — slide down a live Now Playing preview on the cursor's monitor
- `gliss.exe --preview-volume` — preview the adaptive Volume OSD integrated into Now Playing
- `gliss.exe --preview-volume-idle` — preview the standalone themed Volume pill
- `gliss.exe --theme <id>` — switch theme (`liquid-glass`, `dynamic-notch`, `micro-pill`, `vinyl-deck`, `glassed-og`, `windows-11`, `frost-light`, or custom id)
- `gliss.exe --quit` — cleanly stop running instance
- `gliss-setup.exe` / `--install` / `--uninstall` — frosted glass installer GUI or silent install/uninstall
