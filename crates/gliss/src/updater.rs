use std::env;
use std::ffi::c_void;
use std::fs;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
    WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS,
    BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider, BCryptCreateHash, BCryptDestroyHash,
    BCryptFinishHash, BCryptHashData, BCryptOpenAlgorithmProvider,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows_core::{PCWSTR, w};

pub const WM_APP_UPDATE_EVENT: u32 = 0x8000 + 105;

const ALLOWED_HOST: &str = "git.vrsn.dev";
const LATEST_RELEASE_PATH: &str = "/api/v1/repos/variiuz/gliss/releases/latest";
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub download_url: String,
    pub asset_name: String,
    pub expected_sha256: Option<String>,
    pub html_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Downloading(String),
    Installing(String),
    Error(String),
}

impl UpdateStatus {
    pub fn label(&self) -> String {
        match self {
            UpdateStatus::Idle => format!("v{} · Check for updates", CURRENT_VERSION),
            UpdateStatus::Checking => "Checking for updates...".into(),
            UpdateStatus::UpToDate => format!("Up to date (v{})", CURRENT_VERSION),
            UpdateStatus::Available(r) => format!("Update available · {}", r.tag),
            UpdateStatus::Downloading(tag) => format!("Downloading {}...", tag),
            UpdateStatus::Installing(tag) => format!("Installing {}...", tag),
            UpdateStatus::Error(msg) => format!("Update check failed: {}", msg),
        }
    }
}

pub struct AutoUpdater {
    notify_hwnd: HWND,
    status: Arc<Mutex<UpdateStatus>>,
}

impl AutoUpdater {
    pub fn new(notify_hwnd: HWND) -> Self {
        Self {
            notify_hwnd,
            status: Arc::new(Mutex::new(UpdateStatus::Idle)),
        }
    }

    pub fn status(&self) -> UpdateStatus {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn available_release(&self) -> Option<ReleaseInfo> {
        match self.status() {
            UpdateStatus::Available(r) => Some(r),
            _ => None,
        }
    }

    /// Checks Forgejo `/releases/latest` on a background thread.
    /// If `auto_install_if_newer` is true, automatically downloads & launches `gliss-setup.exe --install`
    /// only if a newer version is found (the caller also verifies fullscreen safety).
    pub fn check_now(&self, silent_if_ok: bool) {
        {
            let mut s = self.status.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(
                *s,
                UpdateStatus::Checking
                    | UpdateStatus::Downloading(_)
                    | UpdateStatus::Installing(_)
            ) {
                return;
            }
            if !silent_if_ok {
                *s = UpdateStatus::Checking;
            }
        }
        self.notify_ui();

        let status_bg = Arc::clone(&self.status);
        let hwnd_raw = self.notify_hwnd.0 as isize;
        let _ = thread::Builder::new()
            .name("gliss-updater".into())
            .spawn(move || {
                let next = match fetch_latest_release() {
                    Ok(Some(info)) => UpdateStatus::Available(info),
                    Ok(None) => UpdateStatus::UpToDate,
                    Err(e) => {
                        if silent_if_ok {
                            UpdateStatus::Idle
                        } else {
                            UpdateStatus::Error(e)
                        }
                    }
                };
                *status_bg.lock().unwrap_or_else(|e| e.into_inner()) = next;
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(hwnd_raw as *mut _)),
                        WM_APP_UPDATE_EVENT,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            });
    }

    /// Downloads the release's `gliss-setup.exe`, verifies PE header + optional SHA-256,
    /// and invokes `gliss-setup.exe --install` to atomically replace & relaunch Gliss.
    pub fn download_and_install(&self, info: ReleaseInfo) {
        {
            let mut s = self.status.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(
                *s,
                UpdateStatus::Downloading(_) | UpdateStatus::Installing(_)
            ) {
                return;
            }
            *s = UpdateStatus::Downloading(info.tag.clone());
        }
        self.notify_ui();

        let status_bg = Arc::clone(&self.status);
        let hwnd_raw = self.notify_hwnd.0 as isize;
        let _ = thread::Builder::new()
            .name("gliss-update-dl".into())
            .spawn(move || {
                let res = perform_download_and_launch(&info, &status_bg, hwnd_raw);
                if let Err(err) = res {
                    *status_bg.lock().unwrap_or_else(|e| e.into_inner()) = UpdateStatus::Error(err);
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(hwnd_raw as *mut _)),
                            WM_APP_UPDATE_EVENT,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            });
    }

