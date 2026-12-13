use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
    WINHTTP_FLAG_SECURE, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2,
    WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_OPTION_SECURE_PROTOCOLS,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpAddRequestHeaders,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows_core::{PCWSTR, w};

pub const WM_APP_META_EVENT: u32 = 0x8000 + 104;

const DEEZER_HOST: &str = "api.deezer.com";
const DEEZER_PORT: u16 = 443;
const MAX_JSON_BYTES: usize = 256 * 1024;
const MAX_CACHE_ENTRIES: usize = 128;
const MAX_CONTRIBUTORS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TrackMetaKey {
    pub title: String,
    pub primary_artist: String,
    pub album: String,
}

#[derive(Debug, Clone)]
pub struct ArtistLookupRequest {
    pub key: TrackMetaKey,
    pub duration_secs: u32,
}

#[derive(Debug, Clone)]
pub struct EnrichedArtists {
    pub key: TrackMetaKey,
    pub artists_display: String,
}

struct SharedState {
    pending: Option<ArtistLookupRequest>,
    shutdown: bool,
}

pub struct MetadataEnricher {
    state: Arc<(Mutex<SharedState>, Condvar)>,
    result: Arc<Mutex<Option<EnrichedArtists>>>,
    worker: Option<JoinHandle<()>>,
}

