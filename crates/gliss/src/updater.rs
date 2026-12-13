use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
    WINHTTP_ENABLE_SSL_REVOCATION, WINHTTP_FLAG_SECURE, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2,
    WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3, WINHTTP_OPTION_ENABLE_FEATURE,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
    WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION,
    WINHTTP_QUERY_STATUS_CODE, WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts,
};
use windows::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS,
    BCRYPT_SHA256_ALGORITHM, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptCloseAlgorithmProvider,
    BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptGenRandom, BCryptHashData,
    BCryptOpenAlgorithmProvider,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows_core::{PCWSTR, w};

pub const WM_APP_UPDATE_EVENT: u32 = 0x8000 + 105;

const ALLOWED_HOST: &str = "git.vrsn.dev";
const LATEST_RELEASE_PATH: &str = "/api/v1/repos/variiuz/gliss/releases/latest";
const ALLOWED_DOWNLOAD_PREFIX: &str = "/variiuz/gliss/releases/download/";
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MAX_JSON_BYTES: usize = 256 * 1024;
const MAX_INSTALLER_BYTES: usize = 32 * 1024 * 1024;
const MAX_REDIRECTS: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub download_url: String,
    pub asset_name: String,
    pub expected_sha256: Option<String>,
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
            UpdateStatus::Error(msg) => format!("Update failed: {}", msg),
        }
    }
}

pub struct AutoUpdater {
    notify_hwnd: HWND,
    status: Arc<Mutex<UpdateStatus>>,
    in_flight: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
}

impl AutoUpdater {
    pub fn new(notify_hwnd: HWND) -> Self {
        Self {
            notify_hwnd,
            status: Arc::new(Mutex::new(UpdateStatus::Idle)),
            in_flight: Arc::new(AtomicBool::new(false)),
            cancelled: Arc::new(AtomicBool::new(false)),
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
    /// Guarantees only one check/download runs at a time even for silent checks.
    pub fn check_now(&self, silent_if_ok: bool) {
        if self.cancelled.load(Ordering::Acquire) {
            return;
        }
        if self
            .in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }

        if !silent_if_ok {
            *self.status.lock().unwrap_or_else(|e| e.into_inner()) = UpdateStatus::Checking;
            self.notify_ui();
        }

        let status_bg = Arc::clone(&self.status);
        let in_flight_bg = Arc::clone(&self.in_flight);
        let cancelled_bg = Arc::clone(&self.cancelled);
        let hwnd_raw = self.notify_hwnd.0 as isize;
        let spawned = thread::Builder::new()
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
                if !cancelled_bg.load(Ordering::Acquire) {
                    *status_bg.lock().unwrap_or_else(|e| e.into_inner()) = next;
                    post_update_event(hwnd_raw);
                }
                in_flight_bg.store(false, Ordering::Release);
            });
        if spawned.is_err() {
            self.in_flight.store(false, Ordering::Release);
        }
    }

    /// Downloads the release's `gliss-setup.exe`, enforces mandatory SHA-256 + PE validation,
    /// stages into `%LOCALAPPDATA%\Gliss\updates\` with exclusive write lock, and launches `--update`.
    pub fn download_and_install(&self, info: ReleaseInfo) {
        if self.cancelled.load(Ordering::Acquire) {
            return;
        }
        if self
            .in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }

        *self.status.lock().unwrap_or_else(|e| e.into_inner()) =
            UpdateStatus::Downloading(info.tag.clone());
        self.notify_ui();

        let status_bg = Arc::clone(&self.status);
        let in_flight_bg = Arc::clone(&self.in_flight);
        let cancelled_bg = Arc::clone(&self.cancelled);
        let hwnd_raw = self.notify_hwnd.0 as isize;
        let spawned = thread::Builder::new()
            .name("gliss-update-dl".into())
            .spawn(move || {
                let res = perform_download_and_launch(&info, &status_bg, &cancelled_bg, hwnd_raw);
                if let Err(err) = res
                    && !cancelled_bg.load(Ordering::Acquire)
                {
                    *status_bg.lock().unwrap_or_else(|e| e.into_inner()) = UpdateStatus::Error(err);
                    post_update_event(hwnd_raw);
                }
                in_flight_bg.store(false, Ordering::Release);
            });
        if spawned.is_err() {
            self.in_flight.store(false, Ordering::Release);
        }
    }

    pub fn shutdown(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    fn notify_ui(&self) {
        if !self.cancelled.load(Ordering::Acquire) {
            post_update_event(self.notify_hwnd.0 as isize);
        }
    }
}

