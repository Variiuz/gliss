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
use crate::renderer::TimelineRender;
use crate::theme::Theme;
use crate::updater::UpdateStatus;

pub const MENU_W_DP: f32 = 382.0;
pub const MENU_H_DP: f32 = 598.0;
pub const MENU_SHADOW_PAD_DP: f32 = 24.0;
pub const TITLEBAR_H_DP: f32 = 42.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuHit {
    TitleDrag,
    PausedBadge,
    BtnMinimize,
    BtnClose,
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    OpenTrack,
    ProgressBar,
    ThemePrev,
    ThemeNext,
    DurationPrev,
    DurationNext,
    ToggleSpotifyOnly,
    ToggleVolumeOsd,
    ToggleClickThrough,
    ToggleAnimations,
    ToggleTimeRemaining,
    ToggleAutostart,
    ToggleAutoUpdate,
    ActionPreview,
    ActionThemesFolder,
    ActionUpdate,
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
        let work_w = mon.work_rect.right - mon.work_rect.left;
        let work_h = mon.work_rect.bottom - mon.work_rect.top;
        // Clamp top/left inside work area so titlebar & close button never clip off-screen on high-DPI laptops.
        let left = (mon.work_rect.left + (work_w - w) / 2).max(mon.work_rect.left);
        let top = (mon.work_rect.top + (work_h - h) / 2).max(mon.work_rect.top - self.pad_px as i32);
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
    pill_val_fmt: IDWriteTextFormat,
    btn_fmt: IDWriteTextFormat,
    tabular_typo: IDWriteTypography,
    round_stroke: ID2D1StrokeStyle,

    cached_art_hash: u64,
    cached_art_bitmap: Option<ID2D1Bitmap1>,
    cached_flow_bitmap: Option<ID2D1Bitmap1>,

    pub has_live_backdrop: bool,
    pub metrics: MenuMetrics,
    blur_radius: f32,
    corner_radius_dp: f32,
}

