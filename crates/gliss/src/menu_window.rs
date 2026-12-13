use std::time::Instant;

use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::Effects::IGraphicsEffectSource;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionDrawingSurface, CompositionEffectBrush, CompositionEffectSourceParameter,
    CompositionGraphicsDevice, CompositionRoundedRectangleGeometry, Compositor, ContainerVisual,
    SpriteVisual,
};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_BRUSH_PROPERTIES1, D2D1_BITMAP_PROPERTIES1, D2D1_BUFFER_PRECISION_8BPC_UNORM,
    D2D1_CAP_STYLE_ROUND, D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED, D2D1_COLOR_SPACE_SRGB,
    D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
    D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES1, ID2D1Bitmap1, ID2D1DeviceContext,
    ID2D1Factory1, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_RANGE,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTypography,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::System::WinRT::Composition::{
    ICompositorDesktopInterop, ICompositionDrawingSurfaceInterop,
};
use windows_core::{Interface, PCWSTR, Result, h, w};
use windows_numerics::{Matrix3x2, Vector2, Vector3};

use crate::blur_effect::GaussianBlurEffect;
use crate::config::Config;
use crate::media::{AccentColor, DecodedArtwork, TrackSnapshot, format_time_remaining};
use crate::monitor::TargetMonitor;

pub const MENU_W_DP: f32 = 368.0;
pub const MENU_H_DP: f32 = 446.0;
pub const MENU_SHADOW_PAD_DP: f32 = 24.0;
pub const MENU_CORNER_RADIUS_DP: f32 = 20.0;
pub const TITLEBAR_H_DP: f32 = 42.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuHit {
    TitleDrag,
    BtnMinimize,
    BtnClose,
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    ToggleSpotifyOnly,
    ToggleClickThrough,
    ToggleTimeRemaining,
    TogglePaused,
    ToggleAutostart,
    ActionPreview,
    ActionOpenConfig,
    ActionQuit,
}

#[derive(Debug, Clone, Copy)]
pub struct MenuMetrics {
    pub dpi: u32,
    pub scale: f32,
    pub host_w_px: f32,
    pub host_h_px: f32,
    pub card_w_px: f32,
    pub card_h_px: f32,
    pub pad_px: f32,
}

impl MenuMetrics {
    pub fn compute(dpi: u32) -> Self {
        let scale = (dpi as f32 / 96.0).max(1.0);
        let pad_px = (MENU_SHADOW_PAD_DP * scale).round();
        let card_w_px = (MENU_W_DP * scale).round();
        let card_h_px = (MENU_H_DP * scale).round();
        Self {
            dpi,
            scale,
            host_w_px: card_w_px + pad_px * 2.0,
            host_h_px: card_h_px + pad_px * 2.0,
            card_w_px,
            card_h_px,
            pad_px,
        }
    }

    pub fn centered_rect(&self, mon: TargetMonitor) -> RECT {
        let w = self.host_w_px.round() as i32;
        let h = self.host_h_px.round() as i32;
        let left = mon.work_rect.left + ((mon.work_rect.right - mon.work_rect.left) - w) / 2;
        let top = mon.work_rect.top + ((mon.work_rect.bottom - mon.work_rect.top) - h) / 2;
        RECT {
            left,
            top,
            right: left + w,
            bottom: top + h,
        }
    }
}

pub struct MenuWindowRenderer {
    compositor: Compositor,
    _target: DesktopWindowTarget,
    d2d_factory: ID2D1Factory1,
    dwrite: IDWriteFactory,

    host_root: ContainerVisual,
    shadow_visual: SpriteVisual,
    shadow_surface: CompositionDrawingSurface,
    glass_container: ContainerVisual,
    clip_geometry: CompositionRoundedRectangleGeometry,
    backdrop_visual: SpriteVisual,
    backdrop_brush: Option<CompositionEffectBrush>,
    ui_visual: SpriteVisual,
    ui_surface: CompositionDrawingSurface,

    titlebar_fmt: IDWriteTextFormat,
    badge_fmt: IDWriteTextFormat,
    track_title_fmt: IDWriteTextFormat,
    track_artist_fmt: IDWriteTextFormat,
    time_fmt: IDWriteTextFormat,
    row_title_fmt: IDWriteTextFormat,
    row_sub_fmt: IDWriteTextFormat,
    btn_fmt: IDWriteTextFormat,
    tabular_typo: IDWriteTypography,
    round_stroke: ID2D1StrokeStyle,

    cached_art_hash: u64,
    cached_art_bitmap: Option<ID2D1Bitmap1>,

    pub has_live_backdrop: bool,
    pub metrics: MenuMetrics,
    blur_radius: f32,
}

