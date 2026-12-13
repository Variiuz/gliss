use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_BRUSH_PROPERTIES1, D2D1_BITMAP_PROPERTIES1,
    D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_CAP_STYLE_ROUND,
    D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED, D2D1_COLOR_SPACE_SRGB,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_LAYER_OPTIONS1_NONE,
    D2D1_LAYER_PARAMETERS1, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES1,
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_TRIMMING_GRANULARITY_NONE,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
    IDWriteTypography,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows_core::{PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::compositor::LayoutMetrics;
use crate::media::{
    AccentColor, DecodedArtwork, TrackSnapshot, format_time_elapsed, format_time_remaining,
};
use crate::theme::{FlyinLayout, Theme};
use crate::volume::VolumeSnapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlButton {
    Prev,
    PlayPause,
    Next,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayHit {
    Prev,
    PlayPause,
    Next,
    OpenTrack,
    ProgressBar,
}

impl OverlayHit {
    pub fn as_control_button(self) -> Option<ControlButton> {
        match self {
            Self::Prev => Some(ControlButton::Prev),
            Self::PlayPause => Some(ControlButton::PlayPause),
            Self::Next => Some(ControlButton::Next),
            Self::OpenTrack | Self::ProgressBar => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TimelineRender {
    pub progress: f32,
    pub glide_glow: f32,
    pub hovered: bool,
}

/// Smoothly animates progress bar jumps (track skip, restart to 0:00, wheel/click seek)
/// with a cubic ease-out glide and subtle leading-edge pulse.
#[derive(Debug, Clone)]
pub struct TimelineAnim {
    display: f32,
    glide_from: f32,
    glide_started: Option<Instant>,
    glide_duration: Duration,
    initialized: bool,
}

impl Default for TimelineAnim {
    fn default() -> Self {
        Self::new()
    }
}

impl TimelineAnim {
    pub fn new() -> Self {
        Self {
            display: 0.0,
            glide_from: 0.0,
            glide_started: None,
            glide_duration: Duration::from_millis(320),
            initialized: false,
        }
    }

    pub fn snap(&mut self, target: f32) {
        let clamped = target.clamp(0.0, 1.0);
        self.display = clamped;
        self.glide_from = clamped;
        self.glide_started = None;
        self.initialized = true;
    }

    pub fn start_glide(&mut self, target: f32, animations: bool, now: Instant) {
        let target = target.clamp(0.0, 1.0);
        if !animations || !self.initialized {
            self.snap(target);
            return;
        }
        let dist = (target - self.display).abs();
        if dist < 0.006 {
            self.snap(target);
            return;
        }
        self.glide_from = self.display;
        self.glide_started = Some(now);
        // Scale glide time naturally with travel distance: 260ms short seek -> ~500ms full rewind.
        let ms = (260.0 + dist * 240.0).round() as u64;
        self.glide_duration = Duration::from_millis(ms);
    }

    pub fn is_gliding(&self) -> bool {
        self.glide_started.is_some()
    }

    pub fn sample(&mut self, target: f32, animations: bool, now: Instant) -> (f32, f32) {
        let target = target.clamp(0.0, 1.0);
        if !animations || !self.initialized {
            self.snap(target);
            return (target, 0.0);
        }

        if let Some(started) = self.glide_started {
            let dur = self.glide_duration.as_secs_f32().max(0.001);
            let t = (now.saturating_duration_since(started).as_secs_f32() / dur).clamp(0.0, 1.0);
            let ease = 1.0 - (1.0 - t).powi(3);
            let pos = (self.glide_from + (target - self.glide_from) * ease).clamp(0.0, 1.0);
            self.display = pos;
            if t >= 1.0 {
                self.glide_started = None;
                self.display = target;
                return (target, 0.0);
            }
            let glow = (1.0 - t) * (1.0 - t);
            return (pos, glow);
        }

        let delta = target - self.display;
        if delta.abs() > 0.024 {
            self.start_glide(target, true, now);
            return (self.display, 1.0);
        }

        if delta.abs() < 0.0005 {
            self.display = target;
        } else {
            self.display = (self.display + delta * 0.35).clamp(0.0, 1.0);
        }
        (self.display, 0.0)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct OverlayHitRects {
    pub buttons: ButtonRects,
    pub art_rect: D2D_RECT_F,
    pub text_rect: D2D_RECT_F,
    pub progress_hit_rect: D2D_RECT_F,
    pub progress_bar_x: (f32, f32),
}

impl OverlayHitRects {
    pub fn for_layout(
        m: LayoutMetrics,
        theme: &Theme,
        interactive: bool,
        show_time_remaining: bool,
    ) -> Self {
        let buttons = ButtonRects::for_metrics(m, theme.layout);
        match theme.layout {
            FlyinLayout::Standard => {
                let art_sz = theme.art_size.min(m.pill_h_dp - 16.0);
                let art_y = (m.pill_h_dp - art_sz) * 0.5;
                let art_rect = D2D_RECT_F {
                    left: 10.0,
                    top: art_y,
                    right: 10.0 + art_sz,
                    bottom: art_y + art_sz,
                };
                let text_left = art_rect.right + 12.0;
                let text_right = if interactive {
                    buttons.prev.left - 10.0
                } else {
                    m.pill_w_dp - 42.0
                };
                let bar_y = m.pill_h_dp - 15.0;
                let bar_left = text_left;
                let bar_right = if show_time_remaining {
                    (text_right - 36.0 - 6.0).max(bar_left + 30.0)
                } else {
                    text_right
                };
                Self {
                    buttons,
                    art_rect,
                    text_rect: D2D_RECT_F {
                        left: text_left,
                        top: 6.0,
                        right: text_right,
                        bottom: (bar_y - 9.0).max(26.0),
                    },
                    progress_hit_rect: D2D_RECT_F {
                        left: bar_left - 4.0,
                        top: bar_y - 9.0,
                        right: bar_right + 4.0,
                        bottom: m.pill_h_dp,
                    },
                    progress_bar_x: (bar_left, bar_right),
                }
            }
            FlyinLayout::Notch => {
                let art_sz = theme.art_size.min(m.pill_h_dp - 14.0);
                let art_y = (m.pill_h_dp - art_sz) * 0.5 - 1.0;
                let art_rect = D2D_RECT_F {
                    left: 14.0,
                    top: art_y,
                    right: 14.0 + art_sz,
                    bottom: art_y + art_sz,
                };
                let text_left = art_rect.right + 11.0;
                let text_right = if interactive {
                    buttons.prev.left - 8.0
                } else {
                    m.pill_w_dp - 42.0
                };
                let bar_y = m.pill_h_dp - 11.5;
                let bar_left = text_left;
                let bar_right = if show_time_remaining {
                    (text_right - 36.0 - 6.0).max(bar_left + 30.0)
                } else {
                    text_right
                };
                Self {
                    buttons,
                    art_rect,
                    text_rect: D2D_RECT_F {
                        left: text_left,
                        top: 4.0,
                        right: text_right,
                        bottom: (bar_y - 8.0).max(24.0),
                    },
                    progress_hit_rect: D2D_RECT_F {
                        left: bar_left - 4.0,
                        top: bar_y - 8.0,
                        right: bar_right + 4.0,
                        bottom: m.pill_h_dp,
                    },
                    progress_bar_x: (bar_left, bar_right),
                }
            }
            FlyinLayout::CompactBar => {
                let art_sz = theme.art_size.min(m.pill_h_dp - 12.0);
                let art_y = (m.pill_h_dp - art_sz) * 0.5;
                let art_rect = D2D_RECT_F {
                    left: 8.0,
                    top: art_y,
                    right: 8.0 + art_sz,
                    bottom: art_y + art_sz,
                };
                let text_left = art_rect.right + 10.0;
                let right_slot_left = if interactive {
                    buttons.prev.left - 8.0
                } else {
                    m.pill_w_dp - 36.0
                };
                let right_badge_w = if show_time_remaining { 38.0 } else { 0.0 };
                let text_right = (right_slot_left - right_badge_w - 4.0).max(text_left + 40.0);
                let inset = (theme.corner_radius * 0.92).min(24.0);
                let bar_left = inset;
                let bar_right = m.pill_w_dp - inset;
                Self {
                    buttons,
                    art_rect,
                    text_rect: D2D_RECT_F {
                        left: text_left,
                        top: 2.0,
                        right: text_right,
                        bottom: m.pill_h_dp - 11.0,
                    },
                    progress_hit_rect: D2D_RECT_F {
                        left: bar_left,
                        top: m.pill_h_dp - 11.0,
                        right: bar_right,
                        bottom: m.pill_h_dp,
                    },
                    progress_bar_x: (bar_left, bar_right),
                }
            }
            FlyinLayout::AlbumCard => {
                let art_sz = theme.art_size.min(m.pill_h_dp - 20.0);
                let art_y = (m.pill_h_dp - art_sz) * 0.5;
                let art_rect = D2D_RECT_F {
                    left: 12.0,
                    top: art_y,
                    right: 12.0 + art_sz,
                    bottom: art_y + art_sz,
                };
                let text_left = art_rect.right + 14.0;
                let text_right = if interactive {
                    buttons.prev.left - 10.0
                } else {
                    m.pill_w_dp - 50.0
                };
                let full_right = m.pill_w_dp - 16.0;
                let bar_y = m.pill_h_dp - 18.0;
                let elapsed_w = if show_time_remaining { 32.0 } else { 0.0 };
                let rem_w = if show_time_remaining { 36.0 } else { 0.0 };
                let bar_left = if elapsed_w > 0.0 {
                    text_left + elapsed_w + 5.0
                } else {
                    text_left
                };
                let bar_right = if rem_w > 0.0 {
                    (full_right - rem_w - 6.0).max(bar_left + 30.0)
                } else {
                    full_right
                };
                Self {
                    buttons,
                    art_rect,
                    text_rect: D2D_RECT_F {
                        left: text_left,
                        top: 10.0,
                        right: text_right,
                        bottom: (bar_y - 11.0).max(48.0),
                    },
                    progress_hit_rect: D2D_RECT_F {
                        left: bar_left - 4.0,
                        top: bar_y - 10.0,
                        right: bar_right + 4.0,
                        bottom: m.pill_h_dp,
                    },
                    progress_bar_x: (bar_left, bar_right),
                }
            }
        }
    }

    pub fn hit_test(
        &self,
        x_dp: f32,
        y_dp: f32,
        has_timeline: bool,
        has_volume_override: bool,
    ) -> Option<OverlayHit> {
        if let Some(btn) = self.buttons.hit_test(x_dp, y_dp) {
            return Some(match btn {
                ControlButton::Prev => OverlayHit::Prev,
                ControlButton::PlayPause => OverlayHit::PlayPause,
                ControlButton::Next => OverlayHit::Next,
            });
        }
        if has_timeline && !has_volume_override && contains(self.progress_hit_rect, x_dp, y_dp) {
            return Some(OverlayHit::ProgressBar);
        }
        if contains(self.art_rect, x_dp, y_dp) || contains(self.text_rect, x_dp, y_dp) {
            return Some(OverlayHit::OpenTrack);
        }
        None
    }

    pub fn progress_fraction_at(&self, x_dp: f32) -> f32 {
        let span = (self.progress_bar_x.1 - self.progress_bar_x.0).max(1.0);
        ((x_dp - self.progress_bar_x.0) / span).clamp(0.0, 1.0)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ButtonRects {
    pub prev: D2D_RECT_F,
    pub play_pause: D2D_RECT_F,
    pub next: D2D_RECT_F,
}

impl ButtonRects {
    pub fn for_metrics(m: LayoutMetrics, layout: FlyinLayout) -> Self {
        let btn_size = if m.pill_h_dp < 50.0 { 22.0f32 } else { 26.0f32 };
        let gap = 3.0f32;
        let right_margin = 12.0f32;
        let shift_y = if layout == FlyinLayout::AlbumCard {
            -11.0
        } else {
            0.0
        };
        let cy = m.pill_h_dp * 0.5 + shift_y;
        let top = cy - btn_size * 0.5;
        let next_left = m.pill_w_dp - right_margin - btn_size;
        let play_left = next_left - gap - btn_size;
        let prev_left = play_left - gap - btn_size;
        Self {
            prev: D2D_RECT_F {
                left: prev_left,
                top,
                right: prev_left + btn_size,
                bottom: top + btn_size,
            },
            play_pause: D2D_RECT_F {
                left: play_left,
                top,
                right: play_left + btn_size,
                bottom: top + btn_size,
            },
            next: D2D_RECT_F {
                left: next_left,
                top,
                right: next_left + btn_size,
                bottom: top + btn_size,
            },
        }
    }

    pub fn hit_test(&self, x_dp: f32, y_dp: f32) -> Option<ControlButton> {
        if contains(self.prev, x_dp, y_dp) {
            Some(ControlButton::Prev)
        } else if contains(self.play_pause, x_dp, y_dp) {
            Some(ControlButton::PlayPause)
        } else if contains(self.next, x_dp, y_dp) {
            Some(ControlButton::Next)
        } else {
            None
        }
    }
}

fn contains(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

pub struct PillRenderer {
    d2d_factory: ID2D1Factory1,
    dwrite: IDWriteFactory,
    title_fmt: IDWriteTextFormat,
    title_lg_fmt: IDWriteTextFormat,
    title_sm_fmt: IDWriteTextFormat,
    artist_fmt: IDWriteTextFormat,
    album_fmt: IDWriteTextFormat,
    time_fmt: IDWriteTextFormat,
    time_lead_fmt: IDWriteTextFormat,
    tabular_typo: IDWriteTypography,
    round_stroke: ID2D1StrokeStyle,

    cached_art_hash: u64,
    cached_art_bitmap: Option<ID2D1Bitmap1>,
    cached_flow_bitmap: Option<ID2D1Bitmap1>,
}

impl PillRenderer {
    pub fn new(d2d_factory: ID2D1Factory1) -> Result<Self> {
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };

        let title_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Display"),
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            13.5,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let title_lg_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Display"),
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            15.2,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let title_sm_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Display"),
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            12.4,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let artist_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Text"),
            DWRITE_FONT_WEIGHT_NORMAL,
            11.4,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let album_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Text"),
            DWRITE_FONT_WEIGHT_NORMAL,
            10.5,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let time_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Text"),
            DWRITE_FONT_WEIGHT_NORMAL,
            10.2,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        )?;
        let time_lead_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Text"),
            DWRITE_FONT_WEIGHT_NORMAL,
            10.2,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;

        let tabular_typo = unsafe {
            let t = dwrite.CreateTypography()?;
            t.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;
            t
        };

        let round_stroke: ID2D1StrokeStyle = unsafe {
            d2d_factory
                .CreateStrokeStyle(
                    &D2D1_STROKE_STYLE_PROPERTIES1 {
                        startCap: D2D1_CAP_STYLE_ROUND,
                        endCap: D2D1_CAP_STYLE_ROUND,
                        ..Default::default()
                    },
                    None,
                )?
                .into()
        };

        Ok(Self {
            d2d_factory,
            dwrite,
            title_fmt,
            title_lg_fmt,
            title_sm_fmt,
            artist_fmt,
            album_fmt,
            time_fmt,
            time_lead_fmt,
            tabular_typo,
            round_stroke,
            cached_art_hash: 0,
            cached_art_bitmap: None,
            cached_flow_bitmap: None,
        })
    }

    pub fn invalidate_gpu_cache(&mut self) {
        self.cached_art_hash = 0;
        self.cached_art_bitmap = None;
        self.cached_flow_bitmap = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        dc: &ID2D1DeviceContext,
        m: LayoutMetrics,
        has_live_backdrop: bool,
        track: &TrackSnapshot,
        theme: &Theme,
        volume: Option<VolumeSnapshot>,
        show_time_remaining: bool,
        interactive: bool,
        hovered_hit: Option<OverlayHit>,
        pressed_hit: Option<OverlayHit>,
        timeline_render: TimelineRender,
        anim_secs: f32,
        stay_secs: f32,
        now: Instant,
    ) -> Result<()> {
        let hovered_btn = hovered_hit.and_then(OverlayHit::as_control_button);
        let pressed_btn = pressed_hit.and_then(OverlayHit::as_control_button);
        let track_hovered = interactive && hovered_hit == Some(OverlayHit::OpenTrack);
        let album_accent = track
            .artwork
            .as_ref()
            .map(|a| a.accent)
            .unwrap_or_default();
        let accent = theme.resolve_accent(album_accent);
        let corner_r = theme.corner_radius.min(m.pill_h_dp * 0.5);

        unsafe {
            dc.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            // When dock_top is true (Dynamic Notch), extend top edge above y=0 so top corners are flat.
            let shape_top = if theme.dock_top { -corner_r } else { 0.0 };
            let full_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.0,
                    top: shape_top,
                    right: m.pill_w_dp,
                    bottom: m.pill_h_dp,
                },
                radiusX: corner_r,
                radiusY: corner_r,
            };

            // 1. Translucent theme glass base tint.
            let base_alpha = if has_live_backdrop {
                theme.tint_alpha
            } else {
                0.92
            };
            let base_brush = dc.CreateSolidColorBrush(&theme.tint_color(base_alpha), None)?;
            dc.FillRoundedRectangle(&full_rr, &base_brush);

            // 2. Real multi-color album art flowing into the glass (or subtle radial aura).
            self.ensure_artwork_bitmaps(dc, track.artwork.as_ref())?;
            self.draw_glass_bleed(dc, m, full_rr, track, theme, accent)?;

            // 3. Curved crystal glass top sheen.
            self.draw_glass_sheen(dc, m, full_rr, theme)?;

            // 4. Layout-specific content rendering!
            match theme.layout {
                FlyinLayout::Standard => self.render_standard_layout(
                    dc,
                    m,
                    track,
                    theme,
                    accent,
                    volume,
                    show_time_remaining,
                    interactive,
                    track_hovered,
                    hovered_btn,
                    pressed_btn,
                    timeline_render,
                    anim_secs,
                    stay_secs,
                    now,
                )?,
                FlyinLayout::Notch => self.render_notch_layout(
                    dc,
                    m,
                    track,
                    theme,
                    accent,
                    volume,
                    show_time_remaining,
                    interactive,
                    track_hovered,
                    hovered_btn,
                    pressed_btn,
                    timeline_render,
                    anim_secs,
                    stay_secs,
                    now,
                )?,
                FlyinLayout::CompactBar => self.render_compact_bar_layout(
                    dc,
                    m,
                    track,
                    theme,
                    accent,
                    volume,
                    show_time_remaining,
                    interactive,
                    track_hovered,
                    hovered_btn,
                    pressed_btn,
                    timeline_render,
                    anim_secs,
                    stay_secs,
                    now,
                )?,
                FlyinLayout::AlbumCard => self.render_album_card_layout(
                    dc,
                    m,
                    track,
                    theme,
                    accent,
                    volume,
                    show_time_remaining,
                    interactive,
                    track_hovered,
                    hovered_btn,
                    pressed_btn,
                    timeline_render,
                    anim_secs,
                    stay_secs,
                    now,
                )?,
            }

            // 5. Crisp 1 physical-pixel top-lit specular glass inner border.
            self.draw_glass_rim(dc, m, corner_r, theme)?;
        }

        Ok(())
    }

    /// Sleek frosted-glass standalone Volume OSD pill (shown when adjusting volume while idle).
    pub fn render_volume_only(
        &mut self,
        dc: &ID2D1DeviceContext,
        m: LayoutMetrics,
        has_live_backdrop: bool,
        volume: VolumeSnapshot,
        theme: &Theme,
    ) -> Result<()> {
        let corner_r = theme.corner_radius.min(m.pill_h_dp * 0.5);
        let vol_accent = if volume.muted {
            AccentColor { r: 0.96, g: 0.42, b: 0.46 }
        } else {
            theme.resolve_accent(AccentColor { r: 0.14, g: 0.84, b: 0.52 })
        };

        unsafe {
            dc.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            let shape_top = if theme.dock_top { -corner_r } else { 0.0 };
            let full_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.0,
                    top: shape_top,
                    right: m.pill_w_dp,
                    bottom: m.pill_h_dp,
                },
                radiusX: corner_r,
                radiusY: corner_r,
            };

            let base_alpha = if has_live_backdrop {
                theme.tint_alpha
            } else {
                0.92
            };
            let base_brush = dc.CreateSolidColorBrush(&theme.tint_color(base_alpha), None)?;
            dc.FillRoundedRectangle(&full_rr, &base_brush);

            // Subtle ambient radial glow behind the speaker badge, shifting smoothly with volume / mute.
            let aura_alpha = if volume.muted {
                0.24
            } else {
                (0.14 + volume.level * 0.16).min(0.32)
            };
            let aura_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: vol_accent.r,
                        g: vol_accent.g,
                        b: vol_accent.b,
                        a: aura_alpha,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: D2D1_COLOR_F {
                        r: vol_accent.r,
                        g: vol_accent.g,
                        b: vol_accent.b,
                        a: 0.0,
                    },
                },
            ];
            let aura_col = dc.CreateGradientStopCollection(
                &aura_stops,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_BUFFER_PRECISION_8BPC_UNORM,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
            )?;
            let aura_brush = dc.CreateRadialGradientBrush(
                &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                    center: Vector2::new(26.0, m.pill_h_dp * 0.5),
                    gradientOriginOffset: Vector2::new(0.0, 0.0),
                    radiusX: m.pill_w_dp * 0.56,
                    radiusY: m.pill_h_dp * 1.3,
                },
                None,
                &aura_col,
            )?;
            dc.FillRoundedRectangle(&full_rr, &aura_brush);

            self.draw_glass_sheen(dc, m, full_rr, theme)?;

            // Speaker badge + luminous volume bar + crisp tabular % readout.
            let cy = m.pill_h_dp * 0.5;
            let badge_sz = if m.pill_h_dp <= 42.0 { 26.0 } else { 30.0 };
            let badge_left = if theme.dock_top { 13.0 } else { 10.0 };
            let badge_r = if m.pill_h_dp <= 44.0 || theme.layout == FlyinLayout::Notch {
                badge_sz * 0.5
            } else {
                10.0
            };
            let badge_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: badge_left,
                    top: cy - badge_sz * 0.5,
                    right: badge_left + badge_sz,
                    bottom: cy + badge_sz * 0.5,
                },
                radiusX: badge_r,
                radiusY: badge_r,
            };
            let badge_bg = dc.CreateSolidColorBrush(
                &if volume.muted {
                    D2D1_COLOR_F { r: 0.96, g: 0.36, b: 0.42, a: 0.22 }
                } else if theme.is_light {
                    D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.08 }
                } else {
                    D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.11 }
                },
                None,
            )?;
            dc.FillRoundedRectangle(&badge_rr, &badge_bg);

            self.draw_speaker_glyph(
                dc,
                badge_left + badge_sz * 0.5,
                cy,
                if m.pill_h_dp <= 42.0 { 0.92 } else { 1.02 },
                volume,
                theme,
            )?;

            let label = if volume.muted {
                "Muted".to_string()
            } else {
                format!("{}%", volume.percent())
            };
            let label_w = if volume.muted { 42.0 } else { 36.0 };
            let right_pad = if theme.dock_top { 15.0 } else { 13.0 };
            let label_right = m.pill_w_dp - right_pad;
            let bar_left = badge_left + badge_sz + 11.0;
            let bar_right = (label_right - label_w - 8.0).max(bar_left + 44.0);
            let bar_h = if m.pill_h_dp <= 42.0 { 4.2 } else { 5.0 };

            self.draw_volume_bar(dc, bar_left, bar_right, cy, bar_h, volume, theme, vol_accent, true)?;

            let text_brush = dc.CreateSolidColorBrush(
                &if volume.muted {
                    muted_text_color(theme)
                } else {
                    theme.primary_color(0.95)
                },
                None,
            )?;
            self.draw_trimmed_text(
                dc,
                &label,
                &self.time_fmt,
                D2D_RECT_F {
                    left: bar_right + 4.0,
                    top: cy - 8.5,
                    right: label_right,
                    bottom: cy + 8.5,
                },
                &text_brush,
                true,
                theme.text_shadow_alpha * 0.75,
            )?;

            self.draw_glass_rim(dc, m, corner_r, theme)?;
        }

        Ok(())
    }

    unsafe fn draw_glass_sheen(
        &self,
        dc: &ID2D1DeviceContext,
        m: LayoutMetrics,
        full_rr: D2D1_ROUNDED_RECT,
        theme: &Theme,
    ) -> Result<()> {
        if theme.sheen_alpha <= 0.005 {
            return Ok(());
        }
        let sheen_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: theme.sheen_alpha,
                },
            },
            D2D1_GRADIENT_STOP {
                position: 0.42,
                color: D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: theme.sheen_alpha * 0.20,
                },
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.0,
                },
            },
        ];
        unsafe {
            let sheen_col = dc.CreateGradientStopCollection(
                &sheen_stops,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_BUFFER_PRECISION_8BPC_UNORM,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
            )?;
            let sheen_brush = dc.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2::new(0.0, 0.0),
                    endPoint: Vector2::new(0.0, m.pill_h_dp),
                },
                None,
                &sheen_col,
            )?;
            dc.FillRoundedRectangle(&full_rr, &sheen_brush);
        }
        Ok(())
    }

    unsafe fn draw_glass_rim(
        &self,
        dc: &ID2D1DeviceContext,
        m: LayoutMetrics,
        corner_r: f32,
        theme: &Theme,
    ) -> Result<()> {
        let px = 1.0 / m.scale;
        let rim_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: theme.rim_top_alpha,
                },
            },
            D2D1_GRADIENT_STOP {
                position: 0.48,
                color: D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: (theme.rim_top_alpha + theme.rim_bottom_alpha) * 0.38,
                },
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: theme.rim_bottom_alpha,
                },
            },
        ];
        unsafe {
            let rim_col = dc.CreateGradientStopCollection(
                &rim_stops,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_BUFFER_PRECISION_8BPC_UNORM,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
            )?;
            let rim_brush = dc.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2::new(0.0, 0.0),
                    endPoint: Vector2::new(0.0, m.pill_h_dp),
                },
                None,
                &rim_col,
            )?;
            let rim_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: px * 0.5,
                    top: if theme.dock_top {
                        -corner_r
                    } else {
                        px * 0.5
                    },
                    right: m.pill_w_dp - px * 0.5,
                    bottom: m.pill_h_dp - px * 0.5,
                },
                radiusX: (corner_r - px * 0.5).max(0.0),
                radiusY: (corner_r - px * 0.5).max(0.0),
            };
            dc.DrawRoundedRectangle(&rim_rr, &rim_brush, px, None);
        }
        Ok(())
    }

    unsafe fn draw_glass_bleed(
        &self,
        dc: &ID2D1DeviceContext,
        m: LayoutMetrics,
        full_rr: D2D1_ROUNDED_RECT,
        track: &TrackSnapshot,
        theme: &Theme,
        accent: AccentColor,
    ) -> Result<()> {
        if theme.album_flow
            && theme.album_flow_opacity > 0.01
            && let Some(ref flow_bmp) = self.cached_flow_bitmap
        {
            let flow_dim = track
                .artwork
                .as_ref()
                .map(|a| a.flow_dim.max(1))
                .unwrap_or(24) as f32;
            let flow_brush = unsafe {
                dc.CreateBitmapBrush(
                    flow_bmp,
                    Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                        extendModeX: D2D1_EXTEND_MODE_CLAMP,
                        extendModeY: D2D1_EXTEND_MODE_CLAMP,
                        interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                    }),
                    None,
                )?
            };
            let flow_w = m.pill_w_dp * 0.68;
            let flow_h = m.pill_h_dp * 1.50;
            unsafe {
                flow_brush.SetTransform(&Matrix3x2 {
                    M11: flow_w / flow_dim,
                    M12: 0.0,
                    M21: 0.0,
                    M22: flow_h / flow_dim,
                    M31: -14.0,
                    M32: -(flow_h - m.pill_h_dp) * 0.5,
                });
            }

            let op = theme.album_flow_opacity;
            let mask_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: op },
                },
                D2D1_GRADIENT_STOP {
                    position: 0.44,
                    color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: op * 0.44 },
                },
                D2D1_GRADIENT_STOP {
                    position: 0.80,
                    color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: op * 0.08 },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.0 },
                },
            ];
            let mask_col = unsafe {
                dc.CreateGradientStopCollection(
                    &mask_stops,
                    D2D1_COLOR_SPACE_SRGB,
                    D2D1_COLOR_SPACE_SRGB,
                    D2D1_BUFFER_PRECISION_8BPC_UNORM,
                    D2D1_EXTEND_MODE_CLAMP,
                    D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
                )?
            };
            let mask_brush = unsafe {
                dc.CreateRadialGradientBrush(
                    &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                        center: Vector2::new(12.0 + theme.art_size * 0.5, m.pill_h_dp * 0.5),
                        gradientOriginOffset: Vector2::new(-8.0, 0.0),
                        radiusX: m.pill_w_dp * 0.60,
                        radiusY: m.pill_h_dp * 1.18,
                    },
                    None,
                    &mask_col,
                )?
            };

            let _layer = LayerGuard::push(
                dc,
                D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: m.pill_w_dp,
                    bottom: m.pill_h_dp,
                },
                mask_brush.into(),
            );
            unsafe {
                dc.FillRoundedRectangle(&full_rr, &flow_brush);
            }
        } else if theme.album_aura_opacity > 0.01 {
            let aura_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: accent.r,
                        g: accent.g,
                        b: accent.b,
                        a: theme.album_aura_opacity,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: D2D1_COLOR_F {
                        r: accent.r,
                        g: accent.g,
                        b: accent.b,
                        a: 0.0,
                    },
                },
            ];
            unsafe {
                let aura_col = dc.CreateGradientStopCollection(
                    &aura_stops,
                    D2D1_COLOR_SPACE_SRGB,
                    D2D1_COLOR_SPACE_SRGB,
                    D2D1_BUFFER_PRECISION_8BPC_UNORM,
                    D2D1_EXTEND_MODE_CLAMP,
                    D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
                )?;
                let aura_brush = dc.CreateRadialGradientBrush(
                    &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                        center: Vector2::new(46.0, m.pill_h_dp * 0.5),
                        gradientOriginOffset: Vector2::new(0.0, 0.0),
                        radiusX: m.pill_w_dp * 0.45,
                        radiusY: m.pill_h_dp * 1.25,
                    },
                    None,
                    &aura_col,
                )?;
                dc.FillRoundedRectangle(&full_rr, &aura_brush);
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn render_standard_layout(
        &mut self,
        dc: &ID2D1DeviceContext,
        m: LayoutMetrics,
        track: &TrackSnapshot,
        theme: &Theme,
        accent: AccentColor,
        volume: Option<VolumeSnapshot>,
        show_time_remaining: bool,
        interactive: bool,
        track_hovered: bool,
        hovered_btn: Option<ControlButton>,
        pressed_btn: Option<ControlButton>,
        timeline_render: TimelineRender,
        anim_secs: f32,
        stay_secs: f32,
        now: Instant,
    ) -> Result<()> {
        let art_sz = theme.art_size.min(m.pill_h_dp - 16.0);
        let art_y = (m.pill_h_dp - art_sz) * 0.5;
        let art_rect = D2D_RECT_F {
            left: 10.0,
            top: art_y,
            right: 10.0 + art_sz,
            bottom: art_y + art_sz,
        };
        let art_r = theme.art_radius.min(art_sz * 0.5);
        self.draw_album_art(
            dc,
            art_rect,
            track.artwork.as_ref(),
            accent,
            art_r,
            m.scale,
            track_hovered,
        )?;

        let text_left = art_rect.right + 12.0;
        let text_right = if interactive {
            ButtonRects::for_metrics(m, theme.layout).prev.left - 10.0
        } else {
            m.pill_w_dp - 42.0
        };

        let has_timeline = track.timeline.has_duration();
        let has_bottom = has_timeline || volume.is_some();
        let title_top = if has_bottom {
            (m.pill_h_dp * 0.145).max(8.0)
        } else {
            m.pill_h_dp * 0.22
        };
        let artist_top = title_top + 18.0;

        unsafe {
            let title_brush = dc.CreateSolidColorBrush(&theme.primary_color(0.98), None)?;
            self.draw_scrolling_text(
                dc,
                &track.title,
                &self.title_fmt,
                D2D_RECT_F {
                    left: text_left,
                    top: title_top,
                    right: text_right,
                    bottom: title_top + 19.0,
                },
                &title_brush,
                theme.text_shadow_alpha,
                anim_secs,
                stay_secs,
            )?;

            let artist_line = artist_label(track);
            let artist_brush = dc.CreateSolidColorBrush(&theme.secondary_color(0.94), None)?;
            self.draw_scrolling_text(
                dc,
                &artist_line,
                &self.artist_fmt,
                D2D_RECT_F {
                    left: text_left,
                    top: artist_top,
                    right: text_right,
                    bottom: artist_top + 16.0,
                },
                &artist_brush,
                theme.text_shadow_alpha * 0.8,
                anim_secs,
                stay_secs,
            )?;
        }

        if let Some(vol) = volume {
            self.draw_volume_row(
                dc,
                text_left,
                text_right,
                m.pill_h_dp - 15.0,
                3.6,
                vol,
                theme,
                accent,
            )?;
        } else if has_timeline {
            self.draw_progress_row(
                dc,
                text_left,
                text_right,
                m.pill_h_dp - 15.0,
                2.2,
                track,
                theme,
                accent,
                false,
                show_time_remaining,
                timeline_render,
                now,
            )?;
        }

        let muted = volume.map(|v| v.muted).unwrap_or(false);
        if interactive {
            self.draw_interactive_controls(
                dc,
                ButtonRects::for_metrics(m, theme.layout),
                track.is_playing,
                theme,
                hovered_btn,
                pressed_btn,
            )?;
        } else {
            self.draw_status_indicator(
                dc,
                m.pill_w_dp - 22.0,
                m.pill_h_dp * 0.5,
                3,
                track.is_playing && !muted,
                accent,
                theme,
                anim_secs,
                1.0,
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn render_notch_layout(
        &mut self,
        dc: &ID2D1DeviceContext,
        m: LayoutMetrics,
        track: &TrackSnapshot,
        theme: &Theme,
        accent: AccentColor,
        volume: Option<VolumeSnapshot>,
        show_time_remaining: bool,
        interactive: bool,
        track_hovered: bool,
        hovered_btn: Option<ControlButton>,
        pressed_btn: Option<ControlButton>,
        timeline_render: TimelineRender,
        anim_secs: f32,
        stay_secs: f32,
        now: Instant,
    ) -> Result<()> {
        let art_sz = theme.art_size.min(m.pill_h_dp - 14.0);
        let art_y = (m.pill_h_dp - art_sz) * 0.5 - 1.0;
        let art_rect = D2D_RECT_F {
            left: 14.0,
            top: art_y,
            right: 14.0 + art_sz,
            bottom: art_y + art_sz,
        };
        let art_r = theme.art_radius.min(art_sz * 0.5);
        self.draw_album_art(
            dc,
            art_rect,
            track.artwork.as_ref(),
            accent,
            art_r,
            m.scale,
            track_hovered,
        )?;

        let text_left = art_rect.right + 11.0;
        let text_right = if interactive {
            ButtonRects::for_metrics(m, theme.layout).prev.left - 8.0
        } else {
            m.pill_w_dp - 42.0
        };

        let has_timeline = track.timeline.has_duration();
        let has_bottom = has_timeline || volume.is_some();
        let title_top = if has_bottom { 7.0 } else { 11.0 };
        let artist_top = title_top + 16.5;

        unsafe {
            let title_brush = dc.CreateSolidColorBrush(&theme.primary_color(0.98), None)?;
            self.draw_scrolling_text(
                dc,
                &track.title,
                &self.title_sm_fmt,
                D2D_RECT_F {
                    left: text_left,
                    top: title_top,
                    right: text_right,
                    bottom: title_top + 17.5,
                },
                &title_brush,
                theme.text_shadow_alpha,
                anim_secs,
                stay_secs,
            )?;

            let artist_line = artist_label(track);
            let artist_brush = dc.CreateSolidColorBrush(&theme.secondary_color(0.92), None)?;
            self.draw_scrolling_text(
                dc,
                &artist_line,
                &self.album_fmt,
                D2D_RECT_F {
                    left: text_left,
                    top: artist_top,
                    right: text_right,
                    bottom: artist_top + 14.5,
                },
                &artist_brush,
                theme.text_shadow_alpha * 0.7,
                anim_secs,
                stay_secs,
            )?;
        }

        if let Some(vol) = volume {
            self.draw_volume_row(
                dc,
                text_left,
                text_right,
                m.pill_h_dp - 11.5,
                3.2,
                vol,
                theme,
                accent,
            )?;
        } else if has_timeline {
            self.draw_progress_row(
                dc,
                text_left,
                text_right,
                m.pill_h_dp - 11.5,
                2.0,
                track,
                theme,
                accent,
                false,
                show_time_remaining,
                timeline_render,
                now,
            )?;
        }

        let muted = volume.map(|v| v.muted).unwrap_or(false);
        if interactive {
            self.draw_interactive_controls(
                dc,
                ButtonRects::for_metrics(m, theme.layout),
                track.is_playing,
                theme,
                hovered_btn,
                pressed_btn,
            )?;
        } else {
            self.draw_status_indicator(
                dc,
                m.pill_w_dp - 23.0,
                m.pill_h_dp * 0.5 - 1.0,
                3,
                track.is_playing && !muted,
                accent,
                theme,
                anim_secs,
                0.88,
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn render_compact_bar_layout(
        &mut self,
        dc: &ID2D1DeviceContext,
        m: LayoutMetrics,
        track: &TrackSnapshot,
        theme: &Theme,
        accent: AccentColor,
        volume: Option<VolumeSnapshot>,
        show_time_remaining: bool,
        interactive: bool,
        track_hovered: bool,
        hovered_btn: Option<ControlButton>,
        pressed_btn: Option<ControlButton>,
        timeline_render: TimelineRender,
        anim_secs: f32,
        stay_secs: f32,
        now: Instant,
    ) -> Result<()> {
        let art_sz = theme.art_size.min(m.pill_h_dp - 12.0);
        let art_y = (m.pill_h_dp - art_sz) * 0.5;
        let art_rect = D2D_RECT_F {
            left: 8.0,
            top: art_y,
            right: 8.0 + art_sz,
            bottom: art_y + art_sz,
        };
        let art_r = theme.art_radius.min(art_sz * 0.5);
        self.draw_album_art(
            dc,
            art_rect,
            track.artwork.as_ref(),
            accent,
            art_r,
            m.scale,
            track_hovered,
        )?;

        let text_left = art_rect.right + 10.0;
        let has_tl = track.timeline.has_duration();
        let right_slot_left = if interactive {
            ButtonRects::for_metrics(m, theme.layout).prev.left - 8.0
        } else {
            m.pill_w_dp - 36.0
        };
        let right_badge_w = if volume.is_some() {
            54.0
        } else if has_tl && show_time_remaining {
            38.0
        } else {
            0.0
        };
        let text_right = (right_slot_left - right_badge_w - 4.0).max(text_left + 40.0);

        let combined = if track.artist.is_empty() {
            track.title.clone()
        } else if !track.is_playing {
            format!("{} · {} (Paused)", track.title, track.artist)
        } else {
            format!("{} · {}", track.title, track.artist)
        };

        unsafe {
            let title_brush = dc.CreateSolidColorBrush(&theme.primary_color(0.98), None)?;
            self.draw_scrolling_text(
                dc,
                &combined,
                &self.title_sm_fmt,
                D2D_RECT_F {
                    left: text_left,
                    top: 0.0,
                    right: text_right,
                    bottom: m.pill_h_dp - 2.0,
                },
                &title_brush,
                theme.text_shadow_alpha,
                anim_secs,
                stay_secs,
            )?;

            if let Some(vol) = volume {
                let cy = m.pill_h_dp * 0.5 - 1.0;
                self.draw_speaker_glyph(dc, text_right + 10.0, cy, 0.72, vol, theme)?;
                let vol_txt = if vol.muted {
                    "Mute".to_string()
                } else {
                    format!("{}%", vol.percent())
                };
                let tb = dc.CreateSolidColorBrush(
                    &if vol.muted {
                        muted_text_color(theme)
                    } else {
                        theme.primary_color(0.94)
                    },
                    None,
                )?;
                self.draw_trimmed_text(
                    dc,
                    &vol_txt,
                    &self.time_fmt,
                    D2D_RECT_F {
                        left: text_right + 18.0,
                        top: 0.0,
                        right: right_slot_left,
                        bottom: m.pill_h_dp - 2.0,
                    },
                    &tb,
                    true,
                    theme.text_shadow_alpha * 0.7,
                )?;

                // Bottom-edge hairline morphs cleanly into a live glowing volume meter!
                let inset = (theme.corner_radius * 0.92).min(24.0);
                let bl = inset;
                let br = m.pill_w_dp - inset;
                let by = m.pill_h_dp - 3.0;
                let bh = 2.6f32;
                let vol_accent = if vol.muted {
                    AccentColor { r: 0.96, g: 0.42, b: 0.46 }
                } else {
                    accent
                };
                self.draw_volume_bar(dc, bl, br, by, bh, vol, theme, vol_accent, false)?;
            } else {
                if has_tl && show_time_remaining {
                    let display_rem = if timeline_render.glide_glow > 0.02 {
                        track.timeline.duration_secs() * (1.0 - timeline_render.progress as f64)
                    } else {
                        track.timeline.remaining_secs(now)
                    };
                    let rem = format_time_remaining(display_rem);
                    let time_brush = dc.CreateSolidColorBrush(&theme.secondary_color(0.92), None)?;
                    self.draw_trimmed_text(
                        dc,
                        &rem,
                        &self.time_fmt,
                        D2D_RECT_F {
                            left: text_right + 2.0,
                            top: 0.0,
                            right: right_slot_left,
                            bottom: m.pill_h_dp - 2.0,
                        },
                        &time_brush,
                        true,
                        theme.text_shadow_alpha * 0.7,
                    )?;
                }

                // Ultra-delicate bottom-edge glowing hairline progress tucked neatly inside the stadium curve.
                if has_tl {
                    let inset = (theme.corner_radius * 0.92).min(24.0);
                    let bl = inset;
                    let br = m.pill_w_dp - inset;
                    let bh = if timeline_render.hovered { 3.0f32 } else { 1.8f32 };
                    let by = m.pill_h_dp - if timeline_render.hovered { 3.2 } else { 2.6 };
                    let bg = dc.CreateSolidColorBrush(
                        &if theme.is_light {
                            D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.14 }
                        } else {
                            D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.14 }
                        },
                        None,
                    )?;
                    dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: bl,
                                top: by - bh * 0.5,
                                right: br,
                                bottom: by + bh * 0.5,
                            },
                            radiusX: bh * 0.5,
                            radiusY: bh * 0.5,
                        },
                        &bg,
                    );
                    let fw = (br - bl) * timeline_render.progress.clamp(0.0, 1.0);
                    if fw > 0.8 {
                        let fg = dc.CreateSolidColorBrush(
                            &if theme.is_light {
                                D2D1_COLOR_F {
                                    r: accent.r * 0.72,
                                    g: accent.g * 0.72,
                                    b: accent.b * 0.72,
                                    a: if track.is_playing { 0.92 } else { 0.45 },
                                }
                            } else {
                                D2D1_COLOR_F {
                                    r: accent.r * 0.65 + 0.35,
                                    g: accent.g * 0.65 + 0.35,
                                    b: accent.b * 0.65 + 0.35,
                                    a: if track.is_playing { 0.94 } else { 0.45 },
                                }
                            },
                            None,
                        )?;
                        dc.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: bl,
                                    top: by - bh * 0.5,
                                    right: bl + fw,
                                    bottom: by + bh * 0.5,
                                },
                                radiusX: bh * 0.5,
                                radiusY: bh * 0.5,
                            },
                            &fg,
                        );
                    }
                    if timeline_render.hovered || timeline_render.glide_glow > 0.02 {
                        let head_x = (bl + fw).clamp(bl + 2.0, br - 2.0);
                        let glow = timeline_render.glide_glow;
                        let halo = dc.CreateSolidColorBrush(
                            &D2D1_COLOR_F {
                                r: accent.r * 0.45 + 0.55,
                                g: accent.g * 0.45 + 0.55,
                                b: accent.b * 0.45 + 0.55,
                                a: (0.28 + glow * 0.42).min(0.75),
                            },
                            None,
                        )?;
                        dc.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: Vector2::new(head_x, by),
                                radiusX: 3.4 + glow * 3.0,
                                radiusY: 3.4 + glow * 3.0,
                            },
                            &halo,
                        );
                    }
                }
            }
        }

        let muted = volume.map(|v| v.muted).unwrap_or(false);
        if interactive {
            self.draw_interactive_controls(
                dc,
                ButtonRects::for_metrics(m, theme.layout),
                track.is_playing,
                theme,
                hovered_btn,
                pressed_btn,
            )?;
        } else {
            self.draw_status_indicator(
                dc,
                m.pill_w_dp - 20.0,
                m.pill_h_dp * 0.5 - 0.5,
                3,
                track.is_playing && !muted,
                accent,
                theme,
                anim_secs,
                0.76,
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn render_album_card_layout(
        &mut self,
        dc: &ID2D1DeviceContext,
        m: LayoutMetrics,
        track: &TrackSnapshot,
        theme: &Theme,
        accent: AccentColor,
        volume: Option<VolumeSnapshot>,
        show_time_remaining: bool,
        interactive: bool,
        track_hovered: bool,
        hovered_btn: Option<ControlButton>,
        pressed_btn: Option<ControlButton>,
        timeline_render: TimelineRender,
        anim_secs: f32,
        stay_secs: f32,
        now: Instant,
    ) -> Result<()> {
        let art_sz = theme.art_size.min(m.pill_h_dp - 20.0);
        let art_y = (m.pill_h_dp - art_sz) * 0.5;
        let art_rect = D2D_RECT_F {
            left: 12.0,
            top: art_y,
            right: 12.0 + art_sz,
            bottom: art_y + art_sz,
        };
        let art_r = theme.art_radius.min(art_sz * 0.5);
        self.draw_album_art(
            dc,
            art_rect,
            track.artwork.as_ref(),
            accent,
            art_r,
            m.scale,
            track_hovered,
        )?;

        let text_left = art_rect.right + 14.0;
        let text_right = if interactive {
            ButtonRects::for_metrics(m, theme.layout).prev.left - 10.0
        } else {
            m.pill_w_dp - 50.0
        };

        unsafe {
            let title_brush = dc.CreateSolidColorBrush(&theme.primary_color(0.99), None)?;
            self.draw_scrolling_text(
                dc,
                &track.title,
                &self.title_lg_fmt,
                D2D_RECT_F {
                    left: text_left,
                    top: 13.0,
                    right: text_right,
                    bottom: 35.0,
                },
                &title_brush,
                theme.text_shadow_alpha,
                anim_secs,
                stay_secs,
            )?;

            let artist_line = artist_label(track);
            let artist_brush = dc.CreateSolidColorBrush(&theme.secondary_color(0.96), None)?;
            self.draw_scrolling_text(
                dc,
                &artist_line,
                &self.artist_fmt,
                D2D_RECT_F {
                    left: text_left,
                    top: 35.0,
                    right: text_right,
                    bottom: 52.0,
                },
                &artist_brush,
                theme.text_shadow_alpha * 0.8,
                anim_secs,
                stay_secs,
            )?;

            if !track.album.is_empty() && !track.album.eq_ignore_ascii_case(&track.title) {
                let album_brush = dc.CreateSolidColorBrush(&theme.secondary_color(0.70), None)?;
                self.draw_scrolling_text(
                    dc,
                    &track.album,
                    &self.album_fmt,
                    D2D_RECT_F {
                        left: text_left,
                        top: 52.0,
                        right: text_right,
                        bottom: 67.0,
                    },
                    &album_brush,
                    theme.text_shadow_alpha * 0.6,
                    anim_secs,
                    stay_secs,
                )?;
            }
        }

        let full_right = m.pill_w_dp - 16.0;
        if let Some(vol) = volume {
            self.draw_volume_row(
                dc,
                text_left,
                full_right,
                m.pill_h_dp - 18.0,
                4.2,
                vol,
                theme,
                accent,
            )?;
        } else if track.timeline.has_duration() {
            self.draw_progress_row(
                dc,
                text_left,
                full_right,
                m.pill_h_dp - 18.0,
                2.6,
                track,
                theme,
                accent,
                true, // show BOTH elapsed & remaining timestamps!
                show_time_remaining,
                timeline_render,
                now,
            )?;
        }

        let muted = volume.map(|v| v.muted).unwrap_or(false);
        if interactive {
            self.draw_interactive_controls(
                dc,
                ButtonRects::for_metrics(m, theme.layout),
                track.is_playing,
                theme,
                hovered_btn,
                pressed_btn,
            )?;
        } else {
            self.draw_status_indicator(
                dc,
                m.pill_w_dp - 28.0,
                38.0,
                4, // lush 4-bar studio waveform!
                track.is_playing && !muted,
                accent,
                theme,
                anim_secs,
                1.18,
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_volume_row(
        &self,
        dc: &ID2D1DeviceContext,
        left: f32,
        right: f32,
        bar_y: f32,
        bar_h: f32,
        volume: VolumeSnapshot,
        theme: &Theme,
        accent: AccentColor,
    ) -> Result<()> {
        let icon_cx = left + 6.5;
        self.draw_speaker_glyph(dc, icon_cx, bar_y, 0.76, volume, theme)?;

        let label = if volume.muted {
            "Muted".to_string()
        } else {
            format!("{}%", volume.percent())
        };
        let label_w = if volume.muted { 39.0 } else { 32.0 };
        let bar_left = left + 18.0;
        let bar_right = (right - label_w - 6.0).max(bar_left + 32.0);
        let vol_accent = if volume.muted {
            AccentColor { r: 0.96, g: 0.42, b: 0.46 }
        } else {
            accent
        };

        self.draw_volume_bar(dc, bar_left, bar_right, bar_y, bar_h, volume, theme, vol_accent, true)?;

        unsafe {
            let tb = dc.CreateSolidColorBrush(
                &if volume.muted {
                    muted_text_color(theme)
                } else {
                    theme.primary_color(0.95)
                },
                None,
            )?;
            self.draw_trimmed_text(
                dc,
                &label,
                &self.time_fmt,
                D2D_RECT_F {
                    left: bar_right + 3.0,
                    top: bar_y - 7.8,
                    right,
                    bottom: bar_y + 7.4,
                },
                &tb,
                true,
                theme.text_shadow_alpha * 0.72,
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_volume_bar(
        &self,
        dc: &ID2D1DeviceContext,
        bar_left: f32,
        bar_right: f32,
        bar_y: f32,
        bar_h: f32,
        volume: VolumeSnapshot,
        theme: &Theme,
        accent: AccentColor,
        draw_head_glow: bool,
    ) -> Result<()> {
        let level = volume.level.clamp(0.0, 1.0);
        unsafe {
            let track_bg = dc.CreateSolidColorBrush(
                &if theme.is_light {
                    D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.14 }
                } else {
                    D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.18 }
                },
                None,
            )?;
            dc.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bar_left,
                        top: bar_y - bar_h * 0.5,
                        right: bar_right,
                        bottom: bar_y + bar_h * 0.5,
                    },
                    radiusX: bar_h * 0.5,
                    radiusY: bar_h * 0.5,
                },
                &track_bg,
            );

            let fill_w = ((bar_right - bar_left) * level).max(if level > 0.005 {
                bar_h
            } else {
                0.0
            });
            if fill_w > 0.0 {
                let stops = if volume.muted {
                    let c = D2D1_COLOR_F { r: 0.96, g: 0.42, b: 0.46, a: 0.55 };
                    [
                        D2D1_GRADIENT_STOP { position: 0.0, color: c },
                        D2D1_GRADIENT_STOP { position: 1.0, color: c },
                    ]
                } else {
                    let start_c = if theme.is_light {
                        D2D1_COLOR_F {
                            r: accent.r * 0.72,
                            g: accent.g * 0.72,
                            b: accent.b * 0.72,
                            a: 0.94,
                        }
                    } else {
                        D2D1_COLOR_F { r: 0.96, g: 0.98, b: 1.0, a: 0.94 }
                    };
                    [
                        D2D1_GRADIENT_STOP { position: 0.0, color: start_c },
                        D2D1_GRADIENT_STOP {
                            position: 1.0,
                            color: D2D1_COLOR_F {
                                r: accent.r,
                                g: accent.g,
                                b: accent.b,
                                a: 0.98,
                            },
                        },
                    ]
                };
                let col = dc.CreateGradientStopCollection(
                    &stops,
                    D2D1_COLOR_SPACE_SRGB,
                    D2D1_COLOR_SPACE_SRGB,
                    D2D1_BUFFER_PRECISION_8BPC_UNORM,
                    D2D1_EXTEND_MODE_CLAMP,
                    D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
                )?;
                let fill_brush = dc.CreateLinearGradientBrush(
                    &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: Vector2::new(bar_left, bar_y),
                        endPoint: Vector2::new(bar_right, bar_y),
                    },
                    None,
                    &col,
                )?;
                dc.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: bar_left,
                            top: bar_y - bar_h * 0.5,
                            right: bar_left + fill_w,
                            bottom: bar_y + bar_h * 0.5,
                        },
                        radiusX: bar_h * 0.5,
                        radiusY: bar_h * 0.5,
                    },
                    &fill_brush,
                );

                if draw_head_glow && !volume.muted {
                    let head_x = (bar_left + fill_w).clamp(bar_left + bar_h * 0.5, bar_right - 1.5);
                    let halo = dc.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: accent.r * 0.45 + 0.55,
                            g: accent.g * 0.45 + 0.55,
                            b: accent.b * 0.45 + 0.55,
                            a: 0.34,
                        },
                        None,
                    )?;
                    dc.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: Vector2::new(head_x, bar_y),
                            radiusX: bar_h * 1.15,
                            radiusY: bar_h * 1.15,
                        },
                        &halo,
                    );
                    let tip = dc.CreateSolidColorBrush(
                        &if theme.is_light {
                            D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.98 }
                        } else {
                            theme.primary_color(0.98)
                        },
                        None,
                    )?;
                    dc.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: Vector2::new(head_x, bar_y),
                            radiusX: (bar_h * 0.58).max(2.1),
                            radiusY: (bar_h * 0.58).max(2.1),
                        },
                        &tip,
                    );
                }
            }
        }
        Ok(())
    }

    /// Crisp Direct2D vector speaker glyph with dynamic 0/1/2/3 soundwaves or muted coral `×`.
    fn draw_speaker_glyph(
        &self,
        dc: &ID2D1DeviceContext,
        cx: f32,
        cy: f32,
        scale: f32,
        volume: VolumeSnapshot,
        theme: &Theme,
    ) -> Result<()> {
        let s = scale;
        let pct = volume.percent();
        let body_color = if volume.muted {
            D2D1_COLOR_F { r: 1.0, g: 0.54, b: 0.58, a: 0.94 }
        } else if pct == 0 {
            theme.secondary_color(0.72)
        } else {
            theme.primary_color(0.96)
        };

        unsafe {
            let brush = dc.CreateSolidColorBrush(&body_color, None)?;
            // Speaker cone polygon centered slightly left of cx so waves fit symmetrically.
            let geom = self.d2d_factory.CreatePathGeometry()?;
            let sink = geom.Open()?;
            sink.BeginFigure(
                Vector2::new(cx - 6.6 * s, cy - 2.4 * s),
                D2D1_FIGURE_BEGIN_FILLED,
            );
            sink.AddLine(Vector2::new(cx - 3.6 * s, cy - 2.4 * s));
            sink.AddLine(Vector2::new(cx - 0.5 * s, cy - 5.2 * s));
            sink.AddLine(Vector2::new(cx - 0.5 * s, cy + 5.2 * s));
            sink.AddLine(Vector2::new(cx - 3.6 * s, cy + 2.4 * s));
            sink.AddLine(Vector2::new(cx - 6.6 * s, cy + 2.4 * s));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            dc.FillGeometry(&geom, &brush, None);

            if volume.muted {
                let x_brush = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F { r: 1.0, g: 0.44, b: 0.48, a: 0.98 },
                    None,
                )?;
                let x0 = cx + 1.8 * s;
                let x1 = cx + 6.0 * s;
                let y0 = cy - 2.2 * s;
                let y1 = cy + 2.2 * s;
                dc.DrawLine(
                    Vector2::new(x0, y0),
                    Vector2::new(x1, y1),
                    &x_brush,
                    1.55 * s,
                    &self.round_stroke,
                );
                dc.DrawLine(
                    Vector2::new(x1, y0),
                    Vector2::new(x0, y1),
                    &x_brush,
                    1.55 * s,
                    &self.round_stroke,
                );
            } else {
                let waves = if pct == 0 {
                    0
                } else if pct <= 33 {
                    1
                } else if pct <= 66 {
                    2
                } else {
                    3
                };
                for w_idx in 0..waves {
                    let r = (2.6 + w_idx as f32 * 2.15) * s;
                    let half_h = (2.15 + w_idx as f32 * 1.45) * s;
                    let x_start = cx + 0.9 * s + w_idx as f32 * 1.45 * s;
                    let x_ctrl = x_start + r * 0.55;
                    let alpha = 0.94 - w_idx as f32 * 0.14;
                    let wb = dc.CreateSolidColorBrush(&theme.primary_color(alpha), None)?;
                    let arc = self.d2d_factory.CreatePathGeometry()?;
                    let asink = arc.Open()?;
                    asink.BeginFigure(
                        Vector2::new(x_start, cy - half_h),
                        D2D1_FIGURE_BEGIN_HOLLOW,
                    );
                    asink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: Vector2::new(x_ctrl, cy - half_h * 0.52),
                        point2: Vector2::new(x_ctrl, cy + half_h * 0.52),
                        point3: Vector2::new(x_start, cy + half_h),
                    });
                    asink.EndFigure(D2D1_FIGURE_END_OPEN);
                    asink.Close()?;
                    dc.DrawGeometry(&arc, &wb, 1.35 * s, &self.round_stroke);
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_progress_row(
        &self,
        dc: &ID2D1DeviceContext,
        left: f32,
        right: f32,
        bar_y: f32,
        base_bar_h: f32,
        track: &TrackSnapshot,
        theme: &Theme,
        accent: AccentColor,
        show_elapsed: bool,
        show_remaining: bool,
        tl_render: TimelineRender,
        now: Instant,
    ) -> Result<()> {
        let progress = tl_render.progress.clamp(0.0, 1.0);
        let glow = tl_render.glide_glow.clamp(0.0, 1.0);
        let bar_h = if tl_render.hovered {
            base_bar_h + 1.4
        } else {
            base_bar_h
        };
        let (el_secs, rem_secs) = if glow > 0.02 && track.timeline.has_duration() {
            let dur = track.timeline.duration_secs();
            let pos = dur * progress as f64;
            (pos, (dur - pos).max(0.0))
        } else {
            (
                track.timeline.current_position(now),
                track.timeline.remaining_secs(now),
            )
        };
        let rem_str = format_time_remaining(rem_secs);
        let el_str = format_time_elapsed(el_secs);

        let elapsed_w = if show_elapsed && show_remaining {
            if el_str.len() > 4 { 38.0 } else { 30.0 }
        } else {
            0.0
        };
        let rem_w = if show_remaining {
            if rem_str.len() > 5 { 46.0 } else { 36.0 }
        } else {
            0.0
        };

        let bar_left = if elapsed_w > 0.0 {
            left + elapsed_w + 5.0
        } else {
            left
        };
        let bar_right = if rem_w > 0.0 {
            (right - rem_w - 6.0).max(bar_left + 30.0)
        } else {
            right
        };

        unsafe {
            if elapsed_w > 0.0 {
                let tb = dc.CreateSolidColorBrush(&theme.secondary_color(0.86), None)?;
                self.draw_trimmed_text(
                    dc,
                    &el_str,
                    &self.time_lead_fmt,
                    D2D_RECT_F {
                        left,
                        top: bar_y - 7.5,
                        right: left + elapsed_w,
                        bottom: bar_y + 7.2,
                    },
                    &tb,
                    true,
                    theme.text_shadow_alpha * 0.65,
                )?;
            }

            let track_bg = dc.CreateSolidColorBrush(
                &if theme.is_light {
                    D2D1_COLOR_F {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: if tl_render.hovered { 0.22 } else { 0.14 },
                    }
                } else {
                    D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: if tl_render.hovered { 0.26 } else { 0.18 },
                    }
                },
                None,
            )?;
            dc.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bar_left,
                        top: bar_y - bar_h * 0.5,
                        right: bar_right,
                        bottom: bar_y + bar_h * 0.5,
                    },
                    radiusX: bar_h * 0.5,
                    radiusY: bar_h * 0.5,
                },
                &track_bg,
            );

            let fill_w = ((bar_right - bar_left) * progress).max(if progress > 0.005 {
                bar_h
            } else {
                0.0
            });
            if fill_w > 0.0 {
                let fill_stops = if track.is_playing || glow > 0.05 {
                    let start_c = if theme.is_light {
                        D2D1_COLOR_F {
                            r: accent.r * 0.75,
                            g: accent.g * 0.75,
                            b: accent.b * 0.75,
                            a: 0.92,
                        }
                    } else {
                        D2D1_COLOR_F {
                            r: 0.96,
                            g: 0.98,
                            b: 1.0,
                            a: 0.92,
                        }
                    };
                    [
                        D2D1_GRADIENT_STOP { position: 0.0, color: start_c },
                        D2D1_GRADIENT_STOP {
                            position: 1.0,
                            color: D2D1_COLOR_F {
                                r: (accent.r + glow * 0.20).min(1.0),
                                g: (accent.g + glow * 0.20).min(1.0),
                                b: (accent.b + glow * 0.20).min(1.0),
                                a: 0.98,
                            },
                        },
                    ]
                } else {
                    let paused_c = theme.secondary_color(0.48);
                    [
                        D2D1_GRADIENT_STOP { position: 0.0, color: paused_c },
                        D2D1_GRADIENT_STOP { position: 1.0, color: paused_c },
                    ]
                };
                let fill_col = dc.CreateGradientStopCollection(
                    &fill_stops,
                    D2D1_COLOR_SPACE_SRGB,
                    D2D1_COLOR_SPACE_SRGB,
                    D2D1_BUFFER_PRECISION_8BPC_UNORM,
                    D2D1_EXTEND_MODE_CLAMP,
                    D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
                )?;
                let fill_brush = dc.CreateLinearGradientBrush(
                    &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: Vector2::new(bar_left, bar_y),
                        endPoint: Vector2::new(bar_right, bar_y),
                    },
                    None,
                    &fill_col,
                )?;
                dc.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: bar_left,
                            top: bar_y - bar_h * 0.5,
                            right: bar_left + fill_w,
                            bottom: bar_y + bar_h * 0.5,
                        },
                        radiusX: bar_h * 0.5,
                        radiusY: bar_h * 0.5,
                    },
                    &fill_brush,
                );
            }

            if theme.progress_dot || tl_render.hovered || glow > 0.02 {
                let head_x = (bar_left + fill_w).clamp(bar_left + 2.0, bar_right - 2.0);
                let halo_r = if tl_render.hovered { 6.2 } else { 4.5 } + glow * 3.8;
                let halo_a = (if track.is_playing || tl_render.hovered {
                    0.32
                } else {
                    0.16
                } + glow * 0.40)
                    .min(0.76);
                let halo = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: accent.r * 0.5 + 0.5,
                        g: accent.g * 0.5 + 0.5,
                        b: accent.b * 0.5 + 0.5,
                        a: halo_a,
                    },
                    None,
                )?;
                dc.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2::new(head_x, bar_y),
                        radiusX: halo_r,
                        radiusY: halo_r,
                    },
                    &halo,
                );
                let dot_r = if tl_render.hovered { 3.3 } else { 2.3 } + glow * 0.9;
                let dot = dc.CreateSolidColorBrush(
                    &if theme.is_light {
                        D2D1_COLOR_F {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: if track.is_playing || tl_render.hovered || glow > 0.02 {
                                0.99
                            } else {
                                0.72
                            },
                        }
                    } else {
                        theme.primary_color(if track.is_playing || tl_render.hovered || glow > 0.02 {
                            0.98
                        } else {
                            0.62
                        })
                    },
                    None,
                )?;
                dc.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2::new(head_x, bar_y),
                        radiusX: dot_r,
                        radiusY: dot_r,
                    },
                    &dot,
                );
            }

            if rem_w > 0.0 {
                let time_brush = dc.CreateSolidColorBrush(&theme.secondary_color(0.92), None)?;
                self.draw_trimmed_text(
                    dc,
                    &rem_str,
                    &self.time_fmt,
                    D2D_RECT_F {
                        left: bar_right + 4.0,
                        top: bar_y - 7.5,
                        right,
                        bottom: bar_y + 7.2,
                    },
                    &time_brush,
                    true,
                    theme.text_shadow_alpha * 0.7,
                )?;
            }
        }
        Ok(())
    }

    fn ensure_artwork_bitmaps(
        &mut self,
        dc: &ID2D1DeviceContext,
        artwork: Option<&DecodedArtwork>,
    ) -> Result<()> {
        let Some(art) = artwork else {
            self.cached_art_hash = 0;
            self.cached_art_bitmap = None;
            self.cached_flow_bitmap = None;
            return Ok(());
        };
        if self.cached_art_hash == art.hash
            && self.cached_art_bitmap.is_some()
            && self.cached_flow_bitmap.is_some()
        {
            return Ok(());
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        unsafe {
            let bmp = dc.CreateBitmap(
                D2D_SIZE_U {
                    width: art.width,
                    height: art.height,
                },
                Some(art.bgra.as_ptr() as *const _),
                art.width * 4,
                &props,
            )?;
            let flow = dc.CreateBitmap(
                D2D_SIZE_U {
                    width: art.flow_dim,
                    height: art.flow_dim,
                },
                Some(art.flow_bgra.as_ptr() as *const _),
                art.flow_dim * 4,
                &props,
            )?;
            self.cached_art_bitmap = Some(bmp);
            self.cached_flow_bitmap = Some(flow);
            self.cached_art_hash = art.hash;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_album_art(
        &mut self,
        dc: &ID2D1DeviceContext,
        rect: D2D_RECT_F,
        artwork: Option<&DecodedArtwork>,
        accent: AccentColor,
        radius: f32,
        scale: f32,
        hovered: bool,
    ) -> Result<()> {
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };

        unsafe {
            let shadow_brush = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.28 },
                None,
            )?;
            dc.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: rect.left,
                        top: rect.top + 1.5,
                        right: rect.right,
                        bottom: rect.bottom + 2.0,
                    },
                    radiusX: radius,
                    radiusY: radius,
                },
                &shadow_brush,
            );

            if let Some(art) = artwork {
                self.ensure_artwork_bitmaps(dc, Some(art))?;
                if let Some(ref bmp) = self.cached_art_bitmap {
                    let bmp_brush = dc.CreateBitmapBrush(
                        bmp,
                        Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                            extendModeX: D2D1_EXTEND_MODE_CLAMP,
                            extendModeY: D2D1_EXTEND_MODE_CLAMP,
                            interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                        }),
                        None,
                    )?;
                    let dst_w = rect.right - rect.left;
                    let dst_h = rect.bottom - rect.top;
                    let src_w = art.width.max(1) as f32;
                    let src_h = art.height.max(1) as f32;
                    let cover_scale = (dst_w / src_w).max(dst_h / src_h);
                    let tx = rect.left + (dst_w - src_w * cover_scale) * 0.5;
                    let ty = rect.top + (dst_h - src_h * cover_scale) * 0.5;

                    bmp_brush.SetTransform(&Matrix3x2 {
                        M11: cover_scale,
                        M12: 0.0,
                        M21: 0.0,
                        M22: cover_scale,
                        M31: tx,
                        M32: ty,
                    });
                    dc.FillRoundedRectangle(&rr, &bmp_brush);
                }
            } else {
                let tile_bg = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: accent.r * 0.18 + 0.08,
                        g: accent.g * 0.18 + 0.09,
                        b: accent.b * 0.18 + 0.12,
                        a: 0.72,
                    },
                    None,
                )?;
                dc.FillRoundedRectangle(&rr, &tile_bg);

                let glyph_brush = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F { r: 0.92, g: 0.95, b: 0.99, a: 0.85 },
                    None,
                )?;
                let cx = (rect.left + rect.right) * 0.5;
                let cy = (rect.top + rect.bottom) * 0.5;
                let s = ((rect.right - rect.left) / 48.0).clamp(0.55, 1.35);
                for (dx, hh) in [(-6.5 * s, 4.5 * s), (0.0, 7.2 * s), (6.5 * s, 9.6 * s)] {
                    dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: cx + dx - 1.7 * s,
                                top: cy - hh,
                                right: cx + dx + 1.7 * s,
                                bottom: cy + hh,
                            },
                            radiusX: 1.7 * s,
                            radiusY: 1.7 * s,
                        },
                        &glyph_brush,
                    );
                }
            }

            let px = 1.0 / scale;
            let border = dc.CreateSolidColorBrush(
                &if hovered {
                    D2D1_COLOR_F {
                        r: accent.r * 0.5 + 0.5,
                        g: accent.g * 0.5 + 0.5,
                        b: accent.b * 0.5 + 0.5,
                        a: 0.78,
                    }
                } else {
                    D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.18 }
                },
                None,
            )?;
            dc.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: rect.left + px * 0.5,
                        top: rect.top + px * 0.5,
                        right: rect.right - px * 0.5,
                        bottom: rect.bottom - px * 0.5,
                    },
                    radiusX: (radius - px * 0.5).max(0.0),
                    radiusY: (radius - px * 0.5).max(0.0),
                },
                &border,
                if hovered { (px * 1.6).max(1.25) } else { px },
                None,
            );
        }

        Ok(())
    }

    /// Draws text that stays crisp & static when it fits, or glides smoothly across long
    /// multi-artist / featured-artist credits with soft glass-edge fade masks when Animations
    /// are enabled — without altering stay duration.
    #[allow(clippy::too_many_arguments)]
    fn draw_scrolling_text(
        &self,
        dc: &ID2D1DeviceContext,
        text: &str,
        fmt: &IDWriteTextFormat,
        rect: D2D_RECT_F,
        brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
        shadow_alpha: f32,
        anim_secs: f32,
        stay_secs: f32,
    ) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let box_w = (rect.right - rect.left).max(1.0);
        let box_h = (rect.bottom - rect.top).max(1.0);
        if anim_secs < 0.0 {
            return self.draw_trimmed_text(dc, text, fmt, rect, brush, false, shadow_alpha);
        }

        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let full_layout = self.dwrite.CreateTextLayout(&wide, fmt, 4096.0, box_h)?;
            let _ = full_layout.SetTrimming(
                &DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_NONE,
                    delimiter: 0,
                    delimiterCount: 0,
                },
                None,
            );
            let mut metrics = DWRITE_TEXT_METRICS::default();
            full_layout.GetMetrics(&mut metrics)?;
            let text_w = metrics.widthIncludingTrailingWhitespace.max(metrics.width);

            if text_w <= box_w + 1.5 {
                // Reuse the already-built layout directly instead of re-encoding UTF-16 & creating a second layout.
                if shadow_alpha > 0.02 {
                    let sh = dc.CreateSolidColorBrush(
                        &D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: shadow_alpha },
                        None,
                    )?;
                    dc.DrawTextLayout(
                        Vector2::new(rect.left, rect.top + 1.0),
                        &full_layout,
                        &sh,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    );
                }
                dc.DrawTextLayout(
                    Vector2::new(rect.left, rect.top),
                    &full_layout,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
                return Ok(());
            }

            let (scroll_x, max_scroll) = marquee_scroll_offset(text_w, box_w, anim_secs, stay_secs);
            let fade_frac = (11.0 / box_w).clamp(0.03, 0.16);
            // Smoothly ramp edge fade opacity over 0..10 DIPs to avoid any visual pop.
            let left_fade = (1.0 - scroll_x / 10.0).clamp(0.0, 1.0);
            let right_fade = (1.0 - (max_scroll - scroll_x) / 10.0).clamp(0.0, 1.0);

            let mask_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: left_fade },
                },
                D2D1_GRADIENT_STOP {
                    position: fade_frac,
                    color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0 - fade_frac,
                    color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: right_fade },
                },
            ];
            let mask_col = dc.CreateGradientStopCollection(
                &mask_stops,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_BUFFER_PRECISION_8BPC_UNORM,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
            )?;
            let mask_brush = dc.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2::new(rect.left, rect.top),
                    endPoint: Vector2::new(rect.right, rect.top),
                },
                None,
                &mask_col,
            )?;
            // Create shadow brush BEFORE PushLayer so no `?` can skip PopLayer.
            let sh_brush = if shadow_alpha > 0.02 {
                Some(dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: shadow_alpha },
                    None,
                )?)
            } else {
                None
            };

            let _layer = LayerGuard::push(dc, rect, mask_brush.into());
            if let Some(ref sh) = sh_brush {
                dc.DrawTextLayout(
                    Vector2::new(rect.left - scroll_x, rect.top + 1.0),
                    &full_layout,
                    sh,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }
            dc.DrawTextLayout(
                Vector2::new(rect.left - scroll_x, rect.top),
                &full_layout,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_trimmed_text(
        &self,
        dc: &ID2D1DeviceContext,
        text: &str,
        fmt: &IDWriteTextFormat,
        rect: D2D_RECT_F,
        brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
        tabular: bool,
        shadow_alpha: f32,
    ) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        let w = (rect.right - rect.left).max(1.0);
        let h = (rect.bottom - rect.top).max(1.0);
        unsafe {
            let layout = self.dwrite.CreateTextLayout(&wide, fmt, w, h)?;
            if tabular {
                let _ = layout.SetTypography(
                    &self.tabular_typo,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: wide.len() as u32,
                    },
                );
            }
            if shadow_alpha > 0.02 {
                let sh = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: shadow_alpha },
                    None,
                )?;
                dc.DrawTextLayout(
                    Vector2::new(rect.left, rect.top + 1.0),
                    &layout,
                    &sh,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
            dc.DrawTextLayout(
                Vector2::new(rect.left, rect.top),
                &layout,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_status_indicator(
        &self,
        dc: &ID2D1DeviceContext,
        cx: f32,
        cy: f32,
        bars: usize,
        is_playing: bool,
        accent: AccentColor,
        theme: &Theme,
        anim_secs: f32,
        scale_k: f32,
    ) -> Result<()> {
        unsafe {
            if is_playing {
                let bar_w = 2.6 * scale_k.clamp(0.85, 1.12);
                let spacing = 5.3 * scale_k.clamp(0.85, 1.15);
                let phases = [0.0f32, 1.9, 3.6, 5.1];
                let speeds = [5.2f32, 6.4, 4.7, 5.9];
                let mins = [4.5f32, 6.0, 4.5, 5.0];
                let maxs = [13.5f32, 18.0, 15.0, 16.5];

                let brush = dc.CreateSolidColorBrush(
                    &if theme.is_light {
                        D2D1_COLOR_F {
                            r: accent.r * 0.72,
                            g: accent.g * 0.72,
                            b: accent.b * 0.72,
                            a: 0.94,
                        }
                    } else {
                        D2D1_COLOR_F {
                            r: accent.r * 0.72 + 0.28,
                            g: accent.g * 0.72 + 0.28,
                            b: accent.b * 0.72 + 0.28,
                            a: 0.94,
                        }
                    },
                    None,
                )?;

                let count = bars.clamp(3, 4);
                let mid = (count as f32 - 1.0) * 0.5;
                let static_ratios = [0.35f32, 0.72, 0.96, 0.56];
                for i in 0..count {
                    let wave = if anim_secs < 0.0 {
                        static_ratios[i]
                    } else {
                        ((anim_secs * speeds[i] + phases[i]).sin() * 0.5 + 0.5).powf(1.2)
                    };
                    let h = (mins[i] + (maxs[i] - mins[i]) * wave) * scale_k;
                    let x = cx + (i as f32 - mid) * spacing;
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: x - bar_w * 0.5,
                            top: cy - h * 0.5,
                            right: x + bar_w * 0.5,
                            bottom: cy + h * 0.5,
                        },
                        radiusX: bar_w * 0.5,
                        radiusY: bar_w * 0.5,
                    };
                    dc.FillRoundedRectangle(&rr, &brush);
                }
            } else {
                let brush = dc.CreateSolidColorBrush(&theme.secondary_color(0.80), None)?;
                let hh = 6.5 * scale_k.clamp(0.75, 1.15);
                for dx in [-3.2f32, 3.2f32] {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: cx + dx - 1.5,
                            top: cy - hh,
                            right: cx + dx + 1.5,
                            bottom: cy + hh,
                        },
                        radiusX: 1.3,
                        radiusY: 1.3,
                    };
                    dc.FillRoundedRectangle(&rr, &brush);
                }
            }
        }
        Ok(())
    }

    fn draw_interactive_controls(
        &self,
        dc: &ID2D1DeviceContext,
        rects: ButtonRects,
        is_playing: bool,
        theme: &Theme,
        hovered: Option<ControlButton>,
        pressed: Option<ControlButton>,
    ) -> Result<()> {
        let items = [
            (ControlButton::Prev, rects.prev),
            (ControlButton::PlayPause, rects.play_pause),
            (ControlButton::Next, rects.next),
        ];

        unsafe {
            for (kind, r) in items {
                let is_hover = hovered == Some(kind);
                let is_pressed = pressed == Some(kind) && is_hover;

                if is_pressed || is_hover {
                    let bg_alpha = if is_pressed { 0.22 } else { 0.12 };
                    let bg = dc.CreateSolidColorBrush(
                        &if theme.is_light {
                            D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: bg_alpha }
                        } else {
                            D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: bg_alpha }
                        },
                        None,
                    )?;
                    dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: r,
                            radiusX: 8.0,
                            radiusY: 8.0,
                        },
                        &bg,
                    );
                }

                let fg_alpha = if is_hover || is_pressed || kind == ControlButton::PlayPause {
                    0.96
                } else {
                    0.78
                };
                let fg = dc.CreateSolidColorBrush(&theme.primary_color(fg_alpha), None)?;

                let cx = (r.left + r.right) * 0.5;
                let cy = (r.top + r.bottom) * 0.5;

                match kind {
                    ControlButton::Prev => {
                        dc.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: cx - 5.2,
                                    top: cy - 4.6,
                                    right: cx - 3.6,
                                    bottom: cy + 4.6,
                                },
                                radiusX: 0.8,
                                radiusY: 0.8,
                            },
                            &fg,
                        );
                        self.fill_triangle(
                            dc,
                            Vector2::new(cx - 2.6, cy),
                            Vector2::new(cx + 4.8, cy - 4.8),
                            Vector2::new(cx + 4.8, cy + 4.8),
                            &fg,
                        )?;
                    }
                    ControlButton::PlayPause => {
                        if is_playing {
                            let ix = cx.round();
                            let iy = cy.round();
                            for dx in [-3.0f32, 3.0f32] {
                                dc.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect: D2D_RECT_F {
                                            left: ix + dx - 1.3,
                                            top: iy - 5.4,
                                            right: ix + dx + 1.3,
                                            bottom: iy + 5.4,
                                        },
                                        radiusX: 1.0,
                                        radiusY: 1.0,
                                    },
                                    &fg,
                                );
                            }
                        } else {
                            self.fill_triangle(
                                dc,
                                Vector2::new(cx - 3.5, cy - 5.5),
                                Vector2::new(cx + 5.2, cy),
                                Vector2::new(cx - 3.5, cy + 5.5),
                                &fg,
                            )?;
                        }
                    }
                    ControlButton::Next => {
                        self.fill_triangle(
                            dc,
                            Vector2::new(cx - 4.8, cy - 4.8),
                            Vector2::new(cx + 2.6, cy),
                            Vector2::new(cx - 4.8, cy + 4.8),
                            &fg,
                        )?;
                        dc.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: cx + 3.6,
                                    top: cy - 4.6,
                                    right: cx + 5.2,
                                    bottom: cy + 4.6,
                                },
                                radiusX: 0.8,
                                radiusY: 0.8,
                            },
                            &fg,
                        );
                    }
                }
            }
        }
        Ok(())
    }

    fn fill_triangle(
        &self,
        dc: &ID2D1DeviceContext,
        p0: Vector2,
        p1: Vector2,
        p2: Vector2,
        brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    ) -> Result<()> {
        unsafe {
            let geom = self.d2d_factory.CreatePathGeometry()?;
            let sink = geom.Open()?;
            sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLines(&[p1, p2]);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            dc.FillGeometry(&geom, brush, None);
        }
        Ok(())
    }
}