impl MenuWindowRenderer {
    pub fn new(
        hwnd: HWND,
        compositor: Compositor,
        graphics_device: &CompositionGraphicsDevice,
        d2d_factory: ID2D1Factory1,
        dpi: u32,
        theme: &Theme,
    ) -> Result<Self> {
        let metrics = MenuMetrics::compute(dpi);
        let blur_radius = theme.blur_radius;
        let corner_radius_dp = theme.menu_corner_radius;

        let desktop_interop: ICompositorDesktopInterop = compositor.cast()?;
        let target = unsafe { desktop_interop.CreateDesktopWindowTarget(hwnd, true)? };

        let host_root = compositor.CreateContainerVisual()?;
        host_root.SetSize(Vector2::new(metrics.host_w_px, metrics.host_h_px))?;
        target.SetRoot(&host_root)?;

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

        let glass_container = compositor.CreateContainerVisual()?;
        glass_container.SetSize(Vector2::new(metrics.card_w_px, metrics.card_h_px))?;
        glass_container.SetOffset(Vector3::new(metrics.pad_px, metrics.pad_px, 0.0))?;

        let clip_geometry = compositor.CreateRoundedRectangleGeometry()?;
        clip_geometry.SetSize(Vector2::new(metrics.card_w_px, metrics.card_h_px))?;
        let r_px = corner_radius_dp * metrics.scale;
        clip_geometry.SetCornerRadius(Vector2::new(r_px, r_px))?;
        let clip = compositor.CreateGeometricClipWithGeometry(&clip_geometry)?;
        glass_container.SetClip(&clip)?;
        host_root.Children()?.InsertAtTop(&glass_container)?;

        let backdrop_visual = compositor.CreateSpriteVisual()?;
        backdrop_visual.SetSize(Vector2::new(metrics.card_w_px, metrics.card_h_px))?;
        let backdrop_brush = create_blur_brush(&compositor, (blur_radius + 2.0) * metrics.scale);
        let has_live_backdrop = if let Some(ref b) = backdrop_brush {
            backdrop_visual.SetBrush(b).is_ok()
        } else {
            false
        };
        glass_container.Children()?.InsertAtTop(&backdrop_visual)?;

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
            12.2,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let row_sub_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Text"),
            DWRITE_FONT_WEIGHT_NORMAL,
            10.3,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let pill_val_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Text"),
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            11.2,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )?;
        let btn_fmt = make_fmt(
            &dwrite,
            w!("Segoe UI Variable Text"),
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            11.6,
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
            pill_val_fmt,
            btn_fmt,
            tabular_typo,
            round_stroke,
            cached_art_hash: 0,
            cached_art_bitmap: None,
            cached_flow_bitmap: None,
            has_live_backdrop,
            metrics,
            blur_radius,
            corner_radius_dp,
        };
        let _ = this.redraw_shadow();
        Ok(this)
    }

    pub fn invalidate_gpu_cache(&mut self) {
        self.cached_art_hash = 0;
        self.cached_art_bitmap = None;
        self.cached_flow_bitmap = None;
    }

    pub fn update_for_theme_and_dpi(&mut self, dpi: u32, theme: &Theme) -> Result<()> {
        let dpi_changed = self.metrics.dpi != dpi;
        let blur_changed = (self.blur_radius - theme.blur_radius).abs() > 0.25 || dpi_changed;
        let corner_changed =
            (self.corner_radius_dp - theme.menu_corner_radius).abs() > 0.25 || dpi_changed;

        if !dpi_changed && !blur_changed && !corner_changed {
            return Ok(());
        }

        let m = MenuMetrics::compute(dpi);
        if dpi_changed {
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
            self.backdrop_visual
                .SetSize(Vector2::new(m.card_w_px, m.card_h_px))?;
            self.ui_surface.Resize(windows::Graphics::SizeInt32 {
                Width: m.card_w_px as i32,
                Height: m.card_h_px as i32,
            })?;
            self.ui_visual
                .SetSize(Vector2::new(m.card_w_px, m.card_h_px))?;
        }

        if corner_changed {
            self.clip_geometry
                .SetSize(Vector2::new(m.card_w_px, m.card_h_px))?;
            let r = theme.menu_corner_radius * m.scale;
            self.clip_geometry.SetCornerRadius(Vector2::new(r, r))?;
        }

        // Commit fields only after fallible Composition operations succeed.
        self.metrics = m;
        self.blur_radius = theme.blur_radius;
        self.corner_radius_dp = theme.menu_corner_radius;

        if corner_changed {
            let _ = self.redraw_shadow();
        }

        if blur_changed {
            self.backdrop_brush =
                create_blur_brush(&self.compositor, (self.blur_radius + 2.0) * m.scale);
            self.has_live_backdrop = if let Some(ref b) = self.backdrop_brush {
                self.backdrop_visual.SetBrush(b).is_ok()
            } else {
                false
            };
        }
        Ok(())
    }

    pub fn client_to_card_dp(&self, cx: i32, cy: i32) -> Option<(f32, f32)> {
        let x = (cx as f32 - self.metrics.pad_px) / self.metrics.scale;
        let y = (cy as f32 - self.metrics.pad_px) / self.metrics.scale;
        if (0.0..=MENU_W_DP).contains(&x) && (0.0..=MENU_H_DP).contains(&y) {
            Some((x, y))
        } else {
            None
        }
    }

    pub fn hit_test_card_dp(
        x: f32,
        y: f32,
        is_paused: bool,
        has_track: bool,
        has_timeline: bool,
    ) -> Option<MenuHit> {
        if hit(rect_close(), x, y) {
            return Some(MenuHit::BtnClose);
        }
        if hit(rect_minimize(), x, y) {
            return Some(MenuHit::BtnMinimize);
        }
        if is_paused && hit(rect_paused_badge(), x, y) {
            return Some(MenuHit::PausedBadge);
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
        if has_timeline && hit(rect_now_playing_progress_hit(), x, y) {
            return Some(MenuHit::ProgressBar);
        }
        if has_track && (hit(rect_now_playing_art(), x, y) || hit(rect_now_playing_text(), x, y)) {
            return Some(MenuHit::OpenTrack);
        }
        if hit(rect_theme_prev(), x, y) {
            return Some(MenuHit::ThemePrev);
        }
        if hit(rect_theme_next(), x, y) || hit(rect_theme_row(), x, y) {
            return Some(MenuHit::ThemeNext);
        }
        if hit(rect_dur_prev(), x, y) {
            return Some(MenuHit::DurationPrev);
        }
        if hit(rect_dur_next(), x, y) || hit(rect_dur_row(), x, y) {
            return Some(MenuHit::DurationNext);
        }
        for (idx, zone) in [
            MenuHit::ToggleSpotifyOnly,
            MenuHit::ToggleVolumeOsd,
            MenuHit::ToggleClickThrough,
            MenuHit::ToggleAnimations,
            MenuHit::ToggleTimeRemaining,
            MenuHit::ToggleAutostart,
            MenuHit::ToggleAutoUpdate,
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
        if hit(rect_btn_themes(), x, y) {
            return Some(MenuHit::ActionThemesFolder);
        }
        if hit(rect_btn_update(), x, y) {
            return Some(MenuHit::ActionUpdate);
        }
        if hit(rect_btn_quit(), x, y) {
            return Some(MenuHit::ActionQuit);
        }
        None
    }

    pub fn is_in_now_playing_card(x: f32, y: f32) -> bool {
        hit(rect_now_playing_card(), x, y)
    }

    pub fn progress_fraction_at(x: f32) -> f32 {
        let (bl, br) = now_playing_progress_x();
        ((x - bl) / (br - bl).max(1.0)).clamp(0.0, 1.0)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        track: Option<&TrackSnapshot>,
        config: &Config,
        theme: &Theme,
        autostart_on: bool,
        update_status: &UpdateStatus,
        hovered: Option<MenuHit>,
        pressed: Option<MenuHit>,
        timeline_render: TimelineRender,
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

        let res = self.draw_contents(
            &dc,
            track,
            config,
            theme,
            autostart_on,
            update_status,
            hovered,
            pressed,
            timeline_render,
            now,
        );
        let end_res = unsafe { interop.EndDraw() };
        res.and(end_res)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_contents(
        &mut self,
        dc: &ID2D1DeviceContext,
        track: Option<&TrackSnapshot>,
        config: &Config,
        theme: &Theme,
        autostart_on: bool,
        update_status: &UpdateStatus,
        hovered: Option<MenuHit>,
        pressed: Option<MenuHit>,
        timeline_render: TimelineRender,
        now: Instant,
    ) -> Result<()> {
        let album_accent = track
            .and_then(|t| t.artwork.as_ref().map(|a| a.accent))
            .unwrap_or_default();
        let accent = theme.resolve_accent(album_accent);
        let m = self.metrics;
        let corner_r = theme.menu_corner_radius;

        unsafe {
            dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));

            let card_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: MENU_W_DP,
                    bottom: MENU_H_DP,
                },
                radiusX: corner_r,
                radiusY: corner_r,
            };

            let base_alpha = if self.has_live_backdrop {
                theme.menu_tint_alpha
            } else {
                0.94
            };
            let base = dc.CreateSolidColorBrush(&theme.tint_color(base_alpha), None)?;
            dc.FillRoundedRectangle(&card_rr, &base);

            self.ensure_artwork_bitmaps(dc, track.and_then(|t| t.artwork.as_ref()))?;
            if theme.album_flow
                && theme.album_flow_opacity > 0.01
                && let Some(ref flow_bmp) = self.cached_flow_bitmap
            {
                let flow_dim = track
                    .and_then(|t| t.artwork.as_ref())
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
                let flow_w = MENU_W_DP * 0.90;
                let flow_h = 250.0f32;
                flow_brush.SetTransform(&Matrix3x2 {
                    M11: flow_w / flow_dim,
                    M12: 0.0,
                    M21: 0.0,
                    M22: flow_h / flow_dim,
                    M31: -18.0,
                    M32: -10.0,
                });

                let op = theme.album_flow_opacity;
                let mask_stops = [
                    D2D1_GRADIENT_STOP { position: 0.0, color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: op } },
                    D2D1_GRADIENT_STOP { position: 0.45, color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: op * 0.42 } },
                    D2D1_GRADIENT_STOP { position: 0.80, color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: op * 0.08 } },
                    D2D1_GRADIENT_STOP { position: 1.0, color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.0 } },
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
                        center: Vector2::new(68.0, 92.0),
                        gradientOriginOffset: Vector2::new(-10.0, -8.0),
                        radiusX: 255.0,
                        radiusY: 195.0,
                    },
                    None,
                    &mask_col,
                )?;
                let layer_params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: card_rr.rect,
                    geometricMask: std::mem::ManuallyDrop::new(None),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: 1.0,
                    opacityBrush: std::mem::ManuallyDrop::new(Some(mask_brush.into())),
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                };
                dc.PushLayer(&layer_params, None);
                dc.FillRoundedRectangle(&card_rr, &flow_brush);
                dc.PopLayer();
                std::mem::ManuallyDrop::into_inner(layer_params.opacityBrush);
            } else if theme.album_aura_opacity > 0.01 {
                let aura_stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: D2D1_COLOR_F { r: accent.r, g: accent.g, b: accent.b, a: theme.album_aura_opacity },
                    },
                    D2D1_GRADIENT_STOP {
                        position: 1.0,
                        color: D2D1_COLOR_F { r: accent.r, g: accent.g, b: accent.b, a: 0.0 },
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
            }

            if theme.sheen_alpha > 0.005 {
                let sheen_stops = [
                    D2D1_GRADIENT_STOP { position: 0.0, color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: theme.sheen_alpha * 0.85 } },
                    D2D1_GRADIENT_STOP { position: 0.25, color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: theme.sheen_alpha * 0.16 } },
                    D2D1_GRADIENT_STOP { position: 1.0, color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.0 } },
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
            }

            self.draw_titlebar(dc, accent, theme, config.paused, hovered, pressed)?;
            self.draw_now_playing_card(
                dc,
                track,
                config.spotify_only,
                accent,
                theme,
                hovered,
                pressed,
                timeline_render,
                now,
                m.scale,
            )?;
            self.draw_settings_card(
                dc,
                config,
                theme,
                autostart_on,
                update_status,
                accent,
                hovered,
            )?;
            self.draw_footer(dc, accent, theme, update_status, hovered, pressed)?;

            let px = 1.0 / m.scale;
            let rim_stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: theme.rim_top_alpha } },
                D2D1_GRADIENT_STOP { position: 0.45, color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: (theme.rim_top_alpha + theme.rim_bottom_alpha) * 0.36 } },
                D2D1_GRADIENT_STOP { position: 1.0, color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: theme.rim_bottom_alpha } },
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
                    radiusX: (corner_r - px * 0.5).max(0.0),
                    radiusY: (corner_r - px * 0.5).max(0.0),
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
        theme: &Theme,
        is_paused: bool,
        hovered: Option<MenuHit>,
        pressed: Option<MenuHit>,
    ) -> Result<()> {
        unsafe {
            let bar_fg = dc.CreateSolidColorBrush(
                &if theme.is_light {
                    D2D1_COLOR_F { r: accent.r * 0.72, g: accent.g * 0.72, b: accent.b * 0.72, a: 0.96 }
                } else {
                    D2D1_COLOR_F { r: accent.r * 0.45 + 0.55, g: accent.g * 0.45 + 0.55, b: accent.b * 0.45 + 0.55, a: 0.96 }
                },
                None,
            )?;
            for (dx, hh) in [(-4.4f32, 3.2f32), (0.0, 4.9), (4.4, 6.6)] {
                dc.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: 24.0 + dx - 1.25,
                            top: 22.0 - hh,
                            right: 24.0 + dx + 1.25,
                            bottom: 22.0 + hh,
                        },
                        radiusX: 1.25,
                        radiusY: 1.25,
                    },
                    &bar_fg,
                );
            }

            let primary = dc.CreateSolidColorBrush(&theme.primary_color(0.96), None)?;
            self.draw_text(
                dc,
                "Gliss",
                &self.titlebar_fmt,
                D2D_RECT_F { left: 38.0, top: 10.0, right: 84.0, bottom: 34.0 },
                &primary,
                false,
                theme.text_shadow_alpha * 0.5,
            )?;

            let pill_bg = dc.CreateSolidColorBrush(&surface_tint(theme, 0.08), None)?;
            let pill_rim = dc.CreateSolidColorBrush(&surface_stroke(theme, 0.14), None)?;
            let badge_rect = D2D_RECT_F { left: 76.0, top: 14.0, right: 122.0, bottom: 30.0 };
            let badge_rr = D2D1_ROUNDED_RECT { rect: badge_rect, radiusX: 8.0, radiusY: 8.0 };
            dc.FillRoundedRectangle(&badge_rr, &pill_bg);
            dc.DrawRoundedRectangle(&badge_rr, &pill_rim, 0.8, None);
            let muted = dc.CreateSolidColorBrush(&theme.secondary_color(0.92), None)?;
            self.draw_text(
                dc,
                concat!("v", env!("CARGO_PKG_VERSION")),
                &self.badge_fmt,
                badge_rect,
                &muted,
                false,
                0.0,
            )?;

            if is_paused {
                let pr = rect_paused_badge();
                let phov = hovered == Some(MenuHit::PausedBadge);
                let pbg = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.96,
                        g: 0.68,
                        b: 0.24,
                        a: if phov { 0.34 } else { 0.22 },
                    },
                    None,
                )?;
                let prim = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F { r: 0.98, g: 0.74, b: 0.32, a: 0.55 },
                    None,
                )?;
                let prr = D2D1_ROUNDED_RECT { rect: pr, radiusX: 8.0, radiusY: 8.0 };
                dc.FillRoundedRectangle(&prr, &pbg);
                dc.DrawRoundedRectangle(&prr, &prim, 0.8, None);
                let pfg = dc.CreateSolidColorBrush(
                    &if theme.is_light {
                        D2D1_COLOR_F { r: 0.58, g: 0.34, b: 0.02, a: 0.98 }
                    } else {
                        D2D1_COLOR_F { r: 1.0, g: 0.84, b: 0.48, a: 0.98 }
                    },
                    None,
                )?;
                self.draw_text(dc, "Paused", &self.badge_fmt, pr, &pfg, false, 0.0)?;
            }

            for (kind, r, is_close) in [
                (MenuHit::BtnMinimize, rect_minimize(), false),
                (MenuHit::BtnClose, rect_close(), true),
            ] {
                let hov = hovered == Some(kind);
                let prs = pressed == Some(kind) && hov;
                if hov || prs {
                    let bg_col = if is_close {
                        D2D1_COLOR_F { r: 0.85, g: 0.25, b: 0.28, a: if prs { 0.42 } else { 0.28 } }
                    } else {
                        surface_tint(theme, if prs { 0.18 } else { 0.12 })
                    };
                    let bg = dc.CreateSolidColorBrush(&bg_col, None)?;
                    dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: 8.0, radiusY: 8.0 }, &bg);
                }
                let glyph = dc.CreateSolidColorBrush(
                    &theme.primary_color(if hov || prs { 0.98 } else { 0.72 }),
                    None,
                )?;
                let gx = (r.left + r.right) * 0.5;
                let gy = (r.top + r.bottom) * 0.5;
                if is_close {
                    dc.DrawLine(Vector2::new(gx - 4.0, gy - 4.0), Vector2::new(gx + 4.0, gy + 4.0), &glyph, 1.35, Some(&self.round_stroke));
                    dc.DrawLine(Vector2::new(gx + 4.0, gy - 4.0), Vector2::new(gx - 4.0, gy + 4.0), &glyph, 1.35, Some(&self.round_stroke));
                } else {
                    dc.DrawLine(Vector2::new(gx - 4.5, gy), Vector2::new(gx + 4.5, gy), &glyph, 1.35, Some(&self.round_stroke));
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
        spotify_only: bool,
        accent: AccentColor,
        theme: &Theme,
        hovered: Option<MenuHit>,
        pressed: Option<MenuHit>,
        tl_render: TimelineRender,
        now: Instant,
        scale: f32,
    ) -> Result<()> {
        let card = rect_now_playing_card();
        let card_r = (theme.menu_corner_radius * 0.70).clamp(6.0, 14.0);
        let rr = D2D1_ROUNDED_RECT { rect: card, radiusX: card_r, radiusY: card_r };

        unsafe {
            let bg = dc.CreateSolidColorBrush(&inner_card_bg(theme), None)?;
            let rim = dc.CreateSolidColorBrush(&surface_stroke(theme, 0.14), None)?;
            dc.FillRoundedRectangle(&rr, &bg);
            dc.DrawRoundedRectangle(&rr, &rim, 1.0 / scale, None);

            let art_r = rect_now_playing_art();
            let art_corner = (card_r * 0.85).clamp(5.0, 12.0);
            let open_hovered = track.is_some() && hovered == Some(MenuHit::OpenTrack);
            self.draw_art(
                dc,
                art_r,
                track.and_then(|t| t.artwork.as_ref()),
                accent,
                art_corner,
                scale,
                open_hovered,
            )?;

            let text_left = art_r.right + 12.0;
            let text_right = card.right - 12.0;
            let primary = dc.CreateSolidColorBrush(&theme.primary_color(0.98), None)?;
            let muted = dc.CreateSolidColorBrush(&theme.secondary_color(0.92), None)?;

            let title = track.map(|t| t.title.as_str()).filter(|s| !s.is_empty()).unwrap_or("Nothing Playing");
            let artist = match track {
                Some(t) if !t.is_playing && !t.artist.is_empty() => format!("{} · Paused", t.artist),
                Some(t) if !t.artist.is_empty() => t.artist.clone(),
                Some(t) if !t.is_playing => "Paused".to_string(),
                _ if spotify_only => "Play a track in Spotify to trigger Gliss".to_string(),
                _ => "Play media in any app to trigger Gliss".to_string(),
            };

            self.draw_text(
                dc,
                title,
                &self.track_title_fmt,
                D2D_RECT_F { left: text_left, top: card.top + 10.0, right: rect_media_prev().left - 6.0, bottom: card.top + 29.0 },
                &primary,
                false,
                theme.text_shadow_alpha * 0.65,
            )?;
            self.draw_text(
                dc,
                &artist,
                &self.track_artist_fmt,
                D2D_RECT_F { left: text_left, top: card.top + 28.0, right: rect_media_prev().left - 6.0, bottom: card.top + 44.0 },
                &muted,
                false,
                theme.text_shadow_alpha * 0.5,
            )?;

            let is_playing = track.map(|t| t.is_playing).unwrap_or(false);
            for (kind, r) in [
                (MenuHit::MediaPrev, rect_media_prev()),
                (MenuHit::MediaPlayPause, rect_media_play()),
                (MenuHit::MediaNext, rect_media_next()),
            ] {
                let hov = hovered == Some(kind);
                let prs = pressed == Some(kind) && hov;
                if hov || prs {
                    let hbg = dc.CreateSolidColorBrush(&surface_tint(theme, if prs { 0.22 } else { 0.13 }), None)?;
                    dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: 7.0, radiusY: 7.0 }, &hbg);
                }
                let fg = dc.CreateSolidColorBrush(
                    &theme.primary_color(if hov || kind == MenuHit::MediaPlayPause { 0.96 } else { 0.76 }),
                    None,
                )?;
                let cx = (r.left + r.right) * 0.5;
                let cy = (r.top + r.bottom) * 0.5;
                match kind {
                    MenuHit::MediaPrev => {
                        dc.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F { left: cx - 4.6, top: cy - 4.0, right: cx - 3.2, bottom: cy + 4.0 },
                                radiusX: 0.7,
                                radiusY: 0.7,
                            },
                            &fg,
                        );
                        self.fill_tri(dc, Vector2::new(cx - 2.3, cy), Vector2::new(cx + 4.2, cy - 4.2), Vector2::new(cx + 4.2, cy + 4.2), &fg)?;
                    }
                    MenuHit::MediaPlayPause => {
                        if is_playing {
                            let ix = cx.round();
                            let iy = cy.round();
                            for dx in [-3.0f32, 3.0f32] {
                                dc.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect: D2D_RECT_F { left: ix + dx - 1.25, top: iy - 5.0, right: ix + dx + 1.25, bottom: iy + 5.0 },
                                        radiusX: 1.0,
                                        radiusY: 1.0,
                                    },
                                    &fg,
                                );
                            }
                        } else {
                            self.fill_tri(dc, Vector2::new(cx - 3.0, cy - 4.8), Vector2::new(cx + 4.6, cy), Vector2::new(cx - 3.0, cy + 4.8), &fg)?;
                        }
                    }
                    MenuHit::MediaNext => {
                        self.fill_tri(dc, Vector2::new(cx - 4.2, cy - 4.2), Vector2::new(cx + 2.3, cy), Vector2::new(cx - 4.2, cy + 4.2), &fg)?;
                        dc.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F { left: cx + 3.2, top: cy - 4.0, right: cx + 4.6, bottom: cy + 4.0 },
                                radiusX: 0.7,
                                radiusY: 0.7,
                            },
                            &fg,
                        );
                    }
                    _ => {}
                }
            }

            let bar_y = card.bottom - 14.0;
            let bar_hov = hovered == Some(MenuHit::ProgressBar);
            let glow = tl_render.glide_glow.clamp(0.0, 1.0);
            let bar_h = if bar_hov { 3.6f32 } else { 2.2f32 };
            let has_tl = track.map(|t| t.timeline.has_duration()).unwrap_or(false);
            let rem_str = if let Some(t) = track && has_tl {
                let rem = if glow > 0.02 {
                    t.timeline.duration_secs() * (1.0 - tl_render.progress.clamp(0.0, 1.0) as f64)
                } else {
                    t.timeline.remaining_secs(now)
                };
                format_time_remaining(rem)
            } else {
                String::new()
            };
            let bar_right = if has_tl { text_right - 40.0 } else { text_right };

            let track_bg = dc.CreateSolidColorBrush(
                &surface_tint(theme, if bar_hov { 0.24 } else { 0.16 }),
                None,
            )?;
            dc.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F { left: text_left, top: bar_y - bar_h * 0.5, right: bar_right, bottom: bar_y + bar_h * 0.5 },
                    radiusX: bar_h * 0.5,
                    radiusY: bar_h * 0.5,
                },
                &track_bg,
            );

            if let Some(t) = track && has_tl {
                let p = tl_render.progress.clamp(0.0, 1.0);
                let fw = ((bar_right - text_left) * p).max(if p > 0.005 { bar_h } else { 0.0 });
                if fw > 0.0 {
                    let fill = dc.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: if theme.is_light { accent.r * 0.75 } else { accent.r * 0.55 + 0.45 },
                            g: if theme.is_light { accent.g * 0.75 } else { accent.g * 0.55 + 0.45 },
                            b: if theme.is_light { accent.b * 0.75 } else { accent.b * 0.55 + 0.45 },
                            a: if t.is_playing || glow > 0.05 { 0.96 } else { 0.48 },
                        },
                        None,
                    )?;
                    dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F { left: text_left, top: bar_y - bar_h * 0.5, right: text_left + fw, bottom: bar_y + bar_h * 0.5 },
                            radiusX: bar_h * 0.5,
                            radiusY: bar_h * 0.5,
                        },
                        &fill,
                    );
                }
                if theme.progress_dot || bar_hov || glow > 0.02 {
                    let hx = (text_left + fw).clamp(text_left + 2.0, bar_right - 2.0);
                    if bar_hov || glow > 0.02 {
                        let halo = dc.CreateSolidColorBrush(
                            &D2D1_COLOR_F {
                                r: accent.r * 0.5 + 0.5,
                                g: accent.g * 0.5 + 0.5,
                                b: accent.b * 0.5 + 0.5,
                                a: (0.28 + glow * 0.40).min(0.72),
                            },
                            None,
                        )?;
                        let hr = if bar_hov { 6.0 } else { 4.5 } + glow * 3.2;
                        dc.FillEllipse(&D2D1_ELLIPSE { point: Vector2::new(hx, bar_y), radiusX: hr, radiusY: hr }, &halo);
                    }
                    let dr = if bar_hov { 3.3 } else { 2.3 } + glow * 0.8;
                    let dot = dc.CreateSolidColorBrush(
                        &theme.primary_color(if t.is_playing || bar_hov || glow > 0.02 { 0.98 } else { 0.60 }),
                        None,
                    )?;
                    dc.FillEllipse(&D2D1_ELLIPSE { point: Vector2::new(hx, bar_y), radiusX: dr, radiusY: dr }, &dot);
                }
                self.draw_text(
                    dc,
                    &rem_str,
                    &self.time_fmt,
                    D2D_RECT_F { left: bar_right + 4.0, top: bar_y - 7.5, right: text_right, bottom: bar_y + 7.0 },
                    &muted,
                    true,
                    0.0,
                )?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_settings_card(
        &self,
        dc: &ID2D1DeviceContext,
        config: &Config,
        theme: &Theme,
        autostart_on: bool,
        update_status: &UpdateStatus,
        accent: AccentColor,
        hovered: Option<MenuHit>,
    ) -> Result<()> {
        let card = D2D_RECT_F { left: 14.0, top: 142.0, right: MENU_W_DP - 14.0, bottom: 539.0 };
        let card_r = (theme.menu_corner_radius * 0.70).clamp(6.0, 14.0);
        let rr = D2D1_ROUNDED_RECT { rect: card, radiusX: card_r, radiusY: card_r };
        let px = 1.0 / self.metrics.scale;

        unsafe {
            let bg = dc.CreateSolidColorBrush(&inner_card_bg(theme), None)?;
            let rim = dc.CreateSolidColorBrush(&surface_stroke(theme, 0.13), None)?;
            dc.FillRoundedRectangle(&rr, &bg);
            dc.DrawRoundedRectangle(&rr, &rim, px, None);

            let primary = dc.CreateSolidColorBrush(&theme.primary_color(0.96), None)?;
            let sub = dc.CreateSolidColorBrush(&theme.secondary_color(0.88), None)?;
            let div = dc.CreateSolidColorBrush(&surface_stroke(theme, 0.08), None)?;

            // Row 0: Theme Stepper (< Liquid Glass >)
            let theme_sub = if theme.builtin {
                "Form & glass · drop *.ini for custom"
            } else {
                "Custom user theme"
            };
            self.draw_stepper_row(
                dc,
                rect_theme_row(),
                rect_theme_prev(),
                rect_theme_next(),
                "Theme",
                theme_sub,
                &theme.name,
                156.0,
                MenuHit::ThemePrev,
                MenuHit::ThemeNext,
                hovered,
                theme,
                &primary,
                &sub,
            )?;
            dc.DrawLine(Vector2::new(card.left + 14.0, rect_theme_row().bottom), Vector2::new(card.right - 14.0, rect_theme_row().bottom), &div, px, None);

            // Row 1: Stay Duration Stepper (< 3.2s >)
            let dur_label = format_duration_secs(config.display_duration_ms);
            self.draw_stepper_row(
                dc,
                rect_dur_row(),
                rect_dur_prev(),
                rect_dur_next(),
                "Stay Duration",
                "How long the fly-in stays visible",
                &dur_label,
                110.0,
                MenuHit::DurationPrev,
                MenuHit::DurationNext,
                hovered,
                theme,
                &primary,
                &sub,
            )?;
            dc.DrawLine(Vector2::new(card.left + 14.0, rect_dur_row().bottom), Vector2::new(card.right - 14.0, rect_dur_row().bottom), &div, px, None);

            // Rows 2..8: Toggle Switches
            let update_sub = update_status.label();
            let rows = [
                (MenuHit::ToggleSpotifyOnly, "Spotify Only", "Off allows all Windows media sessions", config.spotify_only),
                (MenuHit::ToggleVolumeOsd, "Replace Volume OSD", "Hijack Windows volume pop-in into fly-in", config.replace_volume_osd),
                (MenuHit::ToggleClickThrough, "Click-Through Overlay", "Off enables buttons, scroll seek/vol & open in Spotify", config.click_through),
                (MenuHit::ToggleAnimations, "Animations", "Smooth glide & living waveform (off = instant)", config.animations),
                (MenuHit::ToggleTimeRemaining, "Show Time Remaining", "Display live countdown beside progress bar", config.show_time_remaining),
                (MenuHit::ToggleAutostart, "Start with Windows", "Launch quietly in your system tray at login", autostart_on),
                (MenuHit::ToggleAutoUpdate, "Auto-Update", update_sub.as_str(), config.auto_update),
            ];

            for (idx, (kind, title, desc, checked)) in rows.into_iter().enumerate() {
                let r = rect_toggle_row(idx);
                if hovered == Some(kind) {
                    let hbg = dc.CreateSolidColorBrush(&surface_tint(theme, 0.07), None)?;
                    dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F { left: r.left + 4.0, top: r.top + 2.0, right: r.right - 4.0, bottom: r.bottom - 2.0 },
                            radiusX: 10.0,
                            radiusY: 10.0,
                        },
                        &hbg,
                    );
                }

                let is_update_err =
                    kind == MenuHit::ToggleAutoUpdate && matches!(update_status, UpdateStatus::Error(_));
                let err_sub_brush = if is_update_err {
                    Some(dc.CreateSolidColorBrush(
                        &if theme.is_light {
                            D2D1_COLOR_F { r: 0.78, g: 0.16, b: 0.22, a: 0.96 }
                        } else {
                            D2D1_COLOR_F { r: 1.0, g: 0.56, b: 0.60, a: 0.96 }
                        },
                        None,
                    )?)
                } else {
                    None
                };
                self.draw_text(
                    dc,
                    title,
                    &self.row_title_fmt,
                    D2D_RECT_F { left: r.left + 14.0, top: r.top + 5.0, right: r.right - 64.0, bottom: r.top + 21.0 },
                    &primary,
                    false,
                    theme.text_shadow_alpha * 0.4,
                )?;
                self.draw_text(
                    dc,
                    desc,
                    &self.row_sub_fmt,
                    D2D_RECT_F { left: r.left + 14.0, top: r.top + 21.0, right: r.right - 64.0, bottom: r.top + 36.0 },
                    err_sub_brush.as_ref().unwrap_or(&sub),
                    false,
                    0.0,
                )?;

                let sw_w = 36.0f32;
                let sw_h = 20.0f32;
                let cy = (r.top + r.bottom) * 0.5;
                let sw_r = D2D_RECT_F { left: r.right - 14.0 - sw_w, top: cy - sw_h * 0.5, right: r.right - 14.0, bottom: cy + sw_h * 0.5 };
                let sw_rr = D2D1_ROUNDED_RECT { rect: sw_r, radiusX: sw_h * 0.5, radiusY: sw_h * 0.5 };

                if checked {
                    let is_win11 = theme.id == "windows-11";
                    let on_bg = dc.CreateSolidColorBrush(
                        &if theme.is_light {
                            D2D1_COLOR_F {
                                r: accent.r * 0.78,
                                g: accent.g * 0.78,
                                b: accent.b * 0.78,
                                a: 0.92,
                            }
                        } else {
                            D2D1_COLOR_F {
                                r: if is_win11 { accent.r } else { accent.r * 0.55 + 0.30 },
                                g: if is_win11 { accent.g } else { accent.g * 0.55 + 0.30 },
                                b: if is_win11 { accent.b } else { accent.b * 0.55 + 0.30 },
                                a: if is_win11 { 0.96 } else { 0.56 },
                            }
                        },
                        None,
                    )?;
                    dc.FillRoundedRectangle(&sw_rr, &on_bg);
                    if !is_win11 {
                        let on_rim = dc.CreateSolidColorBrush(&surface_stroke(theme, 0.34), None)?;
                        dc.DrawRoundedRectangle(&sw_rr, &on_rim, 1.0, None);
                    }
                    let knob = dc.CreateSolidColorBrush(
                        &if is_win11 {
                            D2D1_COLOR_F { r: 0.05, g: 0.07, b: 0.09, a: 0.98 }
                        } else {
                            D2D1_COLOR_F { r: 0.98, g: 0.99, b: 1.0, a: 0.98 }
                        },
                        None,
                    )?;
                    dc.FillEllipse(&D2D1_ELLIPSE { point: Vector2::new(sw_r.right - 10.0, cy), radiusX: 6.2, radiusY: 6.2 }, &knob);
                } else {
                    let off_bg = dc.CreateSolidColorBrush(&surface_tint(theme, 0.08), None)?;
                    let off_rim = dc.CreateSolidColorBrush(&surface_stroke(theme, 0.28), None)?;
                    dc.FillRoundedRectangle(&sw_rr, &off_bg);
                    dc.DrawRoundedRectangle(&sw_rr, &off_rim, 1.0, None);
                    let knob = dc.CreateSolidColorBrush(&theme.secondary_color(0.88), None)?;
                    dc.FillEllipse(&D2D1_ELLIPSE { point: Vector2::new(sw_r.left + 10.0, cy), radiusX: 5.8, radiusY: 5.8 }, &knob);
                }

                if idx < 6 {
                    dc.DrawLine(Vector2::new(card.left + 14.0, r.bottom), Vector2::new(card.right - 14.0, r.bottom), &div, px, None);
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_stepper_row(
        &self,
        dc: &ID2D1DeviceContext,
        row: D2D_RECT_F,
        prev_r: D2D_RECT_F,
        next_r: D2D_RECT_F,
        title: &str,
        desc: &str,
        value: &str,
        pill_w: f32,
        prev_hit: MenuHit,
        next_hit: MenuHit,
        hovered: Option<MenuHit>,
        theme: &Theme,
        primary: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
        sub: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    ) -> Result<()> {
        unsafe {
            if hovered == Some(prev_hit) || hovered == Some(next_hit) {
                let hbg = dc.CreateSolidColorBrush(&surface_tint(theme, 0.07), None)?;
                dc.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F { left: row.left + 4.0, top: row.top + 2.0, right: row.right - 4.0, bottom: row.bottom - 2.0 },
                        radiusX: 10.0,
                        radiusY: 10.0,
                    },
                    &hbg,
                );
            }
            let sel_left = row.right - 12.0 - pill_w;
            self.draw_text(
                dc,
                title,
                &self.row_title_fmt,
                D2D_RECT_F { left: row.left + 14.0, top: row.top + 7.0, right: sel_left - 8.0, bottom: row.top + 23.5 },
                primary,
                false,
                theme.text_shadow_alpha * 0.4,
            )?;
            self.draw_text(
                dc,
                desc,
                &self.row_sub_fmt,
                D2D_RECT_F { left: row.left + 14.0, top: row.top + 23.5, right: sel_left - 8.0, bottom: row.top + 39.5 },
                sub,
                false,
                0.0,
            )?;

            let sel_r = D2D_RECT_F {
                left: sel_left,
                top: row.top + 9.0,
                right: row.right - 12.0,
                bottom: row.bottom - 9.0,
            };
            let sel_bg = dc.CreateSolidColorBrush(&surface_tint(theme, 0.11), None)?;
            let sel_rim = dc.CreateSolidColorBrush(&surface_stroke(theme, 0.18), None)?;
            let sel_rr = D2D1_ROUNDED_RECT { rect: sel_r, radiusX: 9.0, radiusY: 9.0 };
            dc.FillRoundedRectangle(&sel_rr, &sel_bg);
            dc.DrawRoundedRectangle(&sel_rr, &sel_rim, 1.0 / self.metrics.scale, None);

            for (kind, arrow_r, is_left) in [(prev_hit, prev_r, true), (next_hit, next_r, false)] {
                if hovered == Some(kind) {
                    let abg = dc.CreateSolidColorBrush(&surface_tint(theme, 0.16), None)?;
                    dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: arrow_r, radiusX: 7.0, radiusY: 7.0 }, &abg);
                }
                let ax = (arrow_r.left + arrow_r.right) * 0.5;
                let ay = (arrow_r.top + arrow_r.bottom) * 0.5;
                let dx = if is_left { 2.2f32 } else { -2.2f32 };
                dc.DrawLine(Vector2::new(ax + dx, ay - 3.6), Vector2::new(ax - dx, ay), primary, 1.35, Some(&self.round_stroke));
                dc.DrawLine(Vector2::new(ax - dx, ay), Vector2::new(ax + dx, ay + 3.6), primary, 1.35, Some(&self.round_stroke));
            }
            self.draw_text(
                dc,
                value,
                &self.pill_val_fmt,
                D2D_RECT_F { left: sel_r.left + 21.0, top: sel_r.top, right: sel_r.right - 21.0, bottom: sel_r.bottom },
                primary,
                false,
                0.0,
            )?;
        }
        Ok(())
    }

    fn draw_footer(
        &self,
        dc: &ID2D1DeviceContext,
        accent: AccentColor,
        theme: &Theme,
        update_status: &UpdateStatus,
        hovered: Option<MenuHit>,
        pressed: Option<MenuHit>,
    ) -> Result<()> {
        let update_available = matches!(update_status, UpdateStatus::Available(_));
        let update_label = match update_status {
            UpdateStatus::Available(r) => format!("Get {}", r.tag),
            UpdateStatus::Checking => "...".into(),
            UpdateStatus::Downloading(_) => "DL...".into(),
            UpdateStatus::Installing(_) => "Setup...".into(),
            UpdateStatus::Error(_) => "Retry".into(),
            _ => "Update".into(),
        };

        let buttons = [
            (MenuHit::ActionPreview, rect_btn_preview(), "Preview".to_string(), true, false),
            (MenuHit::ActionThemesFolder, rect_btn_themes(), "Themes".to_string(), false, false),
            (MenuHit::ActionUpdate, rect_btn_update(), update_label, false, update_available),
            (MenuHit::ActionQuit, rect_btn_quit(), "Quit".to_string(), false, false),
        ];
        let btn_r = (theme.menu_corner_radius * 0.52).clamp(5.0, 10.0);

        unsafe {
            for (kind, r, label, primary, highlight_update) in buttons {
                let hov = hovered == Some(kind);
                let prs = pressed == Some(kind) && hov;
                let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: btn_r, radiusY: btn_r };

                let (bg_col, rim_col, fg_col) = if highlight_update {
                    let a = if prs { 0.40 } else if hov { 0.34 } else { 0.26 };
                    (
                        D2D1_COLOR_F { r: 0.22, g: 0.80, b: 0.56, a },
                        D2D1_COLOR_F { r: 0.45, g: 0.94, b: 0.72, a: 0.55 },
                        theme.primary_color(0.99),
                    )
                } else if primary {
                    let a = if prs { 0.34 } else if hov { 0.28 } else { 0.22 };
                    (
                        D2D1_COLOR_F {
                            r: accent.r,
                            g: accent.g,
                            b: accent.b,
                            a: if theme.is_light { a + 0.12 } else { a },
                        },
                        D2D1_COLOR_F {
                            r: accent.r * 0.7 + 0.3,
                            g: accent.g * 0.7 + 0.3,
                            b: accent.b * 0.7 + 0.3,
                            a: 0.42,
                        },
                        theme.primary_color(0.98),
                    )
                } else {
                    let a = if prs { 0.16 } else if hov { 0.12 } else { 0.07 };
                    (surface_tint(theme, a), surface_stroke(theme, 0.15), theme.primary_color(0.92))
                };

                let bg = dc.CreateSolidColorBrush(&bg_col, None)?;
                let rim = dc.CreateSolidColorBrush(&rim_col, None)?;
                let fg = dc.CreateSolidColorBrush(&fg_col, None)?;
                dc.FillRoundedRectangle(&rr, &bg);
                dc.DrawRoundedRectangle(&rr, &rim, 1.0 / self.metrics.scale, None);
                self.draw_text(dc, &label, &self.btn_fmt, r, &fg, false, 0.0)?;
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
                D2D_SIZE_U { width: art.width, height: art.height },
                Some(art.bgra.as_ptr() as *const _),
                art.width * 4,
                &props,
            )?;
            let flow = dc.CreateBitmap(
                D2D_SIZE_U { width: art.flow_dim, height: art.flow_dim },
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
    fn draw_art(
        &mut self,
        dc: &ID2D1DeviceContext,
        rect: D2D_RECT_F,
        artwork: Option<&DecodedArtwork>,
        accent: AccentColor,
        radius: f32,
        scale: f32,
        hovered: bool,
    ) -> Result<()> {
        let rr = D2D1_ROUNDED_RECT { rect, radiusX: radius, radiusY: radius };
        unsafe {
            if let Some(art) = artwork {
                self.ensure_artwork_bitmaps(dc, Some(art))?;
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
                        a: 0.72,
                    },
                    None,
                )?;
                dc.FillRoundedRectangle(&rr, &bg);
                let fg = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.90, g: 0.94, b: 0.99, a: 0.85 }, None)?;
                let cx = (rect.left + rect.right) * 0.5;
                let cy = (rect.top + rect.bottom) * 0.5;
                for (dx, hh) in [(-7.5f32, 5.0f32), (0.0, 7.6), (7.5, 10.2)] {
                    dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F { left: cx + dx - 1.9, top: cy - hh, right: cx + dx + 1.9, bottom: cy + hh },
                            radiusX: 1.9,
                            radiusY: 1.9,
                        },
                        &fg,
                    );
                }
            }

            let px = 1.0 / scale;
            let rim = dc.CreateSolidColorBrush(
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
            dc.DrawRoundedRectangle(&rr, &rim, if hovered { (px * 1.6).max(1.25) } else { px }, None);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text(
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
                    DWRITE_TEXT_RANGE { startPosition: 0, length: wide.len() as u32 },
                );
            }
            if shadow_alpha > 0.02 {
                let sh = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: shadow_alpha }, None)?;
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

    pub fn redraw_shadow(&self) -> Result<()> {
        let interop: ICompositionDrawingSurfaceInterop = self.shadow_surface.cast()?;
        let mut offset = POINT::default();
        let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
        let res = unsafe {
            let dpi = self.metrics.dpi as f32;
            dc.SetDpi(dpi, dpi);
            let s = self.metrics.scale;
            dc.SetTransform(&Matrix3x2::translation(offset.x as f32 / s, offset.y as f32 / s));
            dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));

            let pad = MENU_SHADOW_PAD_DP;
            let brush = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.01 }, None)?;
            const STEPS: usize = 24;
            for i in 0..STEPS {
                let t = i as f32 / (STEPS - 1) as f32;
                let spread = 18.0 * (1.0 - t);
                let dy = 7.0 * (1.0 - t) + 0.5;
                let alpha = 0.008 + 0.022 * t * t;
                brush.SetColor(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: alpha });
                dc.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: pad - spread,
                            top: pad - spread + dy,
                            right: pad + MENU_W_DP + spread,
                            bottom: pad + MENU_H_DP + spread + dy,
                        },
                        radiusX: self.corner_radius_dp + spread * 0.60,
                        radiusY: self.corner_radius_dp + spread * 0.60,
                    },
                    &brush,
                );
            }
            Ok(())
        };
        let end_res = unsafe { interop.EndDraw() };
        res.and(end_res)
    }
}