impl Drop for AutoUpdater {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

/// Removes staged updater executables left over from prior self-updates.
pub fn cleanup_stale_updates() {
    let Some(dir) = updates_staging_dir(false) else {
        return;
    };
    if is_reparse_point(&dir) {
        return;
    }
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            {
                let _ = fs::remove_file(p);
            }
        }
    }
}

fn post_update_event(hwnd_raw: isize) {
    if hwnd_raw != 0 {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(hwnd_raw as *mut _)),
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
    cancelled: &Arc<AtomicBool>,
    hwnd_raw: isize,
) -> Result<(), String> {
    // Fail closed: never execute an unverified update binary.
    let expected_sha = info
        .expected_sha256
        .as_deref()
        .ok_or_else(|| "Release missing required SHA-256 checksum".to_string())?;

    let (host, port, path) = validate_download_url(&info.download_url)?;
    let bytes = winhttp_get_pinned(&host, port, &path, false, MAX_INSTALLER_BYTES)?;
    if cancelled.load(Ordering::Acquire) {
        return Ok(());
    }

    validate_pe_x64(&bytes)?;

    let actual_sha = sha256_hex(&bytes)?;
    if !actual_sha.eq_ignore_ascii_case(expected_sha) {
        return Err("SHA-256 checksum mismatch".into());
    }

    let dir = updates_staging_dir(true)
        .ok_or_else(|| "Unable to resolve per-user updates directory".to_string())?;
    if is_reparse_point(&dir) {
        return Err("Refusing to stage update into a reparse point".into());
    }

    let rand_hex = random_hex_16()?;
    let dst = dir.join(format!("gliss-setup-{rand_hex}.exe"));

    // Create exclusively with FILE_SHARE_READ only (no write/delete share) and hold handle open
    // across CreateProcessW to prevent write-then-execute TOCTOU replacement.
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(&dst)
        .map_err(|e| format!("Create staging installer failed: {e}"))?;
    file.write_all(&bytes)
        .and_then(|_| file.flush())
        .map_err(|e| {
            let _ = fs::remove_file(&dst);
            format!("Write staging installer failed: {e}")
        })?;

    if cancelled.load(Ordering::Acquire) {
        drop(file);
        let _ = fs::remove_file(&dst);
        return Ok(());
    }

    *status.lock().unwrap_or_else(|e| e.into_inner()) = UpdateStatus::Installing(info.tag.clone());
    post_update_event(hwnd_raw);

    let spawn_res = Command::new(&dst)
        .arg("--update")
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Failed to launch updater: {e}"));

    // Keep `file` open until CreateProcessW has mapped the image, then drop cleanly.
    drop(file);
    spawn_res.map(|_| ())
}

fn fetch_latest_release() -> Result<Option<ReleaseInfo>, String> {
    let raw = winhttp_get_pinned(ALLOWED_HOST, 443, LATEST_RELEASE_PATH, true, MAX_JSON_BYTES)?;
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

struct WinHttpHandle(*mut c_void);

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

struct BCryptAlgGuard(BCRYPT_ALG_HANDLE);
impl Drop for BCryptAlgGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = BCryptCloseAlgorithmProvider(self.0, 0);
        }
    }
}

struct BCryptHashGuard(BCRYPT_HASH_HANDLE);
impl Drop for BCryptHashGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = BCryptDestroyHash(self.0);
        }
    }
}

