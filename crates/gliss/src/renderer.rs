use std::time::Instant;

use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_BRUSH_PROPERTIES1, D2D1_BITMAP_PROPERTIES1, D2D1_BUFFER_PRECISION_8BPC_UNORM,
    D2D1_CAP_STYLE_ROUND, D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED, D2D1_COLOR_SPACE_SRGB,
    D2D1_EXTEND_MODE_CLAMP, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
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

use crate::compositor::{LayoutMetrics, PILL_CORNER_RADIUS_DP};
use crate::media::{AccentColor, DecodedArtwork, TrackSnapshot, format_time_remaining};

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
        })
    }

    pub fn invalidate_gpu_cache(&mut self) {
        self.cached_art_hash = 0;
        self.cached_art_bitmap = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        dc: &ID2D1DeviceContext,
        m: LayoutMetrics,
        has_live_backdrop: bool,
        track: &TrackSnapshot,
        dark_tint_alpha: f32,
        show_time_remaining: bool,
        interactive: bool,
        hovered_btn: Option<ControlButton>,
        pressed_btn: Option<ControlButton>,
        anim_secs: f32,
        now: Instant,
    ) -> Result<()> {
        let accent = track
            .artwork
            .as_ref()
            .map(|a| a.accent)
            .unwrap_or_default();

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
                radiusX: PILL_CORNER_RADIUS_DP,
                radiusY: PILL_CORNER_RADIUS_DP,
            };

            // 1. Obsidian frosted glass base tint (opaque fallback if backdrop unavailable).
            let base_alpha = if has_live_backdrop {
                dark_tint_alpha.clamp(0.45, 0.94)
            } else {
                0.93
            };
            let base_brush = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.052,
                    g: 0.058,
                    b: 0.078,
                    a: base_alpha,
                },
                None,
            )?;
            dc.FillRoundedRectangle(&full_rr, &base_brush);

            // 2. Subtle adaptive album-art radial bloom on the left side of the dark glass.
            let aura_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: accent.r,
                        g: accent.g,
                        b: accent.b,
                        a: 0.17,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 0.55,
                    color: D2D1_COLOR_F {
                        r: accent.r,
                        g: accent.g,
                        b: accent.b,
                        a: 0.05,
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

            // 3. Delicate curved top glass sheen.
            let sheen_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.075,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 0.45,
                    color: D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.012,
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

            // 4. Album artwork (48x48 DIP rounded tile with subtle specular border).
            let art_rect = D2D_RECT_F {
                left: 10.0,
                top: 10.0,
                right: 58.0,
                bottom: 58.0,
            };
            self.draw_album_art(dc, art_rect, track.artwork.as_ref(), accent, m.scale)?;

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

            let title_brush = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.96,
                    g: 0.97,
                    b: 0.99,
                    a: 0.98,
                },
                None,
            )?;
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

            let artist_brush = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.65,
                    g: 0.69,
                    b: 0.77,
                    a: 0.92,
                },
                None,
            )?;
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
                let bar_h = 2.6f32;
                let bar_left = text_left;
                let bar_right = if show_time_remaining {
                    (text_left + text_w - time_col_w - 6.0).max(bar_left + 30.0)
                } else {
                    text_right
                };

                let track_bg = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.13,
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
                        [
                            D2D1_GRADIENT_STOP {
                                position: 0.0,
                                color: D2D1_COLOR_F {
                                    r: 0.95,
                                    g: 0.97,
                                    b: 1.0,
                                    a: 0.88,
                                },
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
                        [
                            D2D1_GRADIENT_STOP {
                                position: 0.0,
                                color: D2D1_COLOR_F {
                                    r: 0.72,
                                    g: 0.76,
                                    b: 0.84,
                                    a: 0.45,
                                },
                            },
                            D2D1_GRADIENT_STOP {
                                position: 1.0,
                                color: D2D1_COLOR_F {
                                    r: 0.72,
                                    g: 0.76,
                                    b: 0.84,
                                    a: 0.55,
                                },
                            },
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
                }

                if show_time_remaining {
                    let time_brush = dc.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 0.62,
                            g: 0.66,
                            b: 0.75,
                            a: 0.88,
                        },
                        None,
                    )?;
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
                    )?;
                }
            }

            // 7. Right-side status indicator (compact) OR interactive Fluent transport buttons.
            if interactive {
                self.draw_interactive_controls(
                    dc,
                    ButtonRects::for_metrics(m),
                    track.is_playing,
                    hovered_btn,
                    pressed_btn,
                )?;
            } else {
                self.draw_status_indicator(dc, m, track.is_playing, accent, anim_secs)?;
            }

            // 8. Crisp 1 physical-pixel top-lit specular glass inner border.
            let px = 1.0 / m.scale;
            let rim_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.24,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 0.45,
                    color: D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.09,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.05,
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
                radiusX: PILL_CORNER_RADIUS_DP - px * 0.5,
                radiusY: PILL_CORNER_RADIUS_DP - px * 0.5,
            };
            dc.DrawRoundedRectangle(&rim_rr, &rim_brush, px, None);
        }

        Ok(())
    }

    fn draw_album_art(
        &mut self,
        dc: &ID2D1DeviceContext,
        rect: D2D_RECT_F,
        artwork: Option<&DecodedArtwork>,
        accent: AccentColor,
        scale: f32,
    ) -> Result<()> {
        let radius = 11.0f32;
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
                    a: 0.32,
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
                if self.cached_art_hash != art.hash || self.cached_art_bitmap.is_none() {
                    let props = D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        ..Default::default()
                    };
                    let bmp = dc.CreateBitmap(
                        D2D_SIZE_U {
                            width: art.width,
                            height: art.height,
                        },
                        Some(art.bgra.as_ptr() as *const _),
                        art.width * 4,
                        &props,
                    )?;
                    self.cached_art_bitmap = Some(bmp);
                    self.cached_art_hash = art.hash;
                }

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

    fn draw_trimmed_text(
        &self,
        dc: &ID2D1DeviceContext,
        text: &str,
        fmt: &IDWriteTextFormat,
        rect: D2D_RECT_F,
        brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
        tabular: bool,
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
        anim_secs: f32,
    ) -> Result<()> {
        let cx = m.pill_w_dp - 22.0;
        let cy = m.pill_h_dp * 0.5;

        unsafe {
            if is_playing {
                // Minimal 3-bar living acoustic waveform tinted softly toward album accent.
                let bar_w = 2.6f32;
                let spacing = 5.4f32;
                let phases = [0.0f32, 1.9, 3.6];
                let speeds = [5.2f32, 6.4, 4.7];
                let mins = [4.5f32, 6.0, 4.5];
                let maxs = [13.5f32, 18.0, 15.0];

                let brush = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: accent.r * 0.72 + 0.28,
                        g: accent.g * 0.72 + 0.28,
                        b: accent.b * 0.72 + 0.28,
                        a: 0.92,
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
                // Minimal crisp two-bar Pause glyph.
                let brush = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.80,
                        g: 0.84,
                        b: 0.91,
                        a: 0.72,
                    },
                    None,
                )?;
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
                        &D2D1_COLOR_F {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: bg_alpha,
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
                let fg = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.96,
                        g: 0.97,
                        b: 0.99,
                        a: fg_alpha,
                    },
                    None,
                )?;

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