fn format_duration_secs(ms: u32) -> String {
    let secs = ms as f32 / 1000.0;
    if (secs - secs.round()).abs() < 0.05 {
        format!("{:.0}s", secs)
    } else {
        format!("{:.1}s", secs)
    }
}

fn inner_card_bg(theme: &Theme) -> D2D1_COLOR_F {
    if theme.is_light {
        D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.32 }
    } else if theme.id == "windows-11" {
        D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.055 }
    } else {
        D2D1_COLOR_F { r: 0.02, g: 0.03, b: 0.05, a: 0.22 }
    }
}

fn surface_tint(theme: &Theme, alpha: f32) -> D2D1_COLOR_F {
    if theme.is_light {
        D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: alpha }
    } else {
        D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: alpha }
    }
}

fn surface_stroke(theme: &Theme, alpha: f32) -> D2D1_COLOR_F {
    if theme.is_light {
        D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: alpha * 0.9 }
    } else {
        D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: alpha }
    }
}

fn rect_paused_badge() -> D2D_RECT_F {
    D2D_RECT_F { left: 128.0, top: 14.0, right: 176.0, bottom: 30.0 }
}

fn rect_close() -> D2D_RECT_F {
    D2D_RECT_F { left: MENU_W_DP - 38.0, top: 9.0, right: MENU_W_DP - 12.0, bottom: 35.0 }
}