impl MenuWindowRenderer {
    pub fn new(
        hwnd: HWND,
        compositor: Compositor,
        graphics_device: &CompositionGraphicsDevice,
        d2d_factory: ID2D1Factory1,
        dpi: u32,
        blur_radius: f32,
    ) -> Result<Self> {
        let metrics = MenuMetrics::compute(dpi);
        let desktop_interop: ICompositorDesktopInterop = compositor.cast()?;
        let target = unsafe { desktop_interop.CreateDesktopWindowTarget(hwnd, true)? };

        let host_root = compositor.CreateContainerVisual()?;
        host_root.SetSize(Vector2::new(metrics.host_w_px, metrics.host_h_px))?;
        target.SetRoot(&host_root)?;

        // Soft ambient drop shadow behind the glass card
        let shadow_surface = graphics_device.CreateDrawingSurface(
            windows::Foundation::Size {
                Width: metrics.host_w_px,
                Height: metrics.host_h_px,
            },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        let shadow_brush = compositor.CreateSurfaceBrushWithSurface(&shadow_surface)?;
        let shadow_visual = compositor.CreateSpriteVisual()?;
        shadow_visual.SetSize(Vector2::new(metrics.host_w_px, metrics.host_h_px))?;
        shadow_visual.SetBrush(&shadow_brush)?;
        host_root.Children()?.InsertAtTop(&shadow_visual)?;

        // Rounded frosted glass card container
        let glass_container = compositor.CreateContainerVisual()?;
        glass_container.SetSize(Vector2::new(metrics.card_w_px, metrics.card_h_px))?;
        glass_container.SetOffset(Vector3::new(metrics.pad_px, metrics.pad_px, 0.0))?;

        let clip_geometry = compositor.CreateRoundedRectangleGeometry()?;
        clip_geometry.SetSize(Vector2::new(metrics.card_w_px, metrics.card_h_px))?;
        let r_px = MENU_CORNER_RADIUS_DP * metrics.scale;
        clip_geometry.SetCornerRadius(Vector2::new(r_px, r_px))?;
        let clip = compositor.CreateGeometricClipWithGeometry(&clip_geometry)?;
        glass_container.SetClip(&clip)?;
        host_root.Children()?.InsertAtTop(&glass_container)?;

        // Live desktop Gaussian blur backdrop
        let backdrop_visual = compositor.CreateSpriteVisual()?;
        backdrop_visual.SetSize(Vector2::new(metrics.card_w_px, metrics.card_h_px))?;
        let backdrop_brush = create_blur_brush(&compositor, (blur_radius + 4.0) * metrics.scale);
        let has_live_backdrop = if let Some(ref b) = backdrop_brush {
            backdrop_visual.SetBrush(b).is_ok()
        } else {
            false
        };
        glass_container.Children()?.InsertAtTop(&backdrop_visual)?;

        // Hardware Direct2D UI surface
        let ui_surface = graphics_device.CreateDrawingSurface(
            windows::Foundation::Size {
                Width: metrics.card_w_px,
                Height: metrics.card_h_px,
            },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        let ui_brush = compositor.CreateSurfaceBrushWithSurface(&ui_surface)?;
        let ui_visual = compositor.CreateSpriteVisual()?;
        ui_visual.SetSize(Vector2::new(metrics.card_w_px, metrics.card_h_px))?;
        ui_visual.SetBrush(&ui_brush)?;
        glass_container.Children()?.InsertAtTop(&ui_visual)?;

        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let titlebar_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Display"),
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            13.5,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let badge_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Text"),
            DWRITE_FONT_WEIGHT_NORMAL,
            10.0,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )?;
        let track_title_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Display"),
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            13.5,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let track_artist_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Text"),
            DWRITE_FONT_WEIGHT_NORMAL,
            11.4,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let time_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Text"),
            DWRITE_FONT_WEIGHT_NORMAL,
            10.2,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        )?;
        let row_title_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Text"),
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            12.4,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let row_sub_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Text"),
            DWRITE_FONT_WEIGHT_NORMAL,
            10.6,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let btn_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Text"),
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            12.0,
            DWRITE_TEXT_ALIGNMENT_CENTER,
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

        let this = Self {
            compositor,
            _target: target,
            d2d_factory,
            dwrite,
            host_root,
            shadow_visual,
            shadow_surface,
            glass_container,
            clip_geometry,
            backdrop_visual,
            backdrop_brush,
            ui_visual,
            ui_surface,
            titlebar_fmt,
            badge_fmt,
            track_title_fmt,
            track_artist_fmt,
            time_fmt,
            row_title_fmt,
            row_sub_fmt,
            btn_fmt,
            tabular_typo,
            round_stroke,
            cached_art_hash: 0,
            cached_art_bitmap: None,
            has_live_backdrop,
            metrics,
            blur_radius,
        };
        let _ = this.redraw_shadow();
        Ok(this)
    }

    pub fn invalidate_gpu_cache(&mut self) {
        self.cached_art_hash = 0;
        self.cached_art_bitmap = None;
    }

    pub fn update_dpi(&mut self, dpi: u32, blur_radius: f32) -> Result<()> {
        if self.metrics.dpi == dpi && (self.blur_radius - blur_radius).abs() < 0.25 {
            return Ok(());
        }
        self.metrics = MenuMetrics::compute(dpi);
        self.blur_radius = blur_radius;
        let m = self.metrics;

        self.host_root.SetSize(Vector2::new(m.host_w_px, m.host_h_px))?;
        self.shadow_surface.Resize(windows::Graphics::SizeInt32 {
            Width: m.host_w_px as i32,
            Height: m.host_h_px as i32,
        })?;
        self.shadow_visual
            .SetSize(Vector2::new(m.host_w_px, m.host_h_px))?;

        self.glass_container
            .SetSize(Vector2::new(m.card_w_px, m.card_h_px))?;
        self.glass_container
            .SetOffset(Vector3::new(m.pad_px, m.pad_px, 0.0))?;
        self.clip_geometry
            .SetSize(Vector2::new(m.card_w_px, m.card_h_px))?;
        let r = MENU_CORNER_RADIUS_DP * m.scale;
        self.clip_geometry.SetCornerRadius(Vector2::new(r, r))?;

        self.backdrop_visual
            .SetSize(Vector2::new(m.card_w_px, m.card_h_px))?;
        self.backdrop_brush = create_blur_brush(&self.compositor, (blur_radius + 4.0) * m.scale);
        self.has_live_backdrop = if let Some(ref b) = self.backdrop_brush {
            self.backdrop_visual.SetBrush(b).is_ok()
        } else {
            false
        };

        self.ui_surface.Resize(windows::Graphics::SizeInt32 {
            Width: m.card_w_px as i32,
            Height: m.card_h_px as i32,
        })?;
        self.ui_visual
            .SetSize(Vector2::new(m.card_w_px, m.card_h_px))?;
        let _ = self.redraw_shadow();
        Ok(())
    }