    fn notify_ui(&self) {
        unsafe {
            let _ = PostMessageW(
                Some(self.notify_hwnd),
                WM_APP_UPDATE_EVENT,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

fn perform_download_and_launch(
    info: &ReleaseInfo,
    status: &Arc<Mutex<UpdateStatus>>,
    hwnd_raw: isize,
) -> Result<(), String> {
    let (host, port, path) = parse_https_url(&info.download_url)?;
    if !host.eq_ignore_ascii_case(ALLOWED_HOST) {
        return Err(format!("Blocked untrusted host: {}", host));
    }

    let bytes = winhttp_get(&host, port, &path, false)?;
    if bytes.len() < 64 * 1024 || &bytes[0..2] != b"MZ" {
        return Err("Downloaded file is not a valid Windows executable".into());
    }

    if let Some(ref expected) = info.expected_sha256 {
        let actual = sha256_hex(&bytes)?;
        if !actual.eq_ignore_ascii_case(expected) {
            return Err("SHA-256 checksum mismatch".into());
        }
    }

    let safe_ver: String = info
        .version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
        .collect();
    let dst = env::temp_dir().join(format!("gliss-setup-{}.exe", safe_ver));
    fs::write(&dst, &bytes).map_err(|e| format!("Write temp installer failed: {e}"))?;

    *status.lock().unwrap_or_else(|e| e.into_inner()) = UpdateStatus::Installing(info.tag.clone());
    unsafe {
        let _ = PostMessageW(
            Some(HWND(hwnd_raw as *mut _)),
            WM_APP_UPDATE_EVENT,
            WPARAM(0),
            LPARAM(0),
        );
    }

    Command::new(&dst)
        .arg("--install")
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Failed to launch updater: {e}"))?;

    Ok(())
}

fn fetch_latest_release() -> Result<Option<ReleaseInfo>, String> {
    let raw = winhttp_get(ALLOWED_HOST, 443, LATEST_RELEASE_PATH, true)?;
    let text = String::from_utf8(raw).map_err(|_| "Invalid UTF-8 response".to_string())?;
    let Some(info) = parse_release_json(&text) else {
        return Err("Could not parse release metadata".into());
    };
    if is_newer_version(CURRENT_VERSION, &info.version) {
        Ok(Some(info))
    } else {
        Ok(None)
    }
}

/// Native WinHTTP HTTPS GET (uses Windows TLS 1.3 + system proxy, zero third-party HTTP crates).
fn winhttp_get(host: &str, port: u16, path: &str, expect_json: bool) -> Result<Vec<u8>, String> {
    unsafe {
        let ua = to_wide(&format!("Gliss/{}", CURRENT_VERSION));
        let h_session = WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if h_session.is_null() {
            return Err("WinHttpOpen failed".into());
        }

        let _ = WinHttpSetTimeouts(h_session, 5000, 8000, 15000, 30000);

        let host_w = to_wide(host);
        let h_connect = WinHttpConnect(h_session, PCWSTR(host_w.as_ptr()), port, 0);
        if h_connect.is_null() {
            let _ = WinHttpCloseHandle(h_session);
            return Err("WinHttpConnect failed".into());
        }

        let path_w = to_wide(path);
        let h_request = WinHttpOpenRequest(
            h_connect,
            w!("GET"),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if h_request.is_null() {
            let _ = WinHttpCloseHandle(h_connect);
            let _ = WinHttpCloseHandle(h_session);
            return Err("WinHttpOpenRequest failed".into());
        }

        if expect_json {
            let hdr = to_wide("Accept: application/json\r\n");
            let _ = WinHttpAddRequestHeaders(
                h_request,
                &hdr[..hdr.len() - 1],
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            );
        }

        let sent = WinHttpSendRequest(h_request, None, None, 0, 0, 0).is_ok()
            && WinHttpReceiveResponse(h_request, std::ptr::null_mut()).is_ok();
        if !sent {
            let _ = WinHttpCloseHandle(h_request);
            let _ = WinHttpCloseHandle(h_connect);
            let _ = WinHttpCloseHandle(h_session);
            return Err("Network request failed".into());
        }

        let mut status_code: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        let _ = WinHttpQueryHeaders(
            h_request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status_code as *mut u32 as *mut c_void),
            &mut status_len,
            std::ptr::null_mut(),
        );
        if status_code != 200 {
            let _ = WinHttpCloseHandle(h_request);
            let _ = WinHttpCloseHandle(h_connect);
            let _ = WinHttpCloseHandle(h_session);
            return Err(format!("HTTP {}", status_code));
        }

        let mut out = Vec::new();
        const MAX_BYTES: usize = 32 * 1024 * 1024;
        loop {
            let mut avail: u32 = 0;
            if WinHttpQueryDataAvailable(h_request, &mut avail).is_err() || avail == 0 {
                break;
            }
            if out.len() + avail as usize > MAX_BYTES {
                let _ = WinHttpCloseHandle(h_request);
                let _ = WinHttpCloseHandle(h_connect);
                let _ = WinHttpCloseHandle(h_session);
                return Err("Response exceeded safety size limit".into());
            }
            let mut chunk = vec![0u8; avail as usize];
            let mut read: u32 = 0;
            if WinHttpReadData(
                h_request,
                chunk.as_mut_ptr() as *mut c_void,
                avail,
                &mut read,
            )
            .is_err()
                || read == 0
            {
                break;
            }
            out.extend_from_slice(&chunk[..read as usize]);
        }

        let _ = WinHttpCloseHandle(h_request);
        let _ = WinHttpCloseHandle(h_connect);
        let _ = WinHttpCloseHandle(h_session);
        Ok(out)
    }
}

/// Computes lowercase hex SHA-256 using Windows native CNG (`BCrypt`).
pub fn sha256_hex(data: &[u8]) -> Result<String, String> {
    unsafe {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        BCryptOpenAlgorithmProvider(
            &mut alg,
            BCRYPT_SHA256_ALGORITHM,
            None,
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
        .ok()
        .map_err(|_| "BCryptOpenAlgorithmProvider failed".to_string())?;

        let mut hash = BCRYPT_HASH_HANDLE::default();
        let create_res = BCryptCreateHash(alg, &mut hash, None, None, 0).ok();
        if create_res.is_err() {
            let _ = BCryptCloseAlgorithmProvider(alg, 0);
            return Err("BCryptCreateHash failed".into());
        }

        let mut digest = [0u8; 32];
        let ok = BCryptHashData(hash, data, 0).is_ok() && BCryptFinishHash(hash, &mut digest, 0).is_ok();
        let _ = BCryptDestroyHash(hash);
        let _ = BCryptCloseAlgorithmProvider(alg, 0);

        if !ok {
            return Err("BCrypt SHA-256 failed".into());
        }

        let mut hex = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{:02x}", b);
        }
        Ok(hex)
    }
}

pub fn parse_https_url(url: &str) -> Result<(String, u16, String), String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| "Only HTTPS update URLs are allowed".to_string())?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (
            h.to_string(),
            p.parse::<u16>().map_err(|_| "Invalid port".to_string())?,
        ),
        None => (authority.to_string(), 443),
    };
    if host.is_empty() {
        return Err("Empty host".into());
    }
    Ok((host, port, path.to_string()))
}

pub fn parse_semver(s: &str) -> Option<(u32, u32, u32)> {
    let trimmed = s.trim().trim_start_matches(['v', 'V']);
    let main = trimmed.split(['-', '+']).next()?;
    let mut parts = main.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

/// Zero-dependency parser for Forgejo/Gitea `/releases/latest` JSON payloads.
pub fn parse_release_json(json: &str) -> Option<ReleaseInfo> {
    let tag = extract_json_string_after(json, "\"tag_name\"")?;
    let html_url = extract_json_string_after(json, "\"html_url\"").unwrap_or_default();
    let body = extract_json_string_after(json, "\"body\"").unwrap_or_default();

    // Locate `"assets":[...]` and find `gliss-setup.exe` inside it.
    let assets_slice = json
        .find("\"assets\"")
        .map(|idx| &json[idx..])
        .unwrap_or(json);

    let (asset_name, download_url) = find_asset_url(assets_slice, "gliss-setup.exe")?;
    let expected_sha256 = extract_sha256_for_asset(&body, &asset_name);

    Some(ReleaseInfo {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        tag,
        download_url,
        asset_name,
        expected_sha256,
        html_url,
    })
}

fn find_asset_url(assets_json: &str, preferred_name: &str) -> Option<(String, String)> {
    let mut search = assets_json;
    while let Some(name_pos) = search.find("\"name\"") {
        let tail = &search[name_pos + 6..];
        let name = extract_first_json_string(tail)?;
        if name.eq_ignore_ascii_case(preferred_name) {
            let url = extract_json_string_after(tail, "\"browser_download_url\"")?;
            return Some((name, url));
        }
        search = tail;
    }
    None
}

fn extract_sha256_for_asset(body: &str, asset_name: &str) -> Option<String> {
    for line in body.lines() {
        let trimmed = line.trim();
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        let Some(file) = parts.next() else { continue };
        if hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && file.eq_ignore_ascii_case(asset_name)
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn extract_json_string_after(src: &str, key: &str) -> Option<String> {
    let idx = src.find(key)?;
    let rest = &src[idx + key.len()..];
    let colon = rest.find(':')?;
    extract_first_json_string(&rest[colon + 1..])
}

fn extract_first_json_string(src: &str) -> Option<String> {
    let start = src.find('"')?;
    let bytes = src.as_bytes();
    let mut i = start + 1;
    let mut out = String::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && i + 1 < bytes.len() {
            i += 1;
            match bytes[i] {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' if i + 4 < bytes.len() => {
                    if let Ok(code) = u16::from_str_radix(&src[i + 1..i + 5], 16)
                        && let Some(ch) = char::from_u32(code as u32)
                    {
                        out.push(ch);
                    }
                    i += 4;
                }
                other => out.push(other as char),
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            return Some(out);
        }
        // Safe UTF-8 step
        let ch = src[i..].chars().next()?;
        out.push(ch);
        i += ch.len_utf8();
    }
    None
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions_correctly() {
        assert!(is_newer_version("0.3.0", "v0.3.1"));
        assert!(is_newer_version("0.3.0", "v0.10.0"));
        assert!(is_newer_version("0.3.0", "1.0.0"));
        assert!(!is_newer_version("0.3.0", "v0.3.0"));
        assert!(!is_newer_version("0.3.0", "v0.2.9"));
    }

    #[test]
    fn validates_https_urls_strictly() {
        assert_eq!(
            parse_https_url("https://git.vrsn.dev/variiuz/gliss/releases/download/v0.3.0/gliss-setup.exe"),
            Ok((
                "git.vrsn.dev".into(),
                443,
                "/variiuz/gliss/releases/download/v0.3.0/gliss-setup.exe".into()
            ))
        );
        assert!(parse_https_url("http://git.vrsn.dev/foo").is_err());
    }

    #[test]
    fn parses_forgejo_release_json_and_checksum() {
        let sample = r####"{
            "tag_name": "v0.4.0",
            "html_url": "https://git.vrsn.dev/variiuz/gliss/releases/tag/v0.4.0",
            "body": "### SHA-256 Checksums\n```text\n0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  gliss-setup.exe\n```",
            "assets": [
                {"name": "gliss.exe", "browser_download_url": "https://git.vrsn.dev/variiuz/gliss/releases/download/v0.4.0/gliss.exe"},
                {"name": "gliss-setup.exe", "browser_download_url": "https://git.vrsn.dev/variiuz/gliss/releases/download/v0.4.0/gliss-setup.exe"}
            ]
        }"####;
        let info = parse_release_json(sample).expect("parse release");
        assert_eq!(info.tag, "v0.4.0");
        assert_eq!(info.version, "0.4.0");
        assert_eq!(
            info.download_url,
            "https://git.vrsn.dev/variiuz/gliss/releases/download/v0.4.0/gliss-setup.exe"
        );
        assert_eq!(
            info.expected_sha256.as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
    }

    #[test]
    fn computes_bcrypt_sha256() {
        assert_eq!(
            sha256_hex(b"hello").unwrap(),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }
}