fn rect_minimize() -> D2D_RECT_F {
    D2D_RECT_F { left: MENU_W_DP - 68.0, top: 9.0, right: MENU_W_DP - 42.0, bottom: 35.0 }
}

fn rect_now_playing_card() -> D2D_RECT_F {
    D2D_RECT_F { left: 14.0, top: 46.0, right: MENU_W_DP - 14.0, bottom: 132.0 }
}

fn rect_now_playing_art() -> D2D_RECT_F {
    let card = rect_now_playing_card();
    D2D_RECT_F {
        left: card.left + 11.0,
        top: card.top + 11.0,
        right: card.left + 65.0,
        bottom: card.top + 65.0,
    }
}

fn rect_now_playing_text() -> D2D_RECT_F {
    let card = rect_now_playing_card();
    let art = rect_now_playing_art();
    D2D_RECT_F {
        left: art.right + 10.0,
        top: card.top + 8.0,
        right: rect_media_prev().left - 6.0,
        bottom: card.top + 48.0,
    }
}

fn now_playing_progress_x() -> (f32, f32) {
    let card = rect_now_playing_card();
    let art = rect_now_playing_art();
    let left = art.right + 12.0;
    let right = card.right - 12.0 - 40.0;
    (left, right)
}

fn rect_now_playing_progress_hit() -> D2D_RECT_F {
    let card = rect_now_playing_card();
    let (bl, br) = now_playing_progress_x();
    let bar_y = card.bottom - 14.0;
    D2D_RECT_F {
        left: bl - 4.0,
        top: bar_y - 10.0,
        right: br + 4.0,
        bottom: card.bottom,
    }
}