    /// Converts client-pixel coordinates to card-local DIP coordinates.
    pub fn client_to_card_dp(&self, cx: i32, cy: i32) -> Option<(f32, f32)> {
        let x = (cx as f32 - self.metrics.pad_px) / self.metrics.scale;
        let y = (cy as f32 - self.metrics.pad_px) / self.metrics.scale;
        if (0.0..=MENU_W_DP).contains(&x) && (0.0..=MENU_H_DP).contains(&y) {
            Some((x, y))
        } else {
            None
        }
    }

    pub fn hit_test_card_dp(x: f32, y: f32) -> Option<MenuHit> {
        if hit(rect_close(), x, y) {
            return Some(MenuHit::BtnClose);
        }
        if hit(rect_minimize(), x, y) {
            return Some(MenuHit::BtnMinimize);
        }
        if y <= TITLEBAR_H_DP {
            return Some(MenuHit::TitleDrag);
        }
        if hit(rect_media_prev(), x, y) {
            return Some(MenuHit::MediaPrev);
        }
        if hit(rect_media_play(), x, y) {
            return Some(MenuHit::MediaPlayPause);
        }
        if hit(rect_media_next(), x, y) {
            return Some(MenuHit::MediaNext);
        }
        for (idx, zone) in [
            MenuHit::ToggleSpotifyOnly,
            MenuHit::ToggleClickThrough,
            MenuHit::ToggleTimeRemaining,
            MenuHit::TogglePaused,
            MenuHit::ToggleAutostart,
        ]
        .into_iter()
        .enumerate()
        {
            if hit(rect_toggle_row(idx), x, y) {
                return Some(zone);
            }
        }
        if hit(rect_btn_preview(), x, y) {
            return Some(MenuHit::ActionPreview);
        }
        if hit(rect_btn_config(), x, y) {
            return Some(MenuHit::ActionOpenConfig);
        }
        if hit(rect_btn_quit(), x, y) {
            return Some(MenuHit::ActionQuit);
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        track: Option<&TrackSnapshot>,
        config: &Config,
        autostart_on: bool,
        hovered: Option<MenuHit>,
        pressed: Option<MenuHit>,
        now: Instant,
    ) -> Result<()> {
        let interop: ICompositionDrawingSurfaceInterop = self.ui_surface.cast()?;
        let mut offset = POINT::default();
        let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
        unsafe {
            let dpi = self.metrics.dpi as f32;
            dc.SetDpi(dpi, dpi);
            let s = self.metrics.scale;
            dc.SetTransform(&Matrix3x2::translation(
                offset.x as f32 / s,
                offset.y as f32 / s,
            ));
        }

        let res = self.draw_contents(&dc, track, config, autostart_on, hovered, pressed, now);
        unsafe {
            let _ = interop.EndDraw();
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_contents(
        &mut self,
        dc: &ID2D1DeviceContext,
        track: Option<&TrackSnapshot>,
        config: &Config,
        autostart_on: bool,
        hovered: Option<MenuHit>,
        pressed: Option<MenuHit>,
        now: Instant,
    ) -> Result<()> {
        let accent = track
            .and_then(|t| t.artwork.as_ref().map(|a| a.accent))
            .unwrap_or_default();
        let m = self.metrics;

        unsafe {
            dc.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            let card_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: MENU_W_DP,
                    bottom: MENU_H_DP,
                },
                radiusX: MENU_CORNER_RADIUS_DP,
                radiusY: MENU_CORNER_RADIUS_DP,
            };

            // 1. Deep smoked obsidian frosted glass fill
            let base_alpha = if self.has_live_backdrop {
                (config.dark_tint_alpha + 0.06).clamp(0.58, 0.90)
            } else {
                0.95
            };
            let base = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.050,
                    g: 0.056,
                    b: 0.075,
                    a: base_alpha,
                },
                None,
            )?;
            dc.FillRoundedRectangle(&card_rr, &base);

            // 2. Subtle ambient top-left accent aura bleeding gently through the frosted glass
            let aura_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: accent.r,
                        g: accent.g,
                        b: accent.b,
                        a: 0.14,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 0.55,
                    color: D2D1_COLOR_F {
                        r: accent.r,
                        g: accent.g,
                        b: accent.b,
                        a: 0.035,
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
                    center: Vector2::new(72.0, 88.0),
                    gradientOriginOffset: Vector2::new(0.0, 0.0),
                    radiusX: 220.0,
                    radiusY: 160.0,
                },
                None,
                &aura_col,
            )?;
            dc.FillRoundedRectangle(&card_rr, &aura_brush);