/// RAII guard guaranteeing `ID2D1DeviceContext::PopLayer` and `ManuallyDrop` brush release
/// run symmetrically even on early error returns.
struct LayerGuard<'a> {
    dc: &'a ID2D1DeviceContext,
    params: D2D1_LAYER_PARAMETERS1,
}

impl<'a> LayerGuard<'a> {
    fn push(
        dc: &'a ID2D1DeviceContext,
        bounds: D2D_RECT_F,
        opacity_brush: windows::Win32::Graphics::Direct2D::ID2D1Brush,
    ) -> Self {
        let params = D2D1_LAYER_PARAMETERS1 {
            contentBounds: bounds,
            geometricMask: std::mem::ManuallyDrop::new(None),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: 1.0,
            opacityBrush: std::mem::ManuallyDrop::new(Some(opacity_brush)),
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
        };
        unsafe {
            dc.PushLayer(&params, None);
        }
        Self { dc, params }
    }
}

impl Drop for LayerGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            self.dc.PopLayer();
            std::mem::ManuallyDrop::drop(&mut self.params.opacityBrush);
        }
    }
}

fn muted_text_color(theme: &Theme) -> D2D1_COLOR_F {
    if theme.is_light {
        D2D1_COLOR_F { r: 0.78, g: 0.16, b: 0.22, a: 0.96 }
    } else {
        D2D1_COLOR_F { r: 1.0, g: 0.56, b: 0.60, a: 0.96 }
    }
}