fn rect_media_next() -> D2D_RECT_F {
    D2D_RECT_F { left: MENU_W_DP - 50.0, top: 62.0, right: MENU_W_DP - 26.0, bottom: 86.0 }
}

fn rect_media_play() -> D2D_RECT_F {
    D2D_RECT_F { left: MENU_W_DP - 76.0, top: 62.0, right: MENU_W_DP - 52.0, bottom: 86.0 }
}

fn rect_media_prev() -> D2D_RECT_F {
    D2D_RECT_F { left: MENU_W_DP - 102.0, top: 62.0, right: MENU_W_DP - 78.0, bottom: 86.0 }
}

fn rect_theme_row() -> D2D_RECT_F {
    D2D_RECT_F { left: 14.0, top: 142.0, right: MENU_W_DP - 14.0, bottom: 190.0 }
}

fn rect_theme_prev() -> D2D_RECT_F {
    let tr = rect_theme_row();
    D2D_RECT_F { left: tr.right - 168.0, top: tr.top + 9.0, right: tr.right - 146.0, bottom: tr.bottom - 9.0 }
}

fn rect_theme_next() -> D2D_RECT_F {
    let tr = rect_theme_row();
    D2D_RECT_F { left: tr.right - 34.0, top: tr.top + 9.0, right: tr.right - 12.0, bottom: tr.bottom - 9.0 }
}