/// Hardened native WinHTTP HTTPS GET:
/// - TLS 1.2/1.3 only + SSL certificate revocation checking enabled
/// - Automatic redirects disabled; manual redirect hops strictly re-validated against `ALLOWED_HOST:443`
/// - Errors on truncated streams instead of accepting partial reads
fn winhttp_get_pinned(
    initial_host: &str,
    initial_port: u16,
    initial_path: &str,
    expect_json: bool,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut cur_host = initial_host.to_string();
    let mut cur_port = initial_port;
    let mut cur_path = initial_path.to_string();

    for _hop in 0..=MAX_REDIRECTS {
        if !cur_host.eq_ignore_ascii_case(ALLOWED_HOST) || cur_port != 443 {
            return Err(format!("Blocked untrusted endpoint: {cur_host}:{cur_port}"));
        }
        if cur_path.bytes().any(|b| b <= 0x1F || b == 0x7F) {
            return Err("Invalid control character in URL path".into());
        }

        unsafe {
            let ua = to_wide(&format!("Gliss/{CURRENT_VERSION}"));
            let h_session = WinHttpHandle(WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ));
            if h_session.0.is_null() {
                return Err("WinHttpOpen failed".into());
            }

            let _ = WinHttpSetTimeouts(h_session.0, 5000, 8000, 15000, 30000);
            let protos: u32 =
                WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
            let _ = WinHttpSetOption(
                Some(h_session.0),
                WINHTTP_OPTION_SECURE_PROTOCOLS,
                Some(&protos.to_ne_bytes()),
            );

            let host_w = to_wide(&cur_host);
            let h_connect = WinHttpHandle(WinHttpConnect(
                h_session.0,
                PCWSTR(host_w.as_ptr()),
                cur_port,
                0,
            ));
            if h_connect.0.is_null() {
                return Err("WinHttpConnect failed".into());
            }

            let path_w = to_wide(&cur_path);
            let h_request = WinHttpHandle(WinHttpOpenRequest(
                h_connect.0,
                w!("GET"),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ));
            if h_request.0.is_null() {
                return Err("WinHttpOpenRequest failed".into());
            }

            // Disable automatic redirects so WinHTTP can never silently hop off ALLOWED_HOST.
            let no_redir: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
            let _ = WinHttpSetOption(
                Some(h_request.0),
                WINHTTP_OPTION_REDIRECT_POLICY,
                Some(&no_redir.to_ne_bytes()),
            );
            let revoc: u32 = WINHTTP_ENABLE_SSL_REVOCATION;
            let _ = WinHttpSetOption(
                Some(h_request.0),
                WINHTTP_OPTION_ENABLE_FEATURE,
                Some(&revoc.to_ne_bytes()),
            );

            if expect_json {
                let hdr = to_wide("Accept: application/json\r\n");
                let _ = WinHttpAddRequestHeaders(
                    h_request.0,
                    &hdr[..hdr.len() - 1],
                    WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
                );
            }

            if WinHttpSendRequest(h_request.0, None, None, 0, 0, 0).is_err()
                || WinHttpReceiveResponse(h_request.0, std::ptr::null_mut()).is_err()
            {
                return Err("Network request failed".into());
            }

            let mut status_code: u32 = 0;
            let mut status_len = std::mem::size_of::<u32>() as u32;
            WinHttpQueryHeaders(
                h_request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status_code as *mut u32 as *mut c_void),
                &mut status_len,
                std::ptr::null_mut(),
            )
            .map_err(|_| "Failed to read HTTP status".to_string())?;

            if matches!(status_code, 301 | 302 | 303 | 307 | 308) {
                let mut loc_buf = [0u16; 1024];
                let mut loc_bytes = (loc_buf.len() * 2) as u32;
                WinHttpQueryHeaders(
                    h_request.0,
                    WINHTTP_QUERY_LOCATION,
                    PCWSTR::null(),
                    Some(loc_buf.as_mut_ptr() as *mut c_void),
                    &mut loc_bytes,
                    std::ptr::null_mut(),
                )
                .map_err(|_| "Redirect missing Location header".to_string())?;
                let loc_len = (loc_bytes as usize / 2).min(loc_buf.len());
                let location = String::from_utf16_lossy(&loc_buf[..loc_len])
                    .trim_end_matches('\0')
                    .to_string();
                let (nh, np, npath) = if location.starts_with('/') {
                    (cur_host.clone(), cur_port, location)
                } else {
                    parse_https_url(&location)?
                };
                if !nh.eq_ignore_ascii_case(ALLOWED_HOST) || np != 443 {
                    return Err(format!("Blocked cross-host redirect to {nh}:{np}"));
                }
                cur_host = nh;
                cur_port = np;
                cur_path = npath;
                continue;
            }

            if status_code != 200 {
                return Err(format!("HTTP {status_code}"));
            }

            let mut out = Vec::new();
            let mut chunk = vec![0u8; 64 * 1024];
            loop {
                let mut avail: u32 = 0;
                WinHttpQueryDataAvailable(h_request.0, &mut avail)
                    .map_err(|_| "Network stream interrupted".to_string())?;
                if avail == 0 {
                    break;
                }
                if (avail as usize) > max_bytes.saturating_sub(out.len()) {
                    return Err("Response exceeded safety size limit".into());
                }
                let mut remaining = avail as usize;
                while remaining > 0 {
                    let to_read = remaining.min(chunk.len()) as u32;
                    let mut read: u32 = 0;
                    WinHttpReadData(
                        h_request.0,
                        chunk.as_mut_ptr() as *mut c_void,
                        to_read,
                        &mut read,
                    )
                    .map_err(|_| "Download truncated mid-stream".to_string())?;
                    if read == 0 {
                        return Err("Unexpected EOF during download".into());
                    }
                    out.extend_from_slice(&chunk[..read as usize]);
                    remaining = remaining.saturating_sub(read as usize);
                }
            }
            return Ok(out);
        }
    }
    Err("Too many redirects".into())
}