            // 3. Delicate curved top glass sheen
            let sheen_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.068,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 0.25,
                    color: D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.010,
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
                    endPoint: Vector2::new(0.0, MENU_H_DP),
                },
                None,
                &sheen_col,
            )?;
            dc.FillRoundedRectangle(&card_rr, &sheen_brush);

            // 4. Custom Frameless Dark-Glass Title Bar
            self.draw_titlebar(dc, accent, hovered, pressed)?;

            // 5. Live Now Playing Glass Card
            self.draw_now_playing_card(dc, track, accent, hovered, pressed, now, m.scale)?;

            // 6. Frosted Toggle Settings Card
            self.draw_settings_card(dc, config, autostart_on, accent, hovered)?;

            // 7. Frosted Footer Action Row
            self.draw_footer(dc, accent, hovered, pressed)?;

            // 8. Crisp 1px top-lit specular outer glass rim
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
                    endPoint: Vector2::new(0.0, MENU_H_DP),
                },
                None,
                &rim_col,
            )?;
            dc.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: px * 0.5,
                        top: px * 0.5,
                        right: MENU_W_DP - px * 0.5,
                        bottom: MENU_H_DP - px * 0.5,
                    },
                    radiusX: MENU_CORNER_RADIUS_DP - px * 0.5,
                    radiusY: MENU_CORNER_RADIUS_DP - px * 0.5,
                },
                &rim_brush,
                px,
                None,
            );
        }

        Ok(())
    }

    fn draw_titlebar(
        &self,
        dc: &ID2D1DeviceContext,
        accent: AccentColor,
        hovered: Option<MenuHit>,
        pressed: Option<MenuHit>,
    ) -> Result<()> {
        unsafe {
            // Tiny frosted 3-bar Gliss emblem
            let bar_fg = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: accent.r * 0.65 + 0.35,
                    g: accent.g * 0.65 + 0.35,
                    b: accent.b * 0.65 + 0.35,
                    a: 0.96,
                },
                None,
            )?;
            let cx = 24.0f32;
            let cy = 22.0f32;
            for (dx, hh) in [(-4.2f32, 3.6f32), (0.0, 6.2), (4.2, 4.6)] {
                dc.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: cx + dx - 1.2,
                            top: cy - hh,
                            right: cx + dx + 1.2,
                            bottom: cy + hh,
                        },
                        radiusX: 1.2,
                        radiusY: 1.2,
                    },
                    &bar_fg,
                );
            }

            let white = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.96,
                    g: 0.97,
                    b: 0.99,
                    a: 0.96,
                },
                None,
            )?;
            self.draw_text(
                dc,
                "Gliss",
                &self.titlebar_fmt,
                D2D_RECT_F {
                    left: 38.0,
                    top: 10.0,
                    right: 84.0,
                    bottom: 34.0,
                },
                &white,
                false,
            )?;

            // Subtle frosted version pill
            let pill_bg = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.06,
                },
                None,
            )?;
            let pill_rim = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.10,
                },
                None,
            )?;
            let badge_rect = D2D_RECT_F {
                left: 76.0,
                top: 14.0,
                right: 116.0,
                bottom: 30.0,
            };
            let badge_rr = D2D1_ROUNDED_RECT {
                rect: badge_rect,
                radiusX: 8.0,
                radiusY: 8.0,
            };
            dc.FillRoundedRectangle(&badge_rr, &pill_bg);
            dc.DrawRoundedRectangle(&badge_rr, &pill_rim, 0.8, None);
            let muted = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.68,
                    g: 0.72,
                    b: 0.80,
                    a: 0.88,
                },
                None,
            )?;
            self.draw_text(
                dc,
                concat!("v", env!("CARGO_PKG_VERSION")),
                &self.badge_fmt,
                badge_rect,
                &muted,
                false,
            )?;

            // Custom dark-glass Minimize & Close buttons
            for (kind, r, is_close) in [
                (MenuHit::BtnMinimize, rect_minimize(), false),
                (MenuHit::BtnClose, rect_close(), true),
            ] {
                let hov = hovered == Some(kind);
                let prs = pressed == Some(kind);
                if hov || prs {
                    let bg_col = if is_close {
                        D2D1_COLOR_F {
                            r: 0.85,
                            g: 0.25,
                            b: 0.28,
                            a: if prs { 0.42 } else { 0.28 },
                        }
                    } else {
                        D2D1_COLOR_F {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: if prs { 0.16 } else { 0.10 },
                        }
                    };
                    let bg = dc.CreateSolidColorBrush(&bg_col, None)?;
                    dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: r,
                            radiusX: 8.0,
                            radiusY: 8.0,
                        },
                        &bg,
                    );
                }
                let glyph = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.94,
                        g: 0.96,
                        b: 0.99,
                        a: if hov || prs { 0.98 } else { 0.66 },
                    },
                    None,
                )?;
                let gx = (r.left + r.right) * 0.5;
                let gy = (r.top + r.bottom) * 0.5;
                if is_close {
                    dc.DrawLine(
                        Vector2::new(gx - 4.0, gy - 4.0),
                        Vector2::new(gx + 4.0, gy + 4.0),
                        &glyph,
                        1.35,
                        Some(&self.round_stroke),
                    );
                    dc.DrawLine(
                        Vector2::new(gx + 4.0, gy - 4.0),
                        Vector2::new(gx - 4.0, gy + 4.0),
                        &glyph,
                        1.35,
                        Some(&self.round_stroke),
                    );
                } else {
                    dc.DrawLine(
                        Vector2::new(gx - 4.5, gy),
                        Vector2::new(gx + 4.5, gy),
                        &glyph,
                        1.35,
                        Some(&self.round_stroke),
                    );
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_now_playing_card(
        &mut self,
        dc: &ID2D1DeviceContext,
        track: Option<&TrackSnapshot>,
        accent: AccentColor,
        hovered: Option<MenuHit>,
        pressed: Option<MenuHit>,
        now: Instant,
        scale: f32,
    ) -> Result<()> {
        let card = D2D_RECT_F {
            left: 14.0,
            top: 46.0,
            right: MENU_W_DP - 14.0,
            bottom: 132.0,
        };
        let rr = D2D1_ROUNDED_RECT {
            rect: card,
            radiusX: 14.0,
            radiusY: 14.0,
        };

        unsafe {
            let bg = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.045,
                },
                None,
            )?;
            let rim = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.095,
                },
                None,
            )?;
            dc.FillRoundedRectangle(&rr, &bg);
            dc.DrawRoundedRectangle(&rr, &rim, 1.0 / scale, None);

            // Album art tile
            let art_r = D2D_RECT_F {
                left: card.left + 11.0,
                top: card.top + 11.0,
                right: card.left + 65.0,
                bottom: card.top + 65.0,
            };
            self.draw_art(dc, art_r, track.and_then(|t| t.artwork.as_ref()), accent, scale)?;

            let text_left = art_r.right + 12.0;
            let text_right = card.right - 12.0;

            let white = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.96,
                    g: 0.97,
                    b: 0.99,
                    a: 0.98,
                },
                None,
            )?;
            let muted = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.65,
                    g: 0.70,
                    b: 0.78,
                    a: 0.90,
                },
                None,
            )?;

            let title = track
                .map(|t| t.title.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("Nothing Playing");
            let artist = match track {
                Some(t) if !t.is_playing && !t.artist.is_empty() => format!("{} · Paused", t.artist),
                Some(t) if !t.artist.is_empty() => t.artist.clone(),
                Some(t) if !t.is_playing => "Paused".to_string(),
                _ => "Play a track in Spotify to trigger Gliss".to_string(),
            };

            self.draw_text(
                dc,
                title,
                &self.track_title_fmt,
                D2D_RECT_F {
                    left: text_left,
                    top: card.top + 10.0,
                    right: rect_media_prev().left - 6.0,
                    bottom: card.top + 29.0,
                },
                &white,
                false,
            )?;
            self.draw_text(
                dc,
                &artist,
                &self.track_artist_fmt,
                D2D_RECT_F {
                    left: text_left,
                    top: card.top + 28.0,
                    right: rect_media_prev().left - 6.0,
                    bottom: card.top + 44.0,
                },
                &muted,
                false,
            )?;

            // Compact inline transport buttons on right side of Now Playing card
            let is_playing = track.map(|t| t.is_playing).unwrap_or(false);
            for (kind, r) in [
                (MenuHit::MediaPrev, rect_media_prev()),
                (MenuHit::MediaPlayPause, rect_media_play()),
                (MenuHit::MediaNext, rect_media_next()),
            ] {
                let hov = hovered == Some(kind);
                let prs = pressed == Some(kind);
                if hov || prs {
                    let hbg = dc.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: if prs { 0.20 } else { 0.11 },
                        },
                        None,
                    )?;
                    dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: r,
                            radiusX: 7.0,
                            radiusY: 7.0,
                        },
                        &hbg,
                    );
                }
                let fg = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.96,
                        g: 0.97,
                        b: 0.99,
                        a: if hov || kind == MenuHit::MediaPlayPause { 0.96 } else { 0.76 },
                    },
                    None,
                )?;
                let cx = (r.left + r.right) * 0.5;
                let cy = (r.top + r.bottom) * 0.5;
                match kind {
                    MenuHit::MediaPrev => {
                        dc.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: cx - 4.6,
                                    top: cy - 4.0,
                                    right: cx - 3.2,
                                    bottom: cy + 4.0,
                                },
                                radiusX: 0.7,
                                radiusY: 0.7,
                            },
                            &fg,
                        );
                        self.fill_tri(
                            dc,
                            Vector2::new(cx - 2.3, cy),
                            Vector2::new(cx + 4.2, cy - 4.2),
                            Vector2::new(cx + 4.2, cy + 4.2),
                            &fg,
                        )?;
                    }
                    MenuHit::MediaPlayPause => {
                        if is_playing {
                            let ix = cx.round();
                            let iy = cy.round();
                            for dx in [-3.0f32, 3.0f32] {
                                dc.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect: D2D_RECT_F {
                                            left: ix + dx - 1.25,
                                            top: iy - 5.0,
                                            right: ix + dx + 1.25,
                                            bottom: iy + 5.0,
                                        },
                                        radiusX: 1.0,
                                        radiusY: 1.0,
                                    },
                                    &fg,
                                );
                            }
                        } else {
                            self.fill_tri(
                                dc,
                                Vector2::new(cx - 3.0, cy - 4.8),
                                Vector2::new(cx + 4.6, cy),
                                Vector2::new(cx - 3.0, cy + 4.8),
                                &fg,
                            )?;
                        }
                    }
                    MenuHit::MediaNext => {
                        self.fill_tri(
                            dc,
                            Vector2::new(cx - 4.2, cy - 4.2),
                            Vector2::new(cx + 2.3, cy),
                            Vector2::new(cx - 4.2, cy + 4.2),
                            &fg,
                        )?;
                        dc.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: cx + 3.2,
                                    top: cy - 4.0,
                                    right: cx + 4.6,
                                    bottom: cy + 4.0,
                                },
                                radiusX: 0.7,
                                radiusY: 0.7,
                            },
                            &fg,
                        );
                    }
                    _ => {}
                }
            }

            // Micro timeline inside Now Playing card
            let bar_y = card.bottom - 14.0;
            let bar_h = 2.6f32;
            let has_tl = track.map(|t| t.timeline.has_duration()).unwrap_or(false);
            let rem_str = if let Some(t) = track && has_tl {
                format_time_remaining(t.timeline.remaining_secs(now))
            } else {
                String::new()
            };
            let bar_right = if has_tl { text_right - 40.0 } else { text_right };

            let track_bg = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.12,
                },
                None,
            )?;
            dc.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: text_left,
                        top: bar_y - bar_h * 0.5,
                        right: bar_right,
                        bottom: bar_y + bar_h * 0.5,
                    },
                    radiusX: bar_h * 0.5,
                    radiusY: bar_h * 0.5,
                },
                &track_bg,
            );

            if let Some(t) = track && has_tl {
                let p = t.timeline.progress(now);
                let fw = ((bar_right - text_left) * p).max(if p > 0.005 { bar_h } else { 0.0 });
                if fw > 0.0 {
                    let fill = dc.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: accent.r * 0.8 + 0.2,
                            g: accent.g * 0.8 + 0.2,
                            b: accent.b * 0.8 + 0.2,
                            a: if t.is_playing { 0.94 } else { 0.45 },
                        },
                        None,
                    )?;
                    dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: text_left,
                                top: bar_y - bar_h * 0.5,
                                right: text_left + fw,
                                bottom: bar_y + bar_h * 0.5,
                            },
                            radiusX: bar_h * 0.5,
                            radiusY: bar_h * 0.5,
                        },
                        &fill,
                    );
                }
                self.draw_text(
                    dc,
                    &rem_str,
                    &self.time_fmt,
                    D2D_RECT_F {
                        left: bar_right + 4.0,
                        top: bar_y - 7.5,
                        right: text_right,
                        bottom: bar_y + 7.0,
                    },
                    &muted,
                    true,
                )?;
            }
        }
        Ok(())
    }

    fn draw_settings_card(
        &self,
        dc: &ID2D1DeviceContext,
        config: &Config,
        autostart_on: bool,
        accent: AccentColor,
        hovered: Option<MenuHit>,
    ) -> Result<()> {
        let card = D2D_RECT_F {
            left: 14.0,
            top: 144.0,
            right: MENU_W_DP - 14.0,
            bottom: 384.0,
        };
        let rr = D2D1_ROUNDED_RECT {
            rect: card,
            radiusX: 14.0,
            radiusY: 14.0,
        };

        let rows = [
            (
                MenuHit::ToggleSpotifyOnly,
                "Spotify Only",
                "Off allows all Windows media sessions",
                config.spotify_only,
            ),
            (
                MenuHit::ToggleClickThrough,
                "Click-Through Overlay",
                "Off reveals Prev / Play / Next buttons on pill",
                config.click_through,
            ),
            (
                MenuHit::ToggleTimeRemaining,
                "Show Time Remaining",
                "Display live countdown beside progress bar",
                config.show_time_remaining,
            ),
            (
                MenuHit::TogglePaused,
                "Pause Fly-Ins",
                "Temporarily silence desktop notifications",
                config.paused,
            ),
            (
                MenuHit::ToggleAutostart,
                "Start with Windows",
                "Launch quietly in your system tray at login",
                autostart_on,
            ),
        ];

        unsafe {
            let bg = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.036,
                },
                None,
            )?;
            let rim = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.085,
                },
                None,
            )?;
            dc.FillRoundedRectangle(&rr, &bg);
            dc.DrawRoundedRectangle(&rr, &rim, 1.0 / self.metrics.scale, None);

            let white = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.95,
                    g: 0.96,
                    b: 0.99,
                    a: 0.96,
                },
                None,
            )?;
            let sub = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.62,
                    g: 0.67,
                    b: 0.76,
                    a: 0.86,
                },
                None,
            )?;
            let div = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.06,
                },
                None,
            )?;

            for (idx, (kind, title, desc, checked)) in rows.into_iter().enumerate() {
                let r = rect_toggle_row(idx);
                if hovered == Some(kind) {
                    let hbg = dc.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 0.055,
                        },
                        None,
                    )?;
                    dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: r.left + 4.0,
                                top: r.top + 2.0,
                                right: r.right - 4.0,
                                bottom: r.bottom - 2.0,
                            },
                            radiusX: 10.0,
                            radiusY: 10.0,
                        },
                        &hbg,
                    );
                }

                self.draw_text(
                    dc,
                    title,
                    &self.row_title_fmt,
                    D2D_RECT_F {
                        left: r.left + 14.0,
                        top: r.top + 7.0,
                        right: r.right - 64.0,
                        bottom: r.top + 24.0,
                    },
                    &white,
                    false,
                )?;
                self.draw_text(
                    dc,
                    desc,
                    &self.row_sub_fmt,
                    D2D_RECT_F {
                        left: r.left + 14.0,
                        top: r.top + 24.0,
                        right: r.right - 64.0,
                        bottom: r.top + 40.0,
                    },
                    &sub,
                    false,
                )?;

                // Native Windows 11 Fluent 2 pill toggle switch
                let sw_w = 36.0f32;
                let sw_h = 20.0f32;
                let sw_r = D2D_RECT_F {
                    left: r.right - 14.0 - sw_w,
                    top: (r.top + r.bottom) * 0.5 - sw_h * 0.5,
                    right: r.right - 14.0,
                    bottom: (r.top + r.bottom) * 0.5 + sw_h * 0.5,
                };
                let sw_rr = D2D1_ROUNDED_RECT {
                    rect: sw_r,
                    radiusX: sw_h * 0.5,
                    radiusY: sw_h * 0.5,
                };

                if checked {
                    // Blend album accent with Gliss signature emerald so ON state always reads clearly even on B&W covers.
                    let max_c = accent.r.max(accent.g).max(accent.b);
                    let min_c = accent.r.min(accent.g).min(accent.b);
                    let sat = if max_c > 1e-3 { (max_c - min_c) / max_c } else { 0.0 };
                    let (tr, tg, tb) = if sat < 0.22 {
                        (0.30, 0.80, 0.60)
                    } else {
                        (accent.r * 0.88, accent.g * 0.88, accent.b * 0.88)
                    };
                    let on_bg = dc.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: tr,
                            g: tg,
                            b: tb,
                            a: 0.94,
                        },
                        None,
                    )?;
                    dc.FillRoundedRectangle(&sw_rr, &on_bg);
                    let knob = dc.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 0.05,
                            g: 0.07,
                            b: 0.09,
                            a: 0.98,
                        },
                        None,
                    )?;
                    dc.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: Vector2::new(sw_r.right - 10.0, (sw_r.top + sw_r.bottom) * 0.5),
                            radiusX: 6.2,
                            radiusY: 6.2,
                        },
                        &knob,
                    );
                } else {
                    let off_bg = dc.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 0.07,
                        },
                        None,
                    )?;
                    let off_rim = dc.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 0.24,
                        },
                        None,
                    )?;
                    dc.FillRoundedRectangle(&sw_rr, &off_bg);
                    dc.DrawRoundedRectangle(&sw_rr, &off_rim, 1.0, None);
                    let knob = dc.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 0.80,
                            g: 0.84,
                            b: 0.91,
                            a: 0.86,
                        },
                        None,
                    )?;
                    dc.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: Vector2::new(sw_r.left + 10.0, (sw_r.top + sw_r.bottom) * 0.5),
                            radiusX: 5.8,
                            radiusY: 5.8,
                        },
                        &knob,
                    );
                }

                if idx < 4 {
                    dc.DrawLine(
                        Vector2::new(card.left + 14.0, r.bottom),
                        Vector2::new(card.right - 14.0, r.bottom),
                        &div,
                        1.0 / self.metrics.scale,
                        None,
                    );
                }
            }
        }

        Ok(())
    }

    fn draw_footer(
        &self,
        dc: &ID2D1DeviceContext,
        accent: AccentColor,
        hovered: Option<MenuHit>,
        pressed: Option<MenuHit>,
    ) -> Result<()> {
        let buttons = [
            (MenuHit::ActionPreview, rect_btn_preview(), "Preview Fly-In", true),
            (MenuHit::ActionOpenConfig, rect_btn_config(), "Config", false),
            (MenuHit::ActionQuit, rect_btn_quit(), "Quit", false),
        ];

        unsafe {
            for (kind, r, label, primary) in buttons {
                let hov = hovered == Some(kind);
                let prs = pressed == Some(kind);
                let rr = D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: 10.0,
                    radiusY: 10.0,
                };

                let (bg_col, rim_col, fg_col) = if primary {
                    let a = if prs {
                        0.32
                    } else if hov {
                        0.26
                    } else {
                        0.19
                    };
                    (
                        D2D1_COLOR_F {
                            r: accent.r,
                            g: accent.g,
                            b: accent.b,
                            a,
                        },
                        D2D1_COLOR_F {
                            r: accent.r * 0.7 + 0.3,
                            g: accent.g * 0.7 + 0.3,
                            b: accent.b * 0.7 + 0.3,
                            a: 0.38,
                        },
                        D2D1_COLOR_F {
                            r: 0.96,
                            g: 0.98,
                            b: 1.0,
                            a: 0.98,
                        },
                    )
                } else {
                    let a = if prs {
                        0.14
                    } else if hov {
                        0.10
                    } else {
                        0.055
                    };
                    (
                        D2D1_COLOR_F {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a,
                        },
                        D2D1_COLOR_F {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 0.11,
                        },
                        D2D1_COLOR_F {
                            r: 0.88,
                            g: 0.91,
                            b: 0.96,
                            a: 0.92,
                        },
                    )
                };

                let bg = dc.CreateSolidColorBrush(&bg_col, None)?;
                let rim = dc.CreateSolidColorBrush(&rim_col, None)?;
                let fg = dc.CreateSolidColorBrush(&fg_col, None)?;
                dc.FillRoundedRectangle(&rr, &bg);
                dc.DrawRoundedRectangle(&rr, &rim, 1.0 / self.metrics.scale, None);
                self.draw_text(dc, label, &self.btn_fmt, r, &fg, false)?;
            }
        }
        Ok(())
    }

    fn draw_art(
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
                    let brush = dc.CreateBitmapBrush(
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
                    let cs = (dst_w / src_w).max(dst_h / src_h);
                    brush.SetTransform(&Matrix3x2 {
                        M11: cs,
                        M12: 0.0,
                        M21: 0.0,
                        M22: cs,
                        M31: rect.left + (dst_w - src_w * cs) * 0.5,
                        M32: rect.top + (dst_h - src_h * cs) * 0.5,
                    });
                    dc.FillRoundedRectangle(&rr, &brush);
                }
            } else {
                let bg = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: accent.r * 0.18 + 0.08,
                        g: accent.g * 0.18 + 0.09,
                        b: accent.b * 0.18 + 0.12,
                        a: 0.75,
                    },
                    None,
                )?;
                dc.FillRoundedRectangle(&rr, &bg);
                let fg = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.90,
                        g: 0.94,
                        b: 0.99,
                        a: 0.85,
                    },
                    None,
                )?;
                let cx = (rect.left + rect.right) * 0.5;
                let cy = (rect.top + rect.bottom) * 0.5;
                for (dx, hh) in [(-7.5f32, 5.0f32), (0.0, 9.5), (7.5, 6.8)] {
                    dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: cx + dx - 1.9,
                                top: cy - hh,
                                right: cx + dx + 1.9,
                                bottom: cy + hh,
                            },
                            radiusX: 1.9,
                            radiusY: 1.9,
                        },
                        &fg,
                    );
                }
            }

            let px = 1.0 / scale;
            let rim = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.15,
                },
                None,
            )?;
            dc.DrawRoundedRectangle(&rr, &rim, px, None);
        }
        Ok(())
    }

    fn draw_text(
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

    fn fill_tri(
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

    fn redraw_shadow(&self) -> Result<()> {
        let interop: ICompositionDrawingSurfaceInterop = self.shadow_surface.cast()?;
        let mut offset = POINT::default();
        let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
        let res = unsafe {
            let dpi = self.metrics.dpi as f32;
            dc.SetDpi(dpi, dpi);
            let s = self.metrics.scale;
            dc.SetTransform(&Matrix3x2::translation(
                offset.x as f32 / s,
                offset.y as f32 / s,
            ));
            dc.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            let pad = MENU_SHADOW_PAD_DP;
            const STEPS: usize = 24;
            for i in 0..STEPS {
                let t = i as f32 / (STEPS - 1) as f32;
                let spread = 18.0 * (1.0 - t);
                let dy = 7.0 * (1.0 - t) + 0.5;
                let alpha = 0.008 + 0.022 * t * t;
                let brush = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: alpha,
                    },
                    None,
                )?;
                dc.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: pad - spread,
                            top: pad - spread + dy,
                            right: pad + MENU_W_DP + spread,
                            bottom: pad + MENU_H_DP + spread + dy,
                        },
                        radiusX: MENU_CORNER_RADIUS_DP + spread * 0.60,
                        radiusY: MENU_CORNER_RADIUS_DP + spread * 0.60,
                    },
                    &brush,
                );
            }
            Ok(())
        };
        unsafe {
            let _ = interop.EndDraw();
        }
        res
    }
}

