use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    CurrentSessionChangedEventArgs, GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus, MediaPropertiesChangedEventArgs,
    PlaybackInfoChangedEventArgs, SessionsChangedEventArgs, TimelinePropertiesChangedEventArgs,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_APP_MEDIA_EVENT: u32 = 0x8000 + 101;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerKind {
    Silent,
    TrackChanged,
    TrackRestarted,
    Played,
    Paused,
    ArtworkOnly,
    Preview,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccentColor {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl Default for AccentColor {
    fn default() -> Self {
        // Refined subtle cool-emerald glass accent fallback
        Self {
            r: 0.36,
            g: 0.80,
            b: 0.62,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DecodedArtwork {
    pub width: u32,
    pub height: u32,
    /// Premultiplied 32bpp BGRA pixels (`width * height * 4` bytes).
    pub bgra: Arc<Vec<u8>>,
    /// Softly blurred & boosted 24x24 premultiplied BGRA cover bleed for flowing into frosted glass.
    pub flow_dim: u32,
    pub flow_bgra: Arc<Vec<u8>>,
    pub accent: AccentColor,
    /// Simple content hash to avoid redundant GPU texture uploads.
    pub hash: u64,
}

#[derive(Debug, Clone)]
pub struct TimelineState {
    pub start_secs: f64,
    pub end_secs: f64,
    pub base_position_secs: f64,
    pub captured_at: Instant,
    pub is_playing: bool,
}

impl TimelineState {
    pub fn has_duration(&self) -> bool {
        self.end_secs > self.start_secs + 0.5 && self.end_secs.is_finite()
    }

    pub fn current_position(&self, now: Instant) -> f64 {
        if !self.has_duration() {
            return 0.0;
        }
        let elapsed = if self.is_playing {
            now.saturating_duration_since(self.captured_at).as_secs_f64()
        } else {
            0.0
        };
        (self.base_position_secs + elapsed).clamp(self.start_secs, self.end_secs)
    }

    pub fn progress(&self, now: Instant) -> f32 {
        if !self.has_duration() {
            return 0.0;
        }
        let span = (self.end_secs - self.start_secs).max(0.001);
        let pos = self.current_position(now) - self.start_secs;
        (pos / span).clamp(0.0, 1.0) as f32
    }

    pub fn remaining_secs(&self, now: Instant) -> f64 {
        if !self.has_duration() {
            return 0.0;
        }
        (self.end_secs - self.current_position(now)).max(0.0)
    }
}

#[derive(Debug, Clone)]
pub struct TrackSnapshot {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub source_app: String,
    pub is_playing: bool,
    pub timeline: TimelineState,
    pub artwork: Option<DecodedArtwork>,
}

impl TrackSnapshot {
    pub fn sample_preview() -> Self {
        Self {
            title: "Midnight City".to_string(),
            artist: "M83".to_string(),
            album: "Hurry Up, We're Dreaming".to_string(),
            source_app: "Spotify.exe".to_string(),
            is_playing: true,
            timeline: TimelineState {
                start_secs: 0.0,
                end_secs: 243.0,
                base_position_secs: 98.0,
                captured_at: Instant::now(),
                is_playing: true,
            },
            artwork: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MediaUpdate {
    pub trigger: TriggerKind,
    pub snapshot: TrackSnapshot,
}

#[derive(Debug)]
enum MediaCmd {
    RefreshSessions,
    PollProperties,
    PollPlayback,
    PollTimeline,
    SetSpotifyOnly(bool),
    ForcePreview,
    TogglePlayPause,
    SkipNext,
    SkipPrevious,
    Shutdown,
}

pub struct MediaController {
    cmd_tx: Sender<MediaCmd>,
    inbox: Arc<Mutex<Vec<MediaUpdate>>>,
}

impl MediaController {
    pub fn start(notify_hwnd: HWND, spotify_only: bool) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<MediaCmd>();
        let inbox: Arc<Mutex<Vec<MediaUpdate>>> = Arc::new(Mutex::new(Vec::new()));
        let inbox_bg = Arc::clone(&inbox);
        let tx_bg = cmd_tx.clone();
        let hwnd_raw = notify_hwnd.0 as isize;

        let _ = thread::Builder::new()
            .name("gliss-smtc".into())
            .spawn(move || {
                run_smtc_worker(hwnd_raw, spotify_only, tx_bg, cmd_rx, inbox_bg);
            });

        Self { cmd_tx, inbox }
    }

    pub fn drain_updates(&self) -> Vec<MediaUpdate> {
        let mut guard = self.inbox.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    }

    pub fn set_spotify_only(&self, spotify_only: bool) {
        let _ = self.cmd_tx.send(MediaCmd::SetSpotifyOnly(spotify_only));
    }

    pub fn request_preview(&self) {
        let _ = self.cmd_tx.send(MediaCmd::ForcePreview);
    }

    pub fn toggle_play_pause(&self) {
        let _ = self.cmd_tx.send(MediaCmd::TogglePlayPause);
    }

    pub fn skip_next(&self) {
        let _ = self.cmd_tx.send(MediaCmd::SkipNext);
    }

    pub fn skip_previous(&self) {
        let _ = self.cmd_tx.send(MediaCmd::SkipPrevious);
    }

    pub fn shutdown(&self) {
        let _ = self.cmd_tx.send(MediaCmd::Shutdown);
    }
}

struct ActiveSession {
    session: GlobalSystemMediaTransportControlsSession,
    app_id: String,
    props_token: i64,
    playback_token: i64,
    timeline_token: i64,
}

impl ActiveSession {
    fn detach(self) {
        let _ = self.session.RemoveMediaPropertiesChanged(self.props_token);
        let _ = self.session.RemovePlaybackInfoChanged(self.playback_token);
        let _ = self.session.RemoveTimelinePropertiesChanged(self.timeline_token);
    }
}

struct WorkerState {
    notify_hwnd: HWND,
    spotify_only: bool,
    inbox: Arc<Mutex<Vec<MediaUpdate>>>,
    wic: Option<IWICImagingFactory>,
    last_snapshot: Option<TrackSnapshot>,
    initialized: bool,
    pending_artwork_retry: Option<Instant>,
    artwork_retries_left: u8,
}

impl WorkerState {
    fn emit(&self, trigger: TriggerKind, snapshot: TrackSnapshot) {
        {
            let mut guard = self.inbox.lock().unwrap_or_else(|e| e.into_inner());
            guard.push(MediaUpdate { trigger, snapshot });
        }
        unsafe {
            let _ = PostMessageW(Some(self.notify_hwnd), WM_APP_MEDIA_EVENT, WPARAM(0), LPARAM(0));
        }
    }
}

fn run_smtc_worker(
    hwnd_raw: isize,
    spotify_only: bool,
    tx: Sender<MediaCmd>,
    rx: Receiver<MediaCmd>,
    inbox: Arc<Mutex<Vec<MediaUpdate>>>,
) {
    let ro_ok = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok();
    let wic: Option<IWICImagingFactory> =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok();

    let manager = match GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .and_then(|op| op.join())
    {
        Ok(m) => m,
        Err(_) => {
            if ro_ok {
                unsafe { RoUninitialize() };
            }
            return;
        }
    };

    // Subscribe to manager-level session list changes.
    let tx_sess = tx.clone();
    let _sess_token = manager.SessionsChanged(&TypedEventHandler::<
        GlobalSystemMediaTransportControlsSessionManager,
        SessionsChangedEventArgs,
    >::new(move |_, _| {
        let _ = tx_sess.send(MediaCmd::RefreshSessions);
        Ok(())
    }));

    let tx_curr = tx.clone();
    let _curr_token = manager.CurrentSessionChanged(&TypedEventHandler::<
        GlobalSystemMediaTransportControlsSessionManager,
        CurrentSessionChangedEventArgs,
    >::new(move |_, _| {
        let _ = tx_curr.send(MediaCmd::RefreshSessions);
        Ok(())
    }));

    let mut state = WorkerState {
        notify_hwnd: HWND(hwnd_raw as *mut _),
        spotify_only,
        inbox,
        wic,
        last_snapshot: None,
        initialized: false,
        pending_artwork_retry: None,
        artwork_retries_left: 0,
    };

    let mut active: Option<ActiveSession> = select_session(&manager, state.spotify_only, &tx);
    if let Some(ref act) = active {
        poll_session(&mut state, act, false, false);
    }
    state.initialized = true;

    let mut pending_prop_debounce: Option<Instant> = None;

    loop {
        let next_deadline = match (pending_prop_debounce, state.pending_artwork_retry) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        let cmd = match next_deadline {
            Some(deadline) => {
                let wait = deadline.saturating_duration_since(Instant::now());
                match rx.recv_timeout(wait) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            None => match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => break,
            },
        };

        if let Some(cmd) = cmd {
            match cmd {
                MediaCmd::Shutdown => break,
                MediaCmd::SetSpotifyOnly(flag) => {
                    if state.spotify_only != flag {
                        state.spotify_only = flag;
                        if let Some(old) = active.take() {
                            old.detach();
                        }
                        state.last_snapshot = None;
                        state.initialized = false;
                        active = select_session(&manager, state.spotify_only, &tx);
                        if let Some(ref act) = active {
                            poll_session(&mut state, act, false, false);
                        }
                        state.initialized = true;
                    }
                }
                MediaCmd::RefreshSessions => {
                    let prev_app = active.as_ref().map(|a| a.app_id.clone());
                    let new_cand = find_matching_session(&manager, state.spotify_only);
                    let new_app = new_cand
                        .as_ref()
                        .and_then(|s| s.SourceAppUserModelId().ok())
                        .map(|h| h.to_string());

                    if prev_app != new_app || (active.is_none() && new_cand.is_some()) {
                        if let Some(old) = active.take() {
                            old.detach();
                        }
                        active = new_cand.and_then(|s| attach_session(s, &tx));
                        if let Some(ref act) = active {
                            pending_prop_debounce = Some(Instant::now() + Duration::from_millis(80));
                            let _ = act;
                        }
                    }
                }
                MediaCmd::PollProperties => {
                    // Debounce rapid metadata bursts (~95ms) so Spotify finishes loading art + title together.
                    pending_prop_debounce = Some(Instant::now() + Duration::from_millis(95));
                }
                MediaCmd::PollPlayback => {
                    if let Some(ref act) = active {
                        poll_session(&mut state, act, false, false);
                    }
                }
                MediaCmd::PollTimeline => {
                    if let Some(ref act) = active {
                        poll_session(&mut state, act, true, false);
                    }
                }
                MediaCmd::ForcePreview => {
                    if active.is_none() {
                        active = select_session(&manager, state.spotify_only, &tx);
                    }
                    if let Some(ref act) = active {
                        poll_session(&mut state, act, false, true);
                    } else {
                        state.emit(TriggerKind::Preview, TrackSnapshot::sample_preview());
                    }
                }
                MediaCmd::TogglePlayPause => {
                    if let Some(ref act) = active {
                        let _ = act.session.TryTogglePlayPauseAsync();
                    }
                }
                MediaCmd::SkipNext => {
                    if let Some(ref act) = active {
                        let _ = act.session.TrySkipNextAsync();
                    }
                }
                MediaCmd::SkipPrevious => {
                    if let Some(ref act) = active {
                        let _ = act.session.TrySkipPreviousAsync();
                    }
                }
            }
        }

        let now = Instant::now();
        if let Some(deadline) = pending_prop_debounce
            && now >= deadline
        {
            pending_prop_debounce = None;
            if let Some(ref act) = active {
                poll_session(&mut state, act, false, false);
            }
        }

        if let Some(retry_at) = state.pending_artwork_retry
            && now >= retry_at
        {
            state.pending_artwork_retry = None;
            if let Some(ref act) = active {
                retry_artwork(&mut state, act);
            }
        }
    }

    if let Some(old) = active.take() {
        old.detach();
    }
    if ro_ok {
        unsafe { RoUninitialize() };
    }
}

fn is_spotify_app_id(app_id: &str) -> bool {
    app_id.to_ascii_lowercase().contains("spotify")
}

fn find_matching_session(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
    spotify_only: bool,
) -> Option<GlobalSystemMediaTransportControlsSession> {
    if !spotify_only {
        if let Ok(curr) = manager.GetCurrentSession() {
            return Some(curr);
        }
        if let Ok(list) = manager.GetSessions() {
            for i in 0..list.Size().unwrap_or(0) {
                if let Ok(s) = list.GetAt(i) {
                    return Some(s);
                }
            }
        }
        return None;
    }

    // Prefer current session if it is Spotify.
    if let Ok(curr) = manager.GetCurrentSession()
        && let Ok(id) = curr.SourceAppUserModelId()
        && is_spotify_app_id(&id.to_string())
    {
        return Some(curr);
    }

    if let Ok(list) = manager.GetSessions() {
        for i in 0..list.Size().unwrap_or(0) {
            if let Ok(s) = list.GetAt(i)
                && let Ok(id) = s.SourceAppUserModelId()
                && is_spotify_app_id(&id.to_string())
            {
                return Some(s);
            }
        }
    }

    None
}

fn select_session(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
    spotify_only: bool,
    tx: &Sender<MediaCmd>,
) -> Option<ActiveSession> {
    find_matching_session(manager, spotify_only).and_then(|s| attach_session(s, tx))
}

fn attach_session(
    session: GlobalSystemMediaTransportControlsSession,
    tx: &Sender<MediaCmd>,
) -> Option<ActiveSession> {
    let app_id = session
        .SourceAppUserModelId()
        .map(|s| s.to_string())
        .unwrap_or_default();

    let tx_p = tx.clone();
    let props_token = session
        .MediaPropertiesChanged(&TypedEventHandler::<
            GlobalSystemMediaTransportControlsSession,
            MediaPropertiesChangedEventArgs,
        >::new(move |_, _| {
            let _ = tx_p.send(MediaCmd::PollProperties);
            Ok(())
        }))
        .ok()?;

    let tx_pb = tx.clone();
    let playback_token = session
        .PlaybackInfoChanged(&TypedEventHandler::<
            GlobalSystemMediaTransportControlsSession,
            PlaybackInfoChangedEventArgs,
        >::new(move |_, _| {
            let _ = tx_pb.send(MediaCmd::PollPlayback);
            Ok(())
        }))
        .ok()?;

    let tx_tl = tx.clone();
    let timeline_token = session
        .TimelinePropertiesChanged(&TypedEventHandler::<
            GlobalSystemMediaTransportControlsSession,
            TimelinePropertiesChangedEventArgs,
        >::new(move |_, _| {
            let _ = tx_tl.send(MediaCmd::PollTimeline);
            Ok(())
        }))
        .ok()?;

    Some(ActiveSession {
        session,
        app_id,
        props_token,
        playback_token,
        timeline_token,
    })
}

fn poll_session(
    state: &mut WorkerState,
    active: &ActiveSession,
    timeline_only: bool,
    force_preview: bool,
) {
    let playback_status = active
        .session
        .GetPlaybackInfo()
        .and_then(|p| p.PlaybackStatus())
        .unwrap_or(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Closed);

    let is_playing =
        playback_status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
    let is_paused =
        playback_status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused;

    // Ignore Closed / Stopped / Changing transient states unless forcing preview.
    if !is_playing && !is_paused && !force_preview {
        return;
    }

    let timeline = read_timeline(&active.session, is_playing);

    // Fast path for timeline-only notifications: reuse existing metadata & artwork if we have it.
    if timeline_only
        && !force_preview
        && let Some(prev) = state.last_snapshot.clone()
    {
        let now = Instant::now();
        let prev_pos = prev.timeline.current_position(now);
        let new_pos = timeline.base_position_secs;
        let restarted = is_same_track_restart(prev_pos, new_pos, is_playing);

        let updated = TrackSnapshot {
            is_playing,
            timeline,
            ..prev
        };
        state.last_snapshot = Some(updated.clone());

        let trigger = if restarted && state.initialized {
            TriggerKind::TrackRestarted
        } else {
            TriggerKind::Silent
        };
        state.emit(trigger, updated);
        return;
    }

    let props = match active
        .session
        .TryGetMediaPropertiesAsync()
        .and_then(|op| op.join())
    {
        Ok(p) => p,
        Err(_) => {
            if force_preview {
                let fallback = state
                    .last_snapshot
                    .clone()
                    .unwrap_or_else(TrackSnapshot::sample_preview);
                state.emit(TriggerKind::Preview, fallback);
            }
            return;
        }
    };

    let title = props.Title().map(|s| s.to_string()).unwrap_or_default();
    let raw_artist = props.Artist().map(|s| s.to_string()).unwrap_or_default();
    let raw_album_artist = props.AlbumArtist().map(|s| s.to_string()).unwrap_or_default();
    let raw_subtitle = props.Subtitle().map(|s| s.to_string()).unwrap_or_default();
    let artist = normalize_artists(&raw_artist, &raw_album_artist, &raw_subtitle);
    let album = props.AlbumTitle().map(|s| s.to_string()).unwrap_or_default();

    if title.trim().is_empty() {
        if force_preview {
            let fallback = state
                .last_snapshot
                .clone()
                .unwrap_or_else(TrackSnapshot::sample_preview);
            state.emit(TriggerKind::Preview, fallback);
        }
        return;
    }

    let prev = state.last_snapshot.as_ref();
    let same_track = prev
        .map(|p| p.title == title && p.artist == artist && p.source_app == active.app_id)
        .unwrap_or(false);

    let artwork = if same_track
        && let Some(existing_art) = prev.and_then(|p| p.artwork.clone())
    {
        Some(existing_art)
    } else {
        let fetched = props
            .Thumbnail()
            .ok()
            .and_then(|thumb| decode_thumbnail(state.wic.as_ref(), &thumb));
        if fetched.is_none() {
            state.pending_artwork_retry = Some(Instant::now() + Duration::from_millis(220));
            state.artwork_retries_left = 2;
        } else {
            state.pending_artwork_retry = None;
            state.artwork_retries_left = 0;
        }
        fetched
    };

    let trigger = if force_preview {
        TriggerKind::Preview
    } else if !state.initialized {
        TriggerKind::Silent
    } else if !same_track {
        TriggerKind::TrackChanged
    } else if let Some(p) = prev {
        if p.is_playing != is_playing {
            if is_playing {
                TriggerKind::Played
            } else {
                TriggerKind::Paused
            }
        } else if is_same_track_restart(
            p.timeline.current_position(Instant::now()),
            timeline.base_position_secs,
            is_playing,
        ) {
            TriggerKind::TrackRestarted
        } else {
            TriggerKind::Silent
        }
    } else {
        TriggerKind::TrackChanged
    };

    let snapshot = TrackSnapshot {
        title,
        artist,
        album,
        source_app: active.app_id.clone(),
        is_playing,
        timeline,
        artwork,
    };

    state.last_snapshot = Some(snapshot.clone());
    state.emit(trigger, snapshot);
}

fn retry_artwork(state: &mut WorkerState, active: &ActiveSession) {
    let Some(mut snap) = state.last_snapshot.clone() else {
        return;
    };
    let fetched = active
        .session
        .TryGetMediaPropertiesAsync()
        .and_then(|op| op.join())
        .ok()
        .and_then(|p| p.Thumbnail().ok())
        .and_then(|thumb| decode_thumbnail(state.wic.as_ref(), &thumb));

    if let Some(art) = fetched {
        snap.artwork = Some(art);
        state.last_snapshot = Some(snap.clone());
        state.pending_artwork_retry = None;
        state.artwork_retries_left = 0;
        state.emit(TriggerKind::ArtworkOnly, snap);
    } else if state.artwork_retries_left > 1 {
        state.artwork_retries_left -= 1;
        state.pending_artwork_retry = Some(Instant::now() + Duration::from_millis(320));
    }
}

fn read_timeline(
    session: &GlobalSystemMediaTransportControlsSession,
    is_playing: bool,
) -> TimelineState {
    let now = Instant::now();
    let Ok(tl) = session.GetTimelineProperties() else {
        return TimelineState {
            start_secs: 0.0,
            end_secs: 0.0,
            base_position_secs: 0.0,
            captured_at: now,
            is_playing,
        };
    };

    let start_secs = tl.StartTime().map(|t| t.Duration as f64 / 10_000_000.0).unwrap_or(0.0);
    let end_secs = tl.EndTime().map(|t| t.Duration as f64 / 10_000_000.0).unwrap_or(0.0);
    let raw_pos = tl.Position().map(|t| t.Duration as f64 / 10_000_000.0).unwrap_or(0.0);
    let last_updated_100ns = tl.LastUpdatedTime().map(|d| d.UniversalTime).unwrap_or(0);

    let now_100ns = current_utc_100ns();
    let drift_secs = if is_playing && last_updated_100ns > 0 {
        let delta = (now_100ns - last_updated_100ns) as f64 / 10_000_000.0;
        if (-2.0..=3600.0).contains(&delta) {
            delta.max(0.0)
        } else {
            0.0
        }
    } else {
        0.0
    };

    let base_position_secs = if end_secs > start_secs {
        (raw_pos + drift_secs).clamp(start_secs, end_secs)
    } else {
        raw_pos.max(0.0)
    };

    TimelineState {
        start_secs,
        end_secs,
        base_position_secs,
        captured_at: now,
        is_playing,
    }
}

fn current_utc_100ns() -> i64 {
    unsafe {
        let ft: FILETIME = GetSystemTimeAsFileTime();
        ((ft.dwHighDateTime as u64) << 32 | (ft.dwLowDateTime as u64)) as i64
    }
}

/// Detects when the user hits "Previous / Go Back" mid-song, restarting the same track near 0:00.
pub fn is_same_track_restart(prev_pos_secs: f64, new_pos_secs: f64, is_playing: bool) -> bool {
    is_playing && prev_pos_secs >= 4.0 && new_pos_secs <= 1.8
}

/// Formats remaining time cleanly with a minus prefix (`-2:14`, `-1:04:08`).
pub fn normalize_artists(artist: &str, album_artist: &str, subtitle: &str) -> String {
    fn clean_list(raw: &str) -> String {
        let mut parts: Vec<String> = Vec::new();
        for seg in raw.split(';') {
            let trimmed = seg.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
        parts.join(", ")
    }

    let a = clean_list(artist);
    let aa = clean_list(album_artist);
    let sub = subtitle.trim();

    let mut base = if a.is_empty() {
        if !aa.is_empty() { aa } else { sub.to_string() }
    } else if !aa.is_empty()
        && aa.len() > a.len()
        && aa.to_ascii_lowercase().contains(&a.to_ascii_lowercase())
    {
        aa
    } else {
        a
    };

    if !sub.is_empty() {
        let sub_low = sub.to_ascii_lowercase();
        let base_low = base.to_ascii_lowercase();
        let looks_like_feat = sub_low.contains("feat")
            || sub_low.contains("ft.")
            || sub_low.starts_with("with ");
        if looks_like_feat && !base_low.contains(&sub_low) {
            if base.is_empty() {
                base = sub.to_string();
            } else {
                base = format!("{base} · {sub}");
            }
        }
    }

    base
}

pub fn format_time_remaining(remaining_secs: f64) -> String {
    let total = remaining_secs.ceil().max(0.0) as u64;
    let hours = total / 3600;
    let mins = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("-{}:{:02}:{:02}", hours, mins, secs)
    } else {
        format!("-{}:{:02}", mins, secs)
    }
}

/// Formats elapsed playback time cleanly (`1:14`, `1:04:08`).
pub fn format_time_elapsed(elapsed_secs: f64) -> String {
    let total = elapsed_secs.floor().max(0.0) as u64;
    let hours = total / 3600;
    let mins = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{}:{:02}:{:02}", hours, mins, secs)
    } else {
        format!("{}:{:02}", mins, secs)
    }
}

fn decode_thumbnail(
    wic: Option<&IWICImagingFactory>,
    thumb: &IRandomAccessStreamReference,
) -> Option<DecodedArtwork> {
    let wic = wic?;
    let stream = thumb.OpenReadAsync().ok()?.join().ok()?;
    let size = stream.Size().ok()? as usize;
    if size == 0 || size > 12 * 1024 * 1024 {
        return None;
    }

    let reader = DataReader::CreateDataReader(&stream).ok()?;
    let loaded = reader.LoadAsync(size as u32).ok()?.join().ok()? as usize;
    if loaded == 0 {
        return None;
    }

    let mut raw = vec![0u8; loaded];
    reader.ReadBytes(&mut raw).ok()?;
    let _ = reader.Close();

    let hash = fnv1a_64(&raw);

    unsafe {
        let wic_stream = wic.CreateStream().ok()?;
        wic_stream.InitializeFromMemory(&raw).ok()?;
        let decoder = wic
            .CreateDecoderFromStream(&wic_stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;

        let mut src_w = 0u32;
        let mut src_h = 0u32;
        frame.GetSize(&mut src_w, &mut src_h).ok()?;
        if src_w == 0 || src_h == 0 {
            return None;
        }

        // Crop-fit / scale cleanly to at most 192px while keeping crisp aspect ratio.
        const MAX_DIM: u32 = 192;
        let (dst_w, dst_h) = if src_w > MAX_DIM || src_h > MAX_DIM {
            if src_w >= src_h {
                (MAX_DIM, ((src_h as u64 * MAX_DIM as u64) / src_w as u64).max(1) as u32)
            } else {
                (((src_w as u64 * MAX_DIM as u64) / src_h as u64).max(1) as u32, MAX_DIM)
            }
        } else {
            (src_w, src_h)
        };

        let scaler = wic.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(&frame, dst_w, dst_h, WICBitmapInterpolationModeFant)
            .ok()?;

        let converter = wic.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;

        let stride = dst_w * 4;
        let mut bgra = vec![0u8; (stride * dst_h) as usize];
        converter
            .CopyPixels(std::ptr::null(), stride, &mut bgra)
            .ok()?;

        let accent = extract_accent_color(&bgra, dst_w, dst_h);
        let flow_dim = 24u32;
        let flow_bgra = build_soft_flow_texture(&bgra, dst_w, dst_h, flow_dim);
        Some(DecodedArtwork {
            width: dst_w,
            height: dst_h,
            bgra: Arc::new(bgra),
            flow_dim,
            flow_bgra: Arc::new(flow_bgra),
            accent,
            hash,
        })
    }
}

/// Extracts a tasteful, gently luminous dominant accent color from premultiplied BGRA album art.
pub fn extract_accent_color(bgra: &[u8], width: u32, height: u32) -> AccentColor {
    if width == 0 || height == 0 || bgra.len() < (width * height * 4) as usize {
        return AccentColor::default();
    }

    let step_x = (width / 24).max(1);
    let step_y = (height / 24).max(1);

    let mut sum_r = 0.0f64;
    let mut sum_g = 0.0f64;
    let mut sum_b = 0.0f64;
    let mut sum_w = 0.0f64;

    let mut y = 0;
    while y < height {
        let mut x = 0;
        while x < width {
            let idx = ((y * width + x) * 4) as usize;
            let a = bgra[idx + 3] as f64 / 255.0;
            if a > 0.5 {
                let b = (bgra[idx] as f64 / 255.0 / a).clamp(0.0, 1.0);
                let g = (bgra[idx + 1] as f64 / 255.0 / a).clamp(0.0, 1.0);
                let r = (bgra[idx + 2] as f64 / 255.0 / a).clamp(0.0, 1.0);

                let max_c = r.max(g).max(b);
                let min_c = r.min(g).min(b);
                let sat = if max_c > 1e-4 {
                    (max_c - min_c) / max_c
                } else {
                    0.0
                };
                let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;

                // Favor mid-bright vibrant pixels over pure black/white borders.
                if lum > 0.08 && lum < 0.92 {
                    let weight = (sat * sat * 2.5 + 0.08) * (1.0 - (lum - 0.52).abs());
                    sum_r += r * weight;
                    sum_g += g * weight;
                    sum_b += b * weight;
                    sum_w += weight;
                }
            }
            x += step_x;
        }
        y += step_y;
    }

    if sum_w < 0.05 {
        return AccentColor::default();
    }

    let mut r = (sum_r / sum_w) as f32;
    let mut g = (sum_g / sum_w) as f32;
    let mut b = (sum_b / sum_w) as f32;

    // Lift overly dark accents so the progress bar and subtle glass aura stay legible on dark obsidian.
    let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    if lum < 0.48 && lum > 1e-3 {
        let lift = (0.56 / lum).min(2.2);
        r = (r * lift).min(0.95);
        g = (g * lift).min(0.95);
        b = (b * lift).min(0.95);
    }

    // Soften towards white slightly for refined glass aesthetics.
    AccentColor {
        r: r * 0.85 + 0.15,
        g: g * 0.85 + 0.15,
        b: b * 0.85 + 0.15,
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Builds a silky, softly diffused small multi-color texture from the album artwork so its real
/// color palette organically flows & melts into the see-through frosted glass with zero per-frame blur cost.
fn build_soft_flow_texture(bgra: &[u8], src_w: u32, src_h: u32, dim: u32) -> Vec<u8> {
    let n = dim as usize;
    let mut grid = vec![[0.0f32; 3]; n * n];
    if src_w == 0 || src_h == 0 {
        return vec![0u8; n * n * 4];
    }

    // Area-average downsample into dim x dim RGB buffer.
    for dy in 0..n {
        let y0 = (dy * src_h as usize) / n;
        let y1 = (((dy + 1) * src_h as usize) / n).max(y0 + 1).min(src_h as usize);
        for dx in 0..n {
            let x0 = (dx * src_w as usize) / n;
            let x1 = (((dx + 1) * src_w as usize) / n).max(x0 + 1).min(src_w as usize);
            let mut r = 0.0f32;
            let mut g = 0.0f32;
            let mut b = 0.0f32;
            let mut cnt = 0.0f32;
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let idx = (sy * src_w as usize + sx) * 4;
                    b += bgra[idx] as f32 / 255.0;
                    g += bgra[idx + 1] as f32 / 255.0;
                    r += bgra[idx + 2] as f32 / 255.0;
                    cnt += 1.0;
                }
            }
            if cnt > 0.0 {
                grid[dy * n + dx] = [r / cnt, g / cnt, b / cnt];
            }
        }
    }

    // 3-pass separable box blur ≈ smooth Gaussian diffusion across the 24x24 field.
    let mut tmp = vec![[0.0f32; 3]; n * n];
    for _ in 0..3 {
        // Horizontal
        for y in 0..n {
            for x in 0..n {
                let mut acc = [0.0f32; 3];
                for k in -2i32..=2 {
                    let sx = (x as i32 + k).clamp(0, n as i32 - 1) as usize;
                    let c = grid[y * n + sx];
                    acc[0] += c[0];
                    acc[1] += c[1];
                    acc[2] += c[2];
                }
                tmp[y * n + x] = [acc[0] * 0.2, acc[1] * 0.2, acc[2] * 0.2];
            }
        }
        // Vertical
        for y in 0..n {
            for x in 0..n {
                let mut acc = [0.0f32; 3];
                for k in -2i32..=2 {
                    let sy = (y as i32 + k).clamp(0, n as i32 - 1) as usize;
                    let c = tmp[sy * n + x];
                    acc[0] += c[0];
                    acc[1] += c[1];
                    acc[2] += c[2];
                }
                grid[y * n + x] = [acc[0] * 0.2, acc[1] * 0.2, acc[2] * 0.2];
            }
        }
    }

    // Slightly boost saturation & lift dark regions so album colors shimmer gently through dark glass.
    let mut out = vec![0u8; n * n * 4];
    for (i, &[mut r, mut g, mut b]) in grid.iter().enumerate() {
        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        r = (lum + (r - lum) * 1.38).clamp(0.0, 1.0);
        g = (lum + (g - lum) * 1.38).clamp(0.0, 1.0);
        b = (lum + (b - lum) * 1.38).clamp(0.0, 1.0);
        out[i * 4] = (b * 255.0 + 0.5) as u8;
        out[i * 4 + 1] = (g * 255.0 + 0.5) as u8;
        out[i * 4 + 2] = (r * 255.0 + 0.5) as u8;
        out[i * 4 + 3] = 255;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_multi_artist_and_feature_credits() {
        assert_eq!(
            normalize_artists("The Weeknd; Playboi Carti; Madonna", "The Weeknd", ""),
            "The Weeknd, Playboi Carti, Madonna"
        );
        assert_eq!(
            normalize_artists("Metro Boomin", "Metro Boomin, Future, Kendrick Lamar", ""),
            "Metro Boomin, Future, Kendrick Lamar"
        );
        assert_eq!(
            normalize_artists("Daft Punk", "Daft Punk", "feat. Pharrell Williams"),
            "Daft Punk · feat. Pharrell Williams"
        );
        assert_eq!(
            normalize_artists("Travis Scott, SZA, Future", "Travis Scott", ""),
            "Travis Scott, SZA, Future"
        );
    }

    #[test]
    fn formats_time_remaining_cleanly() {
        assert_eq!(format_time_remaining(0.0), "-0:00");
        assert_eq!(format_time_remaining(4.2), "-0:05");
        assert_eq!(format_time_remaining(134.0), "-2:14");
        assert_eq!(format_time_remaining(3665.0), "-1:01:05");
    }

    #[test]
    fn timeline_extrapolates_playing_and_freezes_paused() {
        let t0 = Instant::now();
        let playing = TimelineState {
            start_secs: 0.0,
            end_secs: 180.0,
            base_position_secs: 60.0,
            captured_at: t0,
            is_playing: true,
        };
        let t1 = t0 + Duration::from_secs(30);
        assert!((playing.current_position(t1) - 90.0).abs() < 0.01);
        assert!((playing.progress(t1) - 0.5).abs() < 0.01);
        assert!((playing.remaining_secs(t1) - 90.0).abs() < 0.01);

        // Clamps cleanly at end_secs
        let t_late = t0 + Duration::from_secs(999);
        assert_eq!(playing.current_position(t_late), 180.0);
        assert_eq!(playing.remaining_secs(t_late), 0.0);

        let paused = TimelineState {
            is_playing: false,
            ..playing
        };
        assert_eq!(paused.current_position(t1), 60.0);
    }

    #[test]
    fn detects_same_track_restart_only_when_jumping_back() {
        assert!(is_same_track_restart(12.5, 0.2, true));
        assert!(!is_same_track_restart(2.0, 0.1, true)); // too early
        assert!(!is_same_track_restart(15.0, 10.0, true)); // mid-track seek
        assert!(!is_same_track_restart(15.0, 0.0, false)); // paused
    }

    #[test]
    fn extracts_vibrant_accent_and_handles_monochrome() {
        // Pure vivid teal BGRA 4x4
        let mut teal = Vec::new();
        for _ in 0..16 {
            teal.extend_from_slice(&[180, 210, 40, 255]); // B, G, R, A
        }
        let acc = extract_accent_color(&teal, 4, 4);
        assert!(acc.g > acc.r && acc.b > acc.r);

        // Pure black falls back cleanly to default accent
        let black = vec![0u8; 4 * 4 * 4];
        assert_eq!(extract_accent_color(&black, 4, 4), AccentColor::default());
    }
}