/// Computes lowercase hex SHA-256 using Windows native CNG (`BCrypt`).
pub fn sha256_hex(data: &[u8]) -> Result<String, String> {
    unsafe {
        let mut alg_raw = BCRYPT_ALG_HANDLE::default();
        BCryptOpenAlgorithmProvider(
            &mut alg_raw,
            BCRYPT_SHA256_ALGORITHM,
            None,
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
        .ok()
        .map_err(|_| "BCryptOpenAlgorithmProvider failed".to_string())?;
        let alg = BCryptAlgGuard(alg_raw);

        let mut hash_raw = BCRYPT_HASH_HANDLE::default();
        BCryptCreateHash(alg.0, &mut hash_raw, None, None, 0)
            .ok()
            .map_err(|_| "BCryptCreateHash failed".to_string())?;
        let hash = BCryptHashGuard(hash_raw);

        let mut digest = [0u8; 32];
        if BCryptHashData(hash.0, data, 0).is_err()
            || BCryptFinishHash(hash.0, &mut digest, 0).is_err()
        {
            return Err("BCrypt SHA-256 failed".into());
        }

        let mut hex = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        Ok(hex)
    }
}

fn random_hex_16() -> Result<String, String> {
    let mut bytes = [0u8; 8];
    unsafe {
        BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG)
            .ok()
            .map_err(|_| "BCryptGenRandom failed".to_string())?;
    }
    let mut hex = String::with_capacity(16);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn updates_staging_dir(create: bool) -> Option<PathBuf> {
    let local_app = known_folder_local_appdata()?;
    let root = local_app.join("Gliss");
    if root.exists() && is_reparse_point(&root) {
        return None;
    }
    let updates = root.join("updates");
    if create {
        fs::create_dir_all(&updates).ok()?;
    }
    Some(updates)
}

fn known_folder_local_appdata() -> Option<PathBuf> {
    unsafe {
        let pwstr = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None).ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const c_void));
        s.filter(|p| !p.is_empty()).map(PathBuf::from)
    }
}

fn is_reparse_point(path: &Path) -> bool {
    let wide = to_wide(&path.to_string_lossy());
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
}

