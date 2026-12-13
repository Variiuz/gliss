# Security Policy

## Supported Versions

Only the latest release on `main` receives security updates.

## Reporting a Vulnerability

Please **do not** open a public issue for security vulnerabilities.

Report vulnerabilities privately to **alexander.pahl@frostfight.com** with:
- A clear description of the issue and potential impact
- Steps to reproduce or a proof of concept
- Affected Gliss version and Windows build

You can expect an acknowledgment within 72 hours.

## Security Architecture Notes

- **Per-user, non-elevated execution** — `gliss.exe` and `gliss-setup.exe` run strictly with `asInvoker` privileges (`%LOCALAPPDATA%\Gliss` and `HKCU`), never requesting Administrator/UAC elevation or injecting DLLs into other processes.
- **Volume OSD hook scope** — When **Replace Volume OSD** is enabled, Gliss installs a lock-free `WH_KEYBOARD_LL` hook that inspects only `VK_VOLUME_UP`, `VK_VOLUME_DOWN`, and `VK_VOLUME_MUTE`. All other keys are passed straight through untouched and never logged or stored. Disabling the toggle immediately unhooks `WH_KEYBOARD_LL`.
- **Auto-updater integrity** — Update checks use native Windows TLS (WinHTTP) strictly pinned to `https://git.vrsn.dev`, reject non-HTTPS or mismatched-host download URLs, validate PE executable headers, and verify downloaded installer SHA-256 digests via Windows CNG (`BCrypt`) against the checksum published in the release notes before launching.
- **No telemetry or external API keys** — Media metadata is read locally through Windows SMTC (`GlobalSystemMediaTransportControls`).