fn marquee_scroll_offset(text_w: f32, box_w: f32, anim_secs: f32, stay_secs: f32) -> (f32, f32) {
    if text_w <= box_w + 1.5 || anim_secs < 0.0 {
        return (0.0, 0.0);
    }
    let max_scroll = (text_w - box_w) + 8.0;
    // Allow 0.38s slide-in + ~0.57s calm reading pause before starting marquee glide.
    let start_hold = 0.95f32;
    let end_hold = 0.85f32;
    let travel_budget = (stay_secs - start_hold - 0.35).max(1.1);
    let speed = (max_scroll / travel_budget).clamp(35.0, 68.0);
    let fwd_dur = (max_scroll / speed).max(0.55);
    let back_dur = (fwd_dur * 0.75).max(0.45);
    let cycle = start_hold + fwd_dur + end_hold + back_dur;

    let t = anim_secs % cycle;
    let smooth = |u: f32| {
        let c = u.clamp(0.0, 1.0);
        c * c * (3.0 - 2.0 * c)
    };
    let pos = if t < start_hold {
        0.0
    } else if t < start_hold + fwd_dur {
        max_scroll * smooth((t - start_hold) / fwd_dur)
    } else if t < start_hold + fwd_dur + end_hold {
        max_scroll
    } else {
        max_scroll * (1.0 - smooth((t - start_hold - fwd_dur - end_hold) / back_dur))
    };
    (pos, max_scroll)
}