pub fn validate_pe_x64(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 64 * 1024 || &bytes[0..2] != b"MZ" {
        return Err("Downloaded file is not a valid Windows executable".into());
    }
    let e_lfanew = u32::from_le_bytes([bytes[0x3C], bytes[0x3D], bytes[0x3E], bytes[0x3F]]) as usize;
    let header_end = e_lfanew
        .checked_add(26)
        .ok_or_else(|| "Corrupt PE header offset".to_string())?;
    if header_end > bytes.len() || &bytes[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        return Err("Invalid PE signature".into());
    }
    let machine = u16::from_le_bytes([bytes[e_lfanew + 4], bytes[e_lfanew + 5]]);
    let opt_magic = u16::from_le_bytes([bytes[e_lfanew + 24], bytes[e_lfanew + 25]]);
    if machine != 0x8664 || opt_magic != 0x020B {
        return Err("Unexpected PE architecture (expected x64 PE32+)".into());
    }
    Ok(())
}

pub fn validate_download_url(url: &str) -> Result<(String, u16, String), String> {
    let (host, port, path) = parse_https_url(url)?;
    if !host.eq_ignore_ascii_case(ALLOWED_HOST) {
        return Err(format!("Blocked untrusted host: {host}"));
    }
    if port != 443 {
        return Err(format!("Blocked non-443 port: {port}"));
    }
    if !path.starts_with(ALLOWED_DOWNLOAD_PREFIX) {
        return Err("Blocked unexpected download path".into());
    }
    if path.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return Err("Invalid control character in URL".into());
    }
    Ok((host, port, path))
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
    if host.is_empty() || host.contains('@') || host.bytes().any(|b| b <= 0x20 || b == 0x7F) {
        return Err("Invalid host".into());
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

/// Strict zero-dependency Forgejo/Gitea `/releases/latest` JSON parser.
pub fn parse_release_json(json: &str) -> Option<ReleaseInfo> {
    let root = JsonParser::new(json).parse()?;
    let obj = root.as_object()?;
    if obj.iter().any(|(k, v)| k == "draft" && v.as_bool() == Some(true)) {
        return None;
    }
    if obj
        .iter()
        .any(|(k, v)| k == "prerelease" && v.as_bool() == Some(true))
    {
        return None;
    }

    let tag = get_str(obj, "tag_name")?.to_string();
    let body = get_str(obj, "body").unwrap_or("");
    let assets = obj
        .iter()
        .find(|(k, _)| k == "assets")
        .and_then(|(_, v)| v.as_array())?;

    let mut found: Option<(String, String)> = None;
    for asset in assets {
        let Some(aobj) = asset.as_object() else {
            continue;
        };
        if let Some(name) = get_str(aobj, "name")
            && name.eq_ignore_ascii_case("gliss-setup.exe")
            && let Some(url) = get_str(aobj, "browser_download_url")
        {
            found = Some((name.to_string(), url.to_string()));
            break;
        }
    }
    let (asset_name, download_url) = found?;
    let expected_sha256 = extract_sha256_for_asset(body, &asset_name);

    Some(ReleaseInfo {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        tag,
        download_url,
        asset_name,
        expected_sha256,
    })
}

/// Extracts the LAST matching `<64hex> [*][path/]<asset_name>` line from release notes so
/// commit/PR titles earlier in the markdown body cannot override the checksum section.
fn extract_sha256_for_asset(body: &str, asset_name: &str) -> Option<String> {
    let mut matched: Option<String> = None;
    for line in body.lines() {
        let trimmed = line.trim();
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        let Some(raw_file) = parts.next() else { continue };
        let file = raw_file
            .trim_start_matches('*')
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(raw_file);
        if hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && file.eq_ignore_ascii_case(asset_name)
        {
            matched = Some(hash.to_ascii_lowercase());
        }
    }
    matched
}

// ── Strict Zero-Dependency Recursive-Descent JSON Parser ───────────────────────────────────────

#[derive(Debug)]
enum JsonVal {
    Null,
    Bool(bool),
    Num,
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(Vec<(String, JsonVal)>),
}

impl JsonVal {
    fn as_bool(&self) -> Option<bool> {
        match self {
            JsonVal::Bool(b) => Some(*b),
            _ => None,
        }
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            JsonVal::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }
    fn as_array(&self) -> Option<&[JsonVal]> {
        match self {
            JsonVal::Arr(a) => Some(a.as_slice()),
            _ => None,
        }
    }
    fn as_object(&self) -> Option<&[(String, JsonVal)]> {
        match self {
            JsonVal::Obj(o) => Some(o.as_slice()),
            _ => None,
        }
    }
}

fn get_str<'a>(obj: &'a [(String, JsonVal)], key: &str) -> Option<&'a str> {
    obj.iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| v.as_str())
}