fn rect_close() -> D2D_RECT_F {
    D2D_RECT_F {
        left: MENU_W_DP - 38.0,
        top: 9.0,
        right: MENU_W_DP - 12.0,
        bottom: 35.0,
    }
}

fn rect_minimize() -> D2D_RECT_F {
    D2D_RECT_F {
        left: MENU_W_DP - 68.0,
        top: 9.0,
        right: MENU_W_DP - 42.0,
        bottom: 35.0,
    }
}

fn rect_media_next() -> D2D_RECT_F {
    D2D_RECT_F {
        left: MENU_W_DP - 50.0,
        top: 62.0,
        right: MENU_W_DP - 26.0,
        bottom: 86.0,
    }
}

fn rect_media_play() -> D2D_RECT_F {
    D2D_RECT_F {
        left: MENU_W_DP - 76.0,
        top: 62.0,
        right: MENU_W_DP - 52.0,
        bottom: 86.0,
    }
}

fn rect_media_prev() -> D2D_RECT_F {
    D2D_RECT_F {
        left: MENU_W_DP - 102.0,
        top: 62.0,
        right: MENU_W_DP - 78.0,
        bottom: 86.0,
    }
}

fn rect_toggle_row(idx: usize) -> D2D_RECT_F {
    let top = 144.0 + (idx as f32) * 48.0;
    D2D_RECT_F {
        left: 14.0,
        top,
        right: MENU_W_DP - 14.0,
        bottom: top + 48.0,
    }
}