fn artist_label(track: &TrackSnapshot) -> String {
    if !track.is_playing {
        if track.artist.is_empty() {
            "Paused".to_string()
        } else {
            format!("{} · Paused", track.artist)
        }
    } else if track.artist.is_empty() {
        track.album.clone()
    } else {
        track.artist.clone()
    }
}

fn make_fmt(
    dwrite: &IDWriteFactory,
    family: PCWSTR,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    size: f32,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
) -> Result<IDWriteTextFormat> {
    unsafe {
        let fmt = dwrite
            .CreateTextFormat(
                family,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("en-us"),
            )
            .or_else(|_| {
                dwrite.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-us"),
                )
            })?;
        fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        fmt.SetTextAlignment(align)?;
        fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        let ellipsis = dwrite.CreateEllipsisTrimmingSign(&fmt)?;
        fmt.SetTrimming(
            &DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            },
            &ellipsis,
        )?;
        Ok(fmt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marquee_holds_glides_and_respects_animations_off() {
        // Short text never scrolls.
        assert_eq!(marquee_scroll_offset(120.0, 220.0, 1.5, 3.2), (0.0, 0.0));
        // Animations disabled never scrolls.
        assert_eq!(marquee_scroll_offset(320.0, 220.0, -1.0, 3.2), (0.0, 0.0));
        // Initial hold (0.95s) keeps start readable past the 0.38s slide-in.
        let (s0, max_s) = marquee_scroll_offset(320.0, 220.0, 0.7, 3.2);
        assert_eq!(s0, 0.0);
        assert!((max_s - 108.0).abs() < 0.01);
        // Mid-stay glides smoothly partway across all artists.
        let (mid, _) = marquee_scroll_offset(320.0, 220.0, 1.9, 3.2);
        assert!(mid > 20.0 && mid < max_s);
        // Reaches full overflow cleanly within default 3.2s stay without altering timing.
        let (end, _) = marquee_scroll_offset(320.0, 220.0, 3.0, 3.2);
        assert!((end - max_s).abs() < 0.5);
    }

    #[test]
    fn timeline_anim_glides_on_rewind_and_respects_animations_off() {
        let mut anim = TimelineAnim::new();
        let t0 = Instant::now();
        anim.snap(0.75);
        assert!(!anim.is_gliding());

        // Rewinding to start (0.0) initiates a smooth glide instead of teleporting.
        anim.start_glide(0.0, true, t0);
        assert!(anim.is_gliding());
        let (mid, glow) = anim.sample(0.0, true, t0 + Duration::from_millis(180));
        assert!(mid > 0.05 && mid < 0.60, "expected smooth mid-glide, got {mid}");
        assert!(glow > 0.0);

        // Finishes cleanly at 0.0 with zero residual glow.
        let (done, done_glow) = anim.sample(0.0, true, t0 + Duration::from_millis(700));
        assert_eq!(done, 0.0);
        assert_eq!(done_glow, 0.0);
        assert!(!anim.is_gliding());

        // With animations disabled, jumps snap immediately.
        let (snapped, snap_glow) = anim.sample(0.82, false, t0 + Duration::from_millis(710));
        assert!((snapped - 0.82).abs() < 0.001);
        assert_eq!(snap_glow, 0.0);
    }
}