struct JsonParser<'a> {
    src: &'a str,
    pos: usize,
    depth: usize,
}

impl<'a> JsonParser<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0, depth: 0 }
    }

    fn parse(mut self) -> Option<JsonVal> {
        self.skip_ws();
        let val = self.parse_value()?;
        self.skip_ws();
        if self.pos == self.src.len() {
            Some(val)
        } else {
            None
        }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self) -> Option<JsonVal> {
        if self.depth > 32 {
            return None;
        }
        self.skip_ws();
        match self.peek()? {
            b'"' => self.parse_string().map(JsonVal::Str),
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b't' if self.rest().starts_with("true") => {
                self.pos += 4;
                Some(JsonVal::Bool(true))
            }
            b'f' if self.rest().starts_with("false") => {
                self.pos += 5;
                Some(JsonVal::Bool(false))
            }
            b'n' if self.rest().starts_with("null") => {
                self.pos += 4;
                Some(JsonVal::Null)
            }
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => None,
        }
    }

    fn parse_object(&mut self) -> Option<JsonVal> {
        self.pos += 1; // '{'
        self.depth += 1;
        let mut entries = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Some(JsonVal::Obj(entries));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return None;
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return None;
            }
            self.pos += 1;
            let val = self.parse_value()?;
            entries.push((key, val));
            self.skip_ws();
            match self.peek()? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Some(JsonVal::Obj(entries));
                }
                _ => return None,
            }
        }
    }

    fn parse_array(&mut self) -> Option<JsonVal> {
        self.pos += 1; // '['
        self.depth += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            self.depth -= 1;
            return Some(JsonVal::Arr(items));
        }
        loop {
            let val = self.parse_value()?;
            items.push(val);
            self.skip_ws();
            match self.peek()? {
                b',' => self.pos += 1,
                b']' => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Some(JsonVal::Arr(items));
                }
                _ => return None,
            }
        }
    }

    fn parse_number(&mut self) -> Option<JsonVal> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let mut has_digit = false;
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                has_digit = true;
                self.pos += 1;
            } else {
                break;
            }
        }
        if !has_digit {
            return None;
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if self.pos > start {
            Some(JsonVal::Num)
        } else {
            None
        }
    }

    fn parse_string(&mut self) -> Option<String> {
        if self.peek() != Some(b'"') {
            return None;
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.src.len() {
            let ch = self.rest().chars().next()?;
            self.pos += ch.len_utf8();
            match ch {
                '"' => return Some(out),
                '\\' => {
                    let esc = self.rest().chars().next()?;
                    self.pos += esc.len_utf8();
                    match esc {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{0008}'),
                        'f' => out.push('\u{000C}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let code = self.read_hex4()?;
                            if (0xD800..=0xDBFF).contains(&code)
                                && self.rest().starts_with("\\u")
                            {
                                self.pos += 2;
                                let low = self.read_hex4()?;
                                if (0xDC00..=0xDFFF).contains(&low) {
                                    let cp = 0x10000
                                        + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                    if let Some(c) = char::from_u32(cp) {
                                        out.push(c);
                                    }
                                }
                            } else if let Some(c) = char::from_u32(code as u32) {
                                out.push(c);
                            }
                        }
                        _ => return None,
                    }
                }
                c if (c as u32) < 0x20 => return None,
                c => out.push(c),
            }
        }
        None
    }

    fn read_hex4(&mut self) -> Option<u16> {
        let mut val: u16 = 0;
        for _ in 0..4 {
            let ch = self.rest().chars().next()?;
            let d = ch.to_digit(16)? as u16;
            self.pos += ch.len_utf8();
            val = (val << 4) | d;
        }
        Some(val)
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions_correctly() {
        assert!(is_newer_version("0.3.1", "v0.3.2"));
        assert!(is_newer_version("0.3.1", "v0.10.0"));
        assert!(is_newer_version("0.3.1", "1.0.0"));
        assert!(!is_newer_version("0.3.1", "v0.3.1"));
        assert!(!is_newer_version("0.3.1", "v0.2.9"));
    }

    #[test]
    fn validates_download_urls_strictly() {
        assert_eq!(
            validate_download_url(
                "https://git.vrsn.dev/variiuz/gliss/releases/download/v0.3.1/gliss-setup.exe"
            ),
            Ok((
                "git.vrsn.dev".into(),
                443,
                "/variiuz/gliss/releases/download/v0.3.1/gliss-setup.exe".into()
            ))
        );
        assert!(validate_download_url("http://git.vrsn.dev/variiuz/gliss/releases/download/v0.3.1/gliss-setup.exe").is_err());
        assert!(validate_download_url("https://git.vrsn.dev:8443/variiuz/gliss/releases/download/v0.3.1/gliss-setup.exe").is_err());
        assert!(validate_download_url("https://evil.example/variiuz/gliss/releases/download/v0.3.1/gliss-setup.exe").is_err());
        assert!(validate_download_url("https://git.vrsn.dev/other/repo/releases/download/v0.3.1/gliss-setup.exe").is_err());
    }

    #[test]
    fn parses_forgejo_release_json_reversed_keys_and_last_checksum() {
        let sample = r####"{
            "draft": false,
            "prerelease": false,
            "tag_name": "v0.4.0",
            "body": "PR title: ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff  gliss-setup.exe\n### SHA-256 Checksums\n```text\n0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  *dist/gliss-setup.exe\n```",
            "assets": [
                {"browser_download_url": "https://git.vrsn.dev/variiuz/gliss/releases/download/v0.4.0/gliss-setup.exe", "name": "gliss-setup.exe"},
                {"name": "gliss.exe", "browser_download_url": "https://git.vrsn.dev/variiuz/gliss/releases/download/v0.4.0/gliss.exe"}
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
    fn json_parser_never_panics_on_malformed_utf8_or_nulls() {
        // Multi-byte UTF-8 inside \u and invalid escapes must return None, never panic.
        assert!(parse_release_json("{\"tag_name\": \"\\u123é\"}").is_none());
        assert!(parse_release_json("{\"tag_name\": \"\\é\"}").is_none());
        // Null body must not steal subsequent JSON keys.
        let with_null = r#"{"tag_name":"v0.4.0","body":null,"assets":[{"name":"gliss-setup.exe","browser_download_url":"https://git.vrsn.dev/variiuz/gliss/releases/download/v0.4.0/gliss-setup.exe"}]}"#;
        let info = parse_release_json(with_null).expect("null body parses");
        assert!(info.expected_sha256.is_none());
    }

    #[test]
    fn validates_pe_x64_headers() {
        assert!(validate_pe_x64(b"MZshort").is_err());
        let mut fake = vec![0u8; 64 * 1024];
        fake[0] = b'M';
        fake[1] = b'Z';
        fake[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        fake[0x80..0x84].copy_from_slice(b"PE\0\0");
        fake[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
        fake[0x98..0x9A].copy_from_slice(&0x020Bu16.to_le_bytes());
        assert!(validate_pe_x64(&fake).is_ok());
        // Wrong architecture rejected
        fake[0x84..0x86].copy_from_slice(&0x014Cu16.to_le_bytes());
        assert!(validate_pe_x64(&fake).is_err());
    }

    #[test]
    fn computes_bcrypt_sha256() {
        assert_eq!(
            sha256_hex(b"hello").unwrap(),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }
}