fn rect_btn_preview() -> D2D_RECT_F {
    D2D_RECT_F {
        left: 14.0,
        top: 396.0,
        right: 190.0,
        bottom: 432.0,
    }
}

fn rect_btn_config() -> D2D_RECT_F {
    D2D_RECT_F {
        left: 198.0,
        top: 396.0,
        right: 280.0,
        bottom: 432.0,
    }
}

fn rect_btn_quit() -> D2D_RECT_F {
    D2D_RECT_F {
        left: 288.0,
        top: 396.0,
        right: MENU_W_DP - 14.0,
        bottom: 432.0,
    }
}

fn hit(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn create_blur_brush(compositor: &Compositor, blur_px: f32) -> Option<CompositionEffectBrush> {
    let host_backdrop = compositor.CreateHostBackdropBrush().ok()?;
    let source_param = CompositionEffectSourceParameter::Create(h!("backdrop")).ok()?;
    let source: IGraphicsEffectSource = source_param.cast().ok()?;
    let blur = GaussianBlurEffect::new("Blur", blur_px.clamp(0.0, 64.0), source);
    let factory = compositor.CreateEffectFactory(&blur).ok()?;
    let brush = factory.CreateBrush().ok()?;
    brush
        .SetSourceParameter(h!("backdrop"), &host_backdrop)
        .ok()?;
    Some(brush)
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