fn rect_dur_row() -> D2D_RECT_F {
    D2D_RECT_F { left: 14.0, top: 190.0, right: MENU_W_DP - 14.0, bottom: 238.0 }
}

fn rect_dur_prev() -> D2D_RECT_F {
    let dr = rect_dur_row();
    D2D_RECT_F { left: dr.right - 122.0, top: dr.top + 9.0, right: dr.right - 100.0, bottom: dr.bottom - 9.0 }
}

fn rect_dur_next() -> D2D_RECT_F {
    let dr = rect_dur_row();
    D2D_RECT_F { left: dr.right - 34.0, top: dr.top + 9.0, right: dr.right - 12.0, bottom: dr.bottom - 9.0 }
}

fn rect_toggle_row(idx: usize) -> D2D_RECT_F {
    let top = 238.0 + (idx as f32) * 43.0;
    D2D_RECT_F { left: 14.0, top, right: MENU_W_DP - 14.0, bottom: top + 43.0 }
}

fn rect_btn_preview() -> D2D_RECT_F {
    D2D_RECT_F { left: 14.0, top: 550.0, right: 120.0, bottom: 586.0 }
}

fn rect_btn_themes() -> D2D_RECT_F {
    D2D_RECT_F { left: 128.0, top: 550.0, right: 206.0, bottom: 586.0 }
}

fn rect_btn_update() -> D2D_RECT_F {
    D2D_RECT_F { left: 214.0, top: 550.0, right: 298.0, bottom: 586.0 }
}

fn rect_btn_quit() -> D2D_RECT_F {
    D2D_RECT_F { left: 306.0, top: 550.0, right: MENU_W_DP - 14.0, bottom: 586.0 }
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
    brush.SetSourceParameter(h!("backdrop"), &host_backdrop).ok()?;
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
