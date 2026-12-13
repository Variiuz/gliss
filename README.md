# Gliss

![Gliss](assets/gliss_hero_banner.jpg)

A minimal, native Windows 11 frosted-glass **Now Playing & Volume** fly-in built in pure Rust (`windows` crate only — zero third-party deps, ~670 KB).

## Highlights

- **Real Windows 11 Frosted Glass** — GPU-composited live desktop blur with album art flowing into the glass across the fly-in, control center, and installer.
- **Form-Factor Themes** — Switch live between **Liquid Glass**, **Dynamic Notch**, **Micro Pill**, **Vinyl Deck**, **Glassed OG**, **Windows 11**, **Frosted Light**, or drop custom `*.ini` themes into `%APPDATA%\Gliss\themes\`.
- **Adaptive Volume OSD** — Replaces the default Windows 11 volume pop-in cleanly (`WH_KEYBOARD_LL` + CoreAudio): slides in its own compact themed Volume pill, or morphs directly into the Now Playing fly-in when it's already on screen.
- **Interactive When You Want It** — Click-through by default; turn it off for Prev/Play/Next buttons, swipe up to dismiss, click cover/title to open in Spotify, click or scroll the timeline to seek, and scroll anywhere else on the pill for volume. Always zero focus stealing and hidden automatically over fullscreen games and videos.
- **Spotify First, Multi-Artist & Smooth Timeline** — Powered by Windows SMTC with live multi-artist enrichment + edge-fade marquee, silky animated timeline glides on skip/restart/seek, customizable stay duration (`1.5s–10s`), animations toggle, and built-in SHA-256 auto-updater.

## Install

Download **`gliss-setup.exe`** from [Releases](https://git.vrsn.dev/variiuz/gliss/releases/latest). Installs per-user to `%LOCALAPPDATA%\Gliss` with optional Start with Windows and clean uninstall support.

## Build

```powershell
.\build.ps1
```

Outputs `dist\gliss.exe` and `dist\gliss-setup.exe`.

## Themes

| Theme | Form |
| --- | --- |
| **Liquid Glass** *(default)* | See-through crystal pill (`358×68`) with flowing album art |
| **Dynamic Notch** | Flush top-bezel docked notch (`332×58`, flat top, circular art) |
| **Micro Pill** | Slim single-line stadium capsule (`318×44`) + bottom hairline |
| **Vinyl Deck** | Showcase card (`404×98`, `74×74` cover, dual timestamps, 4-bar meter) |
| **Glassed OG** | Deeper smoked obsidian glass with subtle radial aura |
| **Windows 11** | Native Fluent 2 acrylic (`8px` corners + live Windows accent) |
| **Frosted Light** | Airy translucent light glass with dark typography |

<details>
<summary>Config, Custom Themes & CLI</summary>

Config: `%APPDATA%\Gliss\config.ini`  
Custom themes: `%APPDATA%\Gliss\themes\*.ini` (see `_custom_theme_template.ini.txt` in that folder — supports glass optics, colors, `layout = standard|notch|compact|card`, `pill_width`, `pill_height`, `art_size`, `art_radius`, `dock_top`, and `top_margin`).

```text
gliss.exe                       Start in tray (or open Control Center if running)
gliss.exe --menu                Open Control Center
gliss.exe --preview             Preview Now Playing fly-in
gliss.exe --preview-volume      Preview integrated Volume fly-in
gliss.exe --theme <id>          Switch active theme
gliss.exe --quit                Stop running instance
gliss-setup.exe [--install|--uninstall]
```

</details>

---

[MIT License](LICENSE) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Code of Conduct](CODE_OF_CONDUCT.md)
