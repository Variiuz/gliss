# Contributing to Gliss

Thanks for contributing to Gliss!

## Principles

- **Zero third-party dependencies** — Gliss uses only Microsoft's official `windows`, `windows-core`, and `windows-numerics` crates. Please do not introduce external runtime, UI, HTTP, or image crates.
- **Native Windows 11 feel** — Keep binaries small, fast, PerMonitorV2 DPI aware, fullscreen-safe, and non-obstructive.
- **Zero compiler warnings** — All PRs must compile cleanly with `cargo test --workspace` and `.\build.ps1`.

## Local Development

Requirements: Windows 11 and the Rust MSVC toolchain (`x86_64-pc-windows-msvc`).

```powershell
# Run unit tests
cargo test --workspace

# Build release executables (dist\gliss.exe and dist\gliss-setup.exe)
.\build.ps1

# Preview themes & modes locally
.\dist\gliss.exe --preview --theme dynamic-notch
.\dist\gliss.exe --preview-volume
.\dist\gliss.exe --menu
```

## Contributing Themes

You can prototype themes locally by placing a `.ini` file in `%APPDATA%\Gliss\themes\` (see `_custom_theme_template.ini.txt` in that directory). For built-in theme proposals, include a live screenshot over both dark and bright backgrounds.

## Submitting Changes

1. Branch from `main` with a descriptive branch name.
2. Keep commits focused and clear.
3. Verify `cargo test --workspace` passes and include screenshots for any UI or theme change.
4. Open a Pull Request on [git.vrsn.dev/variiuz/gliss](https://git.vrsn.dev/variiuz/gliss).
