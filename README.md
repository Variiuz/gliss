# Gliss

A sleek, native Windows 11 dark frosted-glass **"Now Playing"** desktop fly-in written in pure Rust using only Microsoft's official `windows` crate — zero third-party runtimes or UI frameworks.

## Features

- **Real Windows 11 Frosted Glass Everywhere**: GPU-composited live desktop Gaussian blur (`Windows.UI.Composition` + `CreateHostBackdropBrush` + Direct2D Gaussian Blur) with subtle album-art adaptive aura and top-lit specular glass rim across the **Now Playing fly-in**, **frameless Main Menu / Control Center**, and **frameless Setup installer** (custom draggable dark-glass title bars, zero OS accent chrome).
- **Native Motion**: DWM compositor-thread slide, micro-scale, and fade animations gliding smoothly from the top-center of the monitor holding your mouse cursor (`PerMonitorV2` DPI aware).
- **Rich Minimal Info**: Rounded album artwork (decoded natively via WIC), `Segoe UI Variable` typography, hairline progress bar, live tabular time remaining (`-M:SS`), and subtle animated acoustic waveform / pause state.
- **Non-Obstructive by Default**: 100% click-through (`WS_EX_TRANSPARENT`), zero focus stealing (`WS_EX_NOACTIVATE`), no taskbar/Alt+Tab entry — with a tray/Main Menu/config toggle to expose minimal interactive Prev / Play-Pause / Next controls.
- **Per-Monitor Fullscreen Suppression**: Automatically stays hidden whenever the target monitor is running an exclusive fullscreen game, borderless fullscreen game, fullscreen video, or presentation.
- **Spotify First, Zero API Keys**: Powered by Windows System Media Transport Controls (SMTC), filtered strictly to Spotify Desktop by default with a toggle for All Windows Media.
- **Native Frosted Glass Installer & Autostart**: Includes `gliss-setup.exe` (frameless frosted dark glass GUI) with `%LOCALAPPDATA%\Gliss` install, Start Menu shortcut, Start with Windows, and Windows Settings → Installed Apps uninstall registration.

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
- `dist\gliss-setup.exe` — single-file native Windows 11 installer

## Configuration

Stored automatically at `%APPDATA%\Gliss\config.ini` (also accessible via the system tray menu → **Open Config**):

```ini
spotify_only = true
click_through = true
display_duration_ms = 3200
top_margin_dp = 14
blur_radius = 22.0
dark_tint_alpha = 0.64
show_time_remaining = true
paused = false
```

## Installer CLI

- `gliss-setup.exe` — launches the native Windows 11 dark Mica installer GUI
- `gliss-setup.exe --install` — silent per-user install + Start with Windows + launch
- `gliss-setup.exe --uninstall` — clean removal (also invoked from Windows Settings → Installed Apps)