impl MetadataEnricher {
    pub fn start(notify_hwnd: HWND) -> Self {
        let state = Arc::new((
            Mutex::new(SharedState {
                pending: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let result: Arc<Mutex<Option<EnrichedArtists>>> = Arc::new(Mutex::new(None));

        let st_bg = Arc::clone(&state);
        let res_bg = Arc::clone(&result);
        let hwnd_raw = notify_hwnd.0 as usize;

        let worker = thread::Builder::new()
            .name("gliss-meta".into())
            .spawn(move || {
                worker_loop(st_bg, res_bg, hwnd_raw);
            })
            .ok();

        Self {
            state,
            result,
            worker,
        }
    }

    /// Queues a background multi-artist lookup for the current track (latest-wins).
    pub fn request_artists(&self, title: &str, primary_artist: &str, album: &str, duration_secs: u32) {
        let title = title.trim();
        let primary_artist = primary_artist.trim();
        if title.is_empty() || primary_artist.is_empty() {
            return;
        }
        let req = ArtistLookupRequest {
            key: TrackMetaKey {
                title: title.to_string(),
                primary_artist: primary_artist.to_string(),
                album: album.trim().to_string(),
            },
            duration_secs,
        };
        let (lock, cvar) = &*self.state;
        if let Ok(mut guard) = lock.lock() {
            guard.pending = Some(req);
            cvar.notify_one();
        }
    }

    pub fn take_result(&self) -> Option<EnrichedArtists> {
        self.result
            .lock()
            .ok()
            .and_then(|mut guard| guard.take())
    }

    pub fn shutdown(&mut self) {
        let (lock, cvar) = &*self.state;
        if let Ok(mut guard) = lock.lock() {
            guard.shutdown = true;
            guard.pending = None;
            cvar.notify_all();
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for MetadataEnricher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker_loop(
    state: Arc<(Mutex<SharedState>, Condvar)>,
    result_slot: Arc<Mutex<Option<EnrichedArtists>>>,
    hwnd_raw: usize,
) {
    let mut cache: HashMap<TrackMetaKey, Option<String>> = HashMap::new();

    loop {
        let req = {
            let (lock, cvar) = &*state;
            let mut guard = match lock.lock() {
                Ok(g) => g,
                Err(e) => e.into_inner(),
            };
            while !guard.shutdown && guard.pending.is_none() {
                guard = match cvar.wait(guard) {
                    Ok(g) => g,
                    Err(e) => e.into_inner(),
                };
            }
            if guard.shutdown {
                break;
            }
            guard.pending.take()
        };

        let Some(req) = req else {
            continue;
        };

        let enriched = if let Some(cached) = cache.get(&req.key) {
            cached.clone()
        } else {
            let fetched = lookup_deezer_contributors(&req);
            if cache.len() >= MAX_CACHE_ENTRIES {
                cache.clear();
            }
            cache.insert(req.key.clone(), fetched.clone());
            fetched
        };

        // Skip notifying if user already skipped ahead to a newer track.
        let superseded = {
            let (lock, _) = &*state;
            lock.lock()
                .map(|g| g.shutdown || g.pending.is_some())
                .unwrap_or(true)
        };
        if superseded {
            continue;
        }

        if let Some(artists_display) = enriched {
            if let Ok(mut slot) = result_slot.lock() {
                *slot = Some(EnrichedArtists {
                    key: req.key,
                    artists_display,
                });
            }
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(hwnd_raw as *mut _)),
                    WM_APP_META_EVENT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

/// Strict RFC-3986 UTF-8 percent-encoding (safe for both HTTPS query params and `spotify:search:` URIs).
pub fn percent_encode_uri_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn lookup_deezer_contributors(req: &ArtistLookupRequest) -> Option<String> {
    let clean_title = strip_title_suffixes(&req.key.title);
    let primary = req.key.primary_artist.trim();
    if clean_title.is_empty() || primary.is_empty() {
        return None;
    }

    let query = format!("{primary} {clean_title}");
    let search_path = format!(
        "/search?q={}&limit=6",
        percent_encode_uri_component(&query)
    );
    let search_body = https_get_deezer_json(&search_path)?;
    let candidates = parse_deezer_search_candidates(&search_body);
    let best_id = pick_best_candidate(&candidates, req)?;

    let track_path = format!("/track/{best_id}");
    let track_body = https_get_deezer_json(&track_path)?;
    let contributors = parse_deezer_track_contributors(&track_body);
    format_enriched_artists(primary, &contributors)
}

#[derive(Debug, Clone)]
struct DeezerCandidate {
    id: u64,
    title: String,
    artist: String,
    album: String,
    duration: u32,
}

#[derive(Debug, Clone)]
struct DeezerContributor {
    name: String,
    is_main: bool,
}

fn pick_best_candidate(candidates: &[DeezerCandidate], req: &ArtistLookupRequest) -> Option<u64> {
    let want_title = normalize_match_key(&strip_title_suffixes(&req.key.title));
    let want_artist = normalize_match_key(&req.key.primary_artist);
    let want_album = normalize_match_key(&strip_title_suffixes(&req.key.album));
    if want_title.is_empty() || want_artist.is_empty() {
        return None;
    }

    let mut best: Option<(i32, u64)> = None;

    for cand in candidates {
        if cand.id == 0 {
            continue;
        }
        let cand_title = normalize_match_key(&strip_title_suffixes(&cand.title));
        let cand_artist = normalize_match_key(&cand.artist);
        if cand_title.is_empty() || cand_artist.is_empty() {
            continue;
        }

        // Strict title gate
        let title_score = if cand_title == want_title {
            60
        } else if cand_title.starts_with(&want_title) || want_title.starts_with(&cand_title) {
            let min_len = cand_title.len().min(want_title.len());
            let max_len = cand_title.len().max(want_title.len()).max(1);
            if min_len * 100 / max_len >= 65 {
                38
            } else {
                continue;
            }
        } else {
            continue;
        };

        // Strict primary artist gate
        let artist_score = if cand_artist == want_artist {
            60
        } else if cand_artist.contains(&want_artist) || want_artist.contains(&cand_artist) {
            35
        } else {
            continue;
        };

        // Duration sanity gate when SMTC provides duration
        let dur_score = if req.duration_secs >= 10 && cand.duration >= 10 {
            let diff = req.duration_secs.abs_diff(cand.duration);
            if diff <= 2 {
                30
            } else if diff <= 6 {
                18
            } else if diff <= 12 {
                5
            } else {
                continue;
            }
        } else {
            0
        };

        let album_score = if !want_album.is_empty() {
            let cand_album = normalize_match_key(&strip_title_suffixes(&cand.album));
            if cand_album == want_album {
                25
            } else if !cand_album.is_empty()
                && (cand_album.contains(&want_album) || want_album.contains(&cand_album))
            {
                12
            } else {
                0
            }
        } else {
            0
        };

        let total = title_score + artist_score + dur_score + album_score;
        if best.is_none_or(|(b_score, _)| total > b_score) {
            best = Some((total, cand.id));
        }
    }

    best.map(|(_, id)| id)
}

fn format_enriched_artists(primary_artist: &str, contributors: &[DeezerContributor]) -> Option<String> {
    if contributors.len() < 2 {
        return None;
    }

    let mut ordered: Vec<String> = Vec::with_capacity(MAX_CONTRIBUTORS);
    let mut push_unique = |raw: &str| {
        let name = raw.trim();
        if name.is_empty() || ordered.len() >= MAX_CONTRIBUTORS {
            return;
        }
        let norm = normalize_match_key(name);
        if norm.is_empty() {
            return;
        }
        if ordered
            .iter()
            .any(|existing| normalize_match_key(existing) == norm)
        {
            return;
        }
        ordered.push(name.to_string());
    };

    // Preserve the primary artist's casing from SMTC first.
    push_unique(primary_artist);
    for c in contributors.iter().filter(|c| c.is_main) {
        push_unique(&c.name);
    }
    for c in contributors.iter().filter(|c| !c.is_main) {
        push_unique(&c.name);
    }

    if ordered.len() < 2 {
        return None;
    }

    let joined = ordered.join(", ");
    if joined.eq_ignore_ascii_case(primary_artist.trim()) {
        None
    } else {
        Some(joined)
    }
}

fn strip_title_suffixes(s: &str) -> String {
    let mut out = s.trim().to_string();
    for (open, close) in [('(', ')'), ('[', ']')] {
        loop {
            let Some(start) = out.rfind(open) else {
                break;
            };
            let Some(end_rel) = out[start..].find(close) else {
                break;
            };
            let end = start + end_rel + close.len_utf8();
            let inner = out[start + open.len_utf8()..start + end_rel]
                .trim()
                .to_ascii_lowercase();
            let is_meta_tag = inner.starts_with("feat")
                || inner.starts_with("ft.")
                || inner.starts_with("ft ")
                || inner.starts_with("with ")
                || inner.contains("remaster")
                || inner.contains("radio edit")
                || inner.contains("explicit");
            if is_meta_tag && end == out.trim_end().len() {
                out = out[..start].trim().to_string();
            } else {
                break;
            }
        }
    }
    out
}

fn normalize_match_key(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_string()
}

struct WinHttpHandle(*mut c_void);

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn https_get_deezer_json(path: &str) -> Option<String> {
    if !path.starts_with('/') {
        return None;
    }

    unsafe {
        let ua = to_wide(&format!("Gliss/{}", env!("CARGO_PKG_VERSION")));
        let h_session = WinHttpHandle(WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ));
        if h_session.0.is_null() {
            return None;
        }

        let _ = WinHttpSetTimeouts(h_session.0, 2500, 3500, 4000, 5000);
        let protos: u32 =
            WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
        let _ = WinHttpSetOption(
            Some(h_session.0),
            WINHTTP_OPTION_SECURE_PROTOCOLS,
            Some(&protos.to_ne_bytes()),
        );

        let host_w = to_wide(DEEZER_HOST);
        let h_connect = WinHttpHandle(WinHttpConnect(
            h_session.0,
            PCWSTR(host_w.as_ptr()),
            DEEZER_PORT,
            0,
        ));
        if h_connect.0.is_null() {
            return None;
        }

        let path_w = to_wide(path);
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
            return None;
        }

        let no_redir: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        let _ = WinHttpSetOption(
            Some(h_request.0),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&no_redir.to_ne_bytes()),
        );

        let hdr = to_wide("Accept: application/json\r\n");
        let _ = WinHttpAddRequestHeaders(
            h_request.0,
            &hdr[..hdr.len() - 1],
            WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
        );

        if WinHttpSendRequest(h_request.0, None, None, 0, 0, 0).is_err()
            || WinHttpReceiveResponse(h_request.0, std::ptr::null_mut()).is_err()
        {
            return None;
        }

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        if WinHttpQueryHeaders(
            h_request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut c_void),
            &mut status_len,
            std::ptr::null_mut(),
        )
        .is_err()
            || status != 200
        {
            return None;
        }

        let mut body = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let mut avail: u32 = 0;
            if WinHttpQueryDataAvailable(h_request.0, &mut avail).is_err() {
                return None;
            }
            if avail == 0 {
                break;
            }
            let want = (avail as usize).min(chunk.len());
            let mut read: u32 = 0;
            if WinHttpReadData(
                h_request.0,
                chunk.as_mut_ptr() as *mut c_void,
                want as u32,
                &mut read,
            )
            .is_err()
            {
                return None;
            }
            if read == 0 {
                break;
            }
            if body.len().saturating_add(read as usize) > MAX_JSON_BYTES {
                return None;
            }
            body.extend_from_slice(&chunk[..read as usize]);
        }

        String::from_utf8(body).ok()
    }
}

// ---------------------------------------------------------------------------
// Minimal zero-dependency, panic-free JSON value parser for Deezer responses
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum JsonVal {
    Null,
    Bool,
    Num(f64),
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(Vec<(String, JsonVal)>),
}

impl JsonVal {
    fn get(&self, key: &str) -> Option<&JsonVal> {
        let JsonVal::Obj(entries) = self else {
            return None;
        };
        entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            JsonVal::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_u64(&self) -> Option<u64> {
        match self {
            JsonVal::Num(n) if n.is_finite() && *n >= 0.0 => Some(*n as u64),
            _ => None,
        }
    }

    fn as_arr(&self) -> Option<&[JsonVal]> {
        match self {
            JsonVal::Arr(a) => Some(a.as_slice()),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    b: &'a [u8],
    i: usize,
    depth: usize,
}

impl<'a> JsonParser<'a> {
    fn parse(input: &'a str) -> Option<JsonVal> {
        let mut p = Self {
            b: input.as_bytes(),
            i: 0,
            depth: 0,
        };
        let v = p.parse_val()?;
        p.skip_ws();
        if p.i == p.b.len() { Some(v) } else { None }
    }

    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\r' | b'\n') {
            self.i += 1;
        }
    }

    fn parse_val(&mut self) -> Option<JsonVal> {
        if self.depth > 32 {
            return None;
        }
        self.skip_ws();
        let ch = *self.b.get(self.i)?;
        match ch {
            b'"' => self.parse_str().map(JsonVal::Str),
            b'{' => self.parse_obj(),
            b'[' => self.parse_arr(),
            b't' => self.consume(b"true").then_some(JsonVal::Bool),
            b'f' => self.consume(b"false").then_some(JsonVal::Bool),
            b'n' => self.consume(b"null").then_some(JsonVal::Null),
            b'-' | b'0'..=b'9' => self.parse_num().map(JsonVal::Num),
            _ => None,
        }
    }

    fn consume(&mut self, lit: &[u8]) -> bool {
        if self.b[self.i..].starts_with(lit) {
            self.i += lit.len();
            true
        } else {
            false
        }
    }

    fn parse_obj(&mut self) -> Option<JsonVal> {
        self.i += 1; // '{'
        self.depth += 1;
        let mut entries = Vec::new();
        self.skip_ws();
        if self.b.get(self.i) == Some(&b'}') {
            self.i += 1;
            self.depth -= 1;
            return Some(JsonVal::Obj(entries));
        }
        loop {
            self.skip_ws();
            if self.b.get(self.i) != Some(&b'"') {
                return None;
            }
            let k = self.parse_str()?;
            self.skip_ws();
            if self.b.get(self.i) != Some(&b':') {
                return None;
            }
            self.i += 1;
            let v = self.parse_val()?;
            entries.push((k, v));
            self.skip_ws();
            match self.b.get(self.i)? {
                b',' => self.i += 1,
                b'}' => {
                    self.i += 1;
                    self.depth -= 1;
                    return Some(JsonVal::Obj(entries));
                }
                _ => return None,
            }
        }
    }

    fn parse_arr(&mut self) -> Option<JsonVal> {
        self.i += 1; // '['
        self.depth += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.b.get(self.i) == Some(&b']') {
            self.i += 1;
            self.depth -= 1;
            return Some(JsonVal::Arr(items));
        }
        loop {
            let v = self.parse_val()?;
            items.push(v);
            self.skip_ws();
            match self.b.get(self.i)? {
                b',' => self.i += 1,
                b']' => {
                    self.i += 1;
                    self.depth -= 1;
                    return Some(JsonVal::Arr(items));
                }
                _ => return None,
            }
        }
    }

    fn parse_num(&mut self) -> Option<f64> {
        let start = self.i;
        if self.b.get(self.i) == Some(&b'-') {
            self.i += 1;
        }
        while self.i < self.b.len()
            && matches!(
                self.b[self.i],
                b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'
            )
        {
            self.i += 1;
        }
        std::str::from_utf8(&self.b[start..self.i]).ok()?.parse::<f64>().ok()
    }

    fn parse_str(&mut self) -> Option<String> {
        self.i += 1; // '"'
        let mut out = String::new();
        while self.i < self.b.len() {
            let b = self.b[self.i];
            if b == b'"' {
                self.i += 1;
                return Some(out);
            }
            if b == b'\\' {
                self.i += 1;
                let esc = *self.b.get(self.i)?;
                self.i += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let u1 = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&u1) {
                            if self.b.get(self.i) == Some(&b'\\')
                                && self.b.get(self.i + 1) == Some(&b'u')
                            {
                                self.i += 2;
                                let u2 = self.parse_hex4()?;
                                if (0xDC00..=0xDFFF).contains(&u2) {
                                    let cp = 0x10000
                                        + (((u1 as u32 - 0xD800) << 10) | (u2 as u32 - 0xDC00));
                                    if let Some(c) = char::from_u32(cp) {
                                        out.push(c);
                                    }
                                }
                            }
                        } else if let Some(c) = char::from_u32(u1 as u32) {
                            out.push(c);
                        }
                    }
                    _ => return None,
                }
            } else if b < 0x20 {
                return None;
            } else {
                let rest = std::str::from_utf8(&self.b[self.i..]).ok()?;
                let ch = rest.chars().next()?;
                out.push(ch);
                self.i += ch.len_utf8();
            }
        }
        None
    }

    fn parse_hex4(&mut self) -> Option<u16> {
        let slice = self.b.get(self.i..self.i + 4)?;
        let s = std::str::from_utf8(slice).ok()?;
        let v = u16::from_str_radix(s, 16).ok()?;
        self.i += 4;
        Some(v)
    }
}

fn parse_deezer_search_candidates(json: &str) -> Vec<DeezerCandidate> {
    let Some(root) = JsonParser::parse(json) else {
        return Vec::new();
    };
    let Some(items) = root.get("data").and_then(JsonVal::as_arr) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let id = item.get("id").and_then(JsonVal::as_u64).unwrap_or(0);
        let title = item
            .get("title")
            .and_then(JsonVal::as_str)
            .unwrap_or("")
            .to_string();
        let duration = item
            .get("duration")
            .and_then(JsonVal::as_u64)
            .unwrap_or(0)
            .min(u32::MAX as u64) as u32;
        let artist = item
            .get("artist")
            .and_then(|a| a.get("name"))
            .and_then(JsonVal::as_str)
            .unwrap_or("")
            .to_string();
        let album = item
            .get("album")
            .and_then(|a| a.get("title"))
            .and_then(JsonVal::as_str)
            .unwrap_or("")
            .to_string();
        if id != 0 && !title.is_empty() && !artist.is_empty() {
            out.push(DeezerCandidate {
                id,
                title,
                artist,
                album,
                duration,
            });
        }
    }
    out
}

fn parse_deezer_track_contributors(json: &str) -> Vec<DeezerContributor> {
    let Some(root) = JsonParser::parse(json) else {
        return Vec::new();
    };
    let Some(items) = root.get("contributors").and_then(JsonVal::as_arr) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(name) = item.get("name").and_then(JsonVal::as_str) else {
            continue;
        };
        let is_main = item
            .get("role")
            .and_then(JsonVal::as_str)
            .map(|r| r.eq_ignore_ascii_case("main"))
            .unwrap_or(false);
        out.push(DeezerContributor {
            name: name.trim().to_string(),
            is_main,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_encodes_spaces_symbols_and_utf8() {
        assert_eq!(
            percent_encode_uri_component("Exit 2.0 Lil Lano & Co?"),
            "Exit%202.0%20Lil%20Lano%20%26%20Co%3F"
        );
        assert_eq!(percent_encode_uri_component("Über"), "%C3%9Cber");
    }

    #[test]
    fn matches_and_formats_deezer_multi_artists() {
        let search_json = r#"{
            "data": [
                {"id": 999, "title": "piu piu", "duration": 3753, "artist": {"name": "Wrong Artist"}, "album": {"title": "Wrong"}},
                {"id": 1753994767, "title": "piu piu", "duration": 184, "artist": {"name": "Lulu"}, "album": {"title": "piu piu"}}
            ]
        }"#;
        let cands = parse_deezer_search_candidates(search_json);
        let req = ArtistLookupRequest {
            key: TrackMetaKey {
                title: "piu piu".into(),
                primary_artist: "lulu".into(),
                album: "piu piu".into(),
            },
            duration_secs: 185,
        };
        assert_eq!(pick_best_candidate(&cands, &req), Some(1753994767));

        let track_json = r#"{
            "id": 1753994767,
            "contributors": [
                {"name": "Lulu", "role": "Main"},
                {"name": "beastboy  ", "role": "Featured"}
            ]
        }"#;
        let contribs = parse_deezer_track_contributors(track_json);
        assert_eq!(
            format_enriched_artists("lulu", &contribs).as_deref(),
            Some("lulu, beastboy")
        );
    }

    #[test]
    fn rejects_mismatched_duration_or_single_artist() {
        let cands = vec![DeezerCandidate {
            id: 42,
            title: "Lennon 2".into(),
            artist: "DAT ADAM".into(),
            album: "HYDRA 3D".into(),
            duration: 90,
        }];
        let req = ArtistLookupRequest {
            key: TrackMetaKey {
                title: "Lennon 2".into(),
                primary_artist: "DAT ADAM".into(),
                album: "HYDRA 3D".into(),
            },
            duration_secs: 257,
        };
        assert_eq!(pick_best_candidate(&cands, &req), None);

        let single = vec![DeezerContributor {
            name: "DAT ADAM".into(),
            is_main: true,
        }];
        assert_eq!(format_enriched_artists("DAT ADAM", &single), None);
    }
}
