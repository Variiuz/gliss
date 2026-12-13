use std::time::Instant;

use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_BRUSH_PROPERTIES1, D2D1_BITMAP_PROPERTIES1,
    D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_CAP_STYLE_ROUND,
    D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED, D2D1_COLOR_SPACE_SRGB, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_LAYER_OPTIONS1_NONE,
    D2D1_LAYER_PARAMETERS1, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES1,
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_RANGE, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteTextFormat, IDWriteTypography,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows_core::{PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::compositor::LayoutMetrics;
use crate::media::{AccentColor, DecodedArtwork, TrackSnapshot, format_time_remaining};
use crate::theme::Theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlButton {
    Prev,
    PlayPause,
    Next,
}

#[derive(Debug, Clone, Copy)]
pub struct ButtonRects {
    pub prev: D2D_RECT_F,
    pub play_pause: D2D_RECT_F,
    pub next: D2D_RECT_F,
}

impl ButtonRects {
    pub fn for_metrics(m: LayoutMetrics) -> Self {
        let btn_size = 26.0f32;
        let gap = 3.0f32;
        let right_margin = 12.0f32;
        let cy = m.pill_h_dp * 0.5;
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
    artist_fmt: IDWriteTextFormat,
    time_fmt: IDWriteTextFormat,
    tabular_typo: IDWriteTypography,
    round_stroke: ID2D1StrokeStyle,

    cached_art_hash: u64,
    cached_art_bitmap: Option<ID2D1Bitmap1>,
    cached_flow_bitmap: Option<ID2D1Bitmap1>,
}

impl PillRenderer {
    pub fn new(d2d_factory: ID2D1Factory1) -> Result<Self> {
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };

        let title_fmt = create_text_format(
            &dwrite,
            w!("Segoe UI Variable Display"),
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            13.5,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )
        .or_else(|_| {
            create_text_format(
                &dwrite,
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                13.5,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )
        })?;

        let artist_fmt = create_text_format(
            &dwrite,
            w!("Segoe UI Variable Text"),
            DWRITE_FONT_WEIGHT_NORMAL,
            11.4,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )
        .or_else(|_| {
            create_text_format(
                &dwrite,
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                11.4,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )
        })?;

        let time_fmt = create_text_format(
            &dwrite,
            w!("Segoe UI Variable Text"),
            DWRITE_FONT_WEIGHT_NORMAL,
            10.2,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        )
        .or_else(|_| {
            create_text_format(
                &dwrite,
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                10.2,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            )
        })?;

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
            artist_fmt,
            time_fmt,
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
        show_time_remaining: bool,
        interactive: bool,
        hovered_btn: Option<ControlButton>,
        pressed_btn: Option<ControlButton>,
        anim_secs: f32,
        now: Instant,
    ) -> Result<()> {
        let album_accent = track
            .artwork
            .as_ref()
            .map(|a| a.accent)
            .unwrap_or_default();
        let accent = theme.resolve_accent(album_accent);
        let corner_r = theme.corner_radius;

        unsafe {
            dc.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            let full_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: m.pill_w_dp,
                    bottom: m.pill_h_dp,
                },
                radiusX: corner_r,
                radiusY: corner_r,
            };

            // 1. Translucent theme glass tint (opaque fallback if backdrop unavailable).
            let base_alpha = if has_live_backdrop {
                theme.tint_alpha
            } else {
                0.92
            };
            let base_brush = dc.CreateSolidColorBrush(&theme.tint_color(base_alpha), None)?;
            dc.FillRoundedRectangle(&full_rr, &base_brush);

            // 2. Real multi-color album art flowing into the see-through glass (or subtle radial aura).
            self.ensure_artwork_bitmaps(dc, track.artwork.as_ref())?;
            if theme.album_flow
                && theme.album_flow_opacity > 0.01
                && let Some(ref flow_bmp) = self.cached_flow_bitmap
            {
                let flow_dim = track
                    .artwork
                    .as_ref()
                    .map(|a| a.flow_dim.max(1))
                    .unwrap_or(24) as f32;
                let flow_brush = dc.CreateBitmapBrush(
                    flow_bmp,
                    Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                        extendModeX: D2D1_EXTEND_MODE_CLAMP,
                        extendModeY: D2D1_EXTEND_MODE_CLAMP,
                        interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                    }),
                    None,
                )?;
                let flow_w = m.pill_w_dp * 0.64;
                let flow_h = m.pill_h_dp * 1.50;
                flow_brush.SetTransform(&Matrix3x2 {
                    M11: flow_w / flow_dim,
                    M12: 0.0,
                    M21: 0.0,
                    M22: flow_h / flow_dim,
                    M31: -14.0,
                    M32: -(flow_h - m.pill_h_dp) * 0.5,
                });

                let op = theme.album_flow_opacity;
                let mask_stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: op },
                    },
                    D2D1_GRADIENT_STOP {
                        position: 0.42,
                        color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: op * 0.44 },
                    },
                    D2D1_GRADIENT_STOP {
                        position: 0.78,
                        color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: op * 0.08 },
                    },
                    D2D1_GRADIENT_STOP {
                        position: 1.0,
                        color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.0 },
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
                let mask_brush = dc.CreateRadialGradientBrush(
                    &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                        center: Vector2::new(40.0, m.pill_h_dp * 0.5),
                        gradientOriginOffset: Vector2::new(-8.0, 0.0),
                        radiusX: m.pill_w_dp * 0.56,
                        radiusY: m.pill_h_dp * 1.15,
                    },
                    None,
                    &mask_col,
                )?;

                let layer_params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: full_rr.rect,
                    geometricMask: std::mem::ManuallyDrop::new(None),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: 1.0,
                    opacityBrush: std::mem::ManuallyDrop::new(Some(mask_brush.into())),
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                };
                dc.PushLayer(&layer_params, None);
                dc.FillRoundedRectangle(&full_rr, &flow_brush);
                dc.PopLayer();
                std::mem::ManuallyDrop::into_inner(layer_params.opacityBrush);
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
                        center: Vector2::new(46.0, 34.0),
                        gradientOriginOffset: Vector2::new(0.0, 0.0),
                        radiusX: 145.0,
                        radiusY: 90.0,
                    },
                    None,
                    &aura_col,
                )?;
                dc.FillRoundedRectangle(&full_rr, &aura_brush);
            }

            // 3. Crisp top crystal glass sheen.
            if theme.sheen_alpha > 0.005 {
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

            // 4. Album artwork (48x48 DIP rounded tile with subtle specular border).
            let art_rect = D2D_RECT_F {
                left: 10.0,
                top: 10.0,
                right: 58.0,
                bottom: 58.0,
            };
            let art_r = (corner_r * 0.56).clamp(6.0, 12.0);
            self.draw_album_art(dc, art_rect, track.artwork.as_ref(), accent, art_r, m.scale)?;

            // 5. Text + micro timeline column.
            let text_left = 70.0f32;
            let text_right = if interactive {
                ButtonRects::for_metrics(m).prev.left - 10.0
            } else {
                m.pill_w_dp - 42.0
            };
            let text_w = (text_right - text_left).max(40.0);

            let has_timeline = track.timeline.has_duration();
            let title_top = if has_timeline { 10.0 } else { 15.0 };
            let artist_top = if has_timeline { 28.0 } else { 34.0 };

            let title_brush = dc.CreateSolidColorBrush(&theme.primary_color(0.98), None)?;
            self.draw_trimmed_text(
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
                false,
                theme.text_shadow_alpha,
            )?;

            let artist_line = if !track.is_playing {
                if track.artist.is_empty() {
                    "Paused".to_string()
                } else {
                    format!("{} · Paused", track.artist)
                }
            } else if track.artist.is_empty() {
                track.album.clone()
            } else {
                track.artist.clone()
            };

            let artist_brush = dc.CreateSolidColorBrush(&theme.secondary_color(0.94), None)?;
            self.draw_trimmed_text(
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
                false,
                theme.text_shadow_alpha * 0.8,
            )?;

            // 6. Micro progress bar & tabular time remaining (-M:SS).
            if has_timeline {
                let progress = track.timeline.progress(now);
                let rem_str = format_time_remaining(track.timeline.remaining_secs(now));
                let time_col_w = if show_time_remaining {
                    if rem_str.len() > 5 { 46.0 } else { 36.0 }
                } else {
                    0.0
                };

                let bar_y = 53.0f32;
                let bar_h = 2.2f32;
                let bar_left = text_left;
                let bar_right = if show_time_remaining {
                    (text_left + text_w - time_col_w - 6.0).max(bar_left + 30.0)
                } else {
                    text_right
                };

                let track_bg = dc.CreateSolidColorBrush(
                    &if theme.is_light {
                        D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.14 }
                    } else {
                        D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.18 }
                    },
                    None,
                )?;
                let track_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bar_left,
                        top: bar_y - bar_h * 0.5,
                        right: bar_right,
                        bottom: bar_y + bar_h * 0.5,
                    },
                    radiusX: bar_h * 0.5,
                    radiusY: bar_h * 0.5,
                };
                dc.FillRoundedRectangle(&track_rr, &track_bg);

                let fill_w = ((bar_right - bar_left) * progress).max(if progress > 0.005 {
                    bar_h
                } else {
                    0.0
                });
                if fill_w > 0.0 {
                    let fill_stops = if track.is_playing {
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
                            D2D1_GRADIENT_STOP {
                                position: 0.0,
                                color: start_c,
                            },
                            D2D1_GRADIENT_STOP {
                                position: 1.0,
                                color: D2D1_COLOR_F {
                                    r: accent.r,
                                    g: accent.g,
                                    b: accent.b,
                                    a: 0.96,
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
                    let fill_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: bar_left,
                            top: bar_y - bar_h * 0.5,
                            right: bar_left + fill_w,
                            bottom: bar_y + bar_h * 0.5,
                        },
                        radiusX: bar_h * 0.5,
                        radiusY: bar_h * 0.5,
                    };
                    dc.FillRoundedRectangle(&fill_rr, &fill_brush);

                    if theme.progress_dot {
                        let head_x = (bar_left + fill_w).clamp(bar_left + 2.0, bar_right - 2.0);
                        let halo = dc.CreateSolidColorBrush(
                            &D2D1_COLOR_F {
                                r: accent.r * 0.5 + 0.5,
                                g: accent.g * 0.5 + 0.5,
                                b: accent.b * 0.5 + 0.5,
                                a: if track.is_playing { 0.30 } else { 0.14 },
                            },
                            None,
                        )?;
                        dc.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: Vector2::new(head_x, bar_y),
                                radiusX: 4.5,
                                radiusY: 4.5,
                            },
                            &halo,
                        );
                        let dot = dc.CreateSolidColorBrush(
                            &theme.primary_color(if track.is_playing { 0.96 } else { 0.62 }),
                            None,
                        )?;
                        dc.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: Vector2::new(head_x, bar_y),
                                radiusX: 2.3,
                                radiusY: 2.3,
                            },
                            &dot,
                        );
                    }
                }

                if show_time_remaining {
                    let time_brush = dc.CreateSolidColorBrush(&theme.secondary_color(0.92), None)?;
                    self.draw_trimmed_text(
                        dc,
                        &rem_str,
                        &self.time_fmt,
                        D2D_RECT_F {
                            left: bar_right + 4.0,
                            top: 45.2,
                            right: text_right,
                            bottom: 59.8,
                        },
                        &time_brush,
                        true,
                        theme.text_shadow_alpha * 0.7,
                    )?;
                }
            }

            // 7. Right-side status indicator (compact) OR interactive Fluent transport buttons.
            if interactive {
                self.draw_interactive_controls(
                    dc,
                    ButtonRects::for_metrics(m),
                    track.is_playing,
                    theme,
                    hovered_btn,
                    pressed_btn,
                )?;
            } else {
                self.draw_status_indicator(dc, m, track.is_playing, accent, theme, anim_secs)?;
            }

            // 8. Crisp 1 physical-pixel top-lit specular glass inner border.
            let px = 1.0 / m.scale;
            let rim_rgb = if theme.is_light { (1.0, 1.0, 1.0) } else { (1.0, 1.0, 1.0) };
            let rim_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: rim_rgb.0,
                        g: rim_rgb.1,
                        b: rim_rgb.2,
                        a: theme.rim_top_alpha,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 0.48,
                    color: D2D1_COLOR_F {
                        r: rim_rgb.0,
                        g: rim_rgb.1,
                        b: rim_rgb.2,
                        a: (theme.rim_top_alpha + theme.rim_bottom_alpha) * 0.38,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: D2D1_COLOR_F {
                        r: rim_rgb.0,
                        g: rim_rgb.1,
                        b: rim_rgb.2,
                        a: theme.rim_bottom_alpha,
                    },
                },
            ];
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
                    top: px * 0.5,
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

    fn draw_album_art(
        &mut self,
        dc: &ID2D1DeviceContext,
        rect: D2D_RECT_F,
        artwork: Option<&DecodedArtwork>,
        accent: AccentColor,
        radius: f32,
        scale: f32,
    ) -> Result<()> {
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };

        unsafe {
            // Subtle contact shadow under album cover.
            let shadow_brush = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.28,
                },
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

                    // Center-crop scale so landscape (e.g. YouTube) and square covers fill cleanly.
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
                // Minimal frosted fallback tile with crisp music note glyph.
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
                    &D2D1_COLOR_F {
                        r: 0.92,
                        g: 0.95,
                        b: 0.99,
                        a: 0.85,
                    },
                    None,
                )?;
                let cx = (rect.left + rect.right) * 0.5;
                let cy = (rect.top + rect.bottom) * 0.5;
                // Minimal beamed double note
                dc.FillEllipse(
                    &windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                        point: Vector2::new(cx - 5.5, cy + 6.5),
                        radiusX: 3.4,
                        radiusY: 2.6,
                    },
                    &glyph_brush,
                );
                dc.FillEllipse(
                    &windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                        point: Vector2::new(cx + 4.5, cy + 4.5),
                        radiusX: 3.4,
                        radiusY: 2.6,
                    },
                    &glyph_brush,
                );
                dc.DrawLine(
                    Vector2::new(cx - 2.4, cy + 6.0),
                    Vector2::new(cx - 2.4, cy - 7.0),
                    &glyph_brush,
                    1.8,
                    Some(&self.round_stroke),
                );
                dc.DrawLine(
                    Vector2::new(cx + 7.6, cy + 4.0),
                    Vector2::new(cx + 7.6, cy - 9.0),
                    &glyph_brush,
                    1.8,
                    Some(&self.round_stroke),
                );
                dc.DrawLine(
                    Vector2::new(cx - 2.4, cy - 7.0),
                    Vector2::new(cx + 7.6, cy - 9.0),
                    &glyph_brush,
                    2.6,
                    Some(&self.round_stroke),
                );
            }

            // Crisp 1px inner sheen around album art.
            let px = 1.0 / scale;
            let border = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.15,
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
                    radiusX: radius - px * 0.5,
                    radiusY: radius - px * 0.5,
                },
                &border,
                px,
                None,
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
                    &D2D1_COLOR_F {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: shadow_alpha,
                    },
                    None,
                )?;
                dc.DrawTextLayout(
                    Vector2::new(rect.left, rect.top + 1.0),
                    &layout,
                    &sh,
                    windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
            dc.DrawTextLayout(
                Vector2::new(rect.left, rect.top),
                &layout,
                brush,
                windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
        Ok(())
    }

    fn draw_status_indicator(
        &self,
        dc: &ID2D1DeviceContext,
        m: LayoutMetrics,
        is_playing: bool,
        accent: AccentColor,
        theme: &Theme,
        anim_secs: f32,
    ) -> Result<()> {
        let cx = m.pill_w_dp - 22.0;
        let cy = m.pill_h_dp * 0.5;

        unsafe {
            if is_playing {
                let bar_w = 2.6f32;
                let spacing = 5.4f32;
                let phases = [0.0f32, 1.9, 3.6];
                let speeds = [5.2f32, 6.4, 4.7];
                let mins = [4.5f32, 6.0, 4.5];
                let maxs = [13.5f32, 18.0, 15.0];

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

                for i in 0..3 {
                    let wave = ((anim_secs * speeds[i] + phases[i]).sin() * 0.5 + 0.5).powf(1.2);
                    let h = mins[i] + (maxs[i] - mins[i]) * wave;
                    let x = cx + (i as f32 - 1.0) * spacing;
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
                for dx in [-3.2f32, 3.2f32] {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: cx + dx - 1.5,
                            top: cy - 6.5,
                            right: cx + dx + 1.5,
                            bottom: cy + 6.5,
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
                let is_pressed = pressed == Some(kind);
                let is_hover = hovered == Some(kind);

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
                        // Left bar + left-pointing triangle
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
                            for dx in [-2.8f32, 2.8f32] {
                                dc.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect: D2D_RECT_F {
                                            left: cx + dx - 1.3,
                                            top: cy - 5.4,
                                            right: cx + dx + 1.3,
                                            bottom: cy + 5.4,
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
                        // Right-pointing triangle + right bar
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

fn create_text_format(
    dwrite: &IDWriteFactory,
    family: PCWSTR,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    size: f32,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
) -> Result<IDWriteTextFormat> {
    unsafe {
        let fmt = dwrite.CreateTextFormat(
            family,
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("en-us"),
        )?;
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
