use windows::Foundation::TimeSpan;
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::Effects::IGraphicsEffectSource;
use windows::System::DispatcherQueueController;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    AnimationIterationBehavior, CompositionDrawingSurface, CompositionEffectBrush,
    CompositionEffectSourceParameter, CompositionGraphicsDevice, CompositionRoundedRectangleGeometry,
    Compositor, ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory, ID2D1Device, ID2D1DeviceContext,
    ID2D1Factory1,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Composition::{
    ICompositorDesktopInterop, ICompositorInterop, ICompositionDrawingSurfaceInterop,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows_core::{Interface, Result, h};
use windows_numerics::{Vector2, Vector3};

use crate::blur_effect::GaussianBlurEffect;
use crate::theme::{FlyinLayout, Theme};

pub const HOST_PAD_X_DP: f32 = 28.0;
pub const HOST_PAD_BOTTOM_DP: f32 = 34.0;

#[derive(Debug, Clone, Copy)]
pub struct LayoutMetrics {
    pub dpi: u32,
    pub scale: f32,
    pub pill_w_dp: f32,
    pub pill_h_dp: f32,
    pub host_w_dp: f32,
    pub host_h_dp: f32,
    pub pill_w_px: f32,
    pub pill_h_px: f32,
    pub host_w_px: f32,
    pub host_h_px: f32,
    pub pill_left_px: f32,
    pub top_margin_px: f32,
    pub shadow_pad_px: f32,
    pub dock_top: bool,
}

impl LayoutMetrics {
    pub fn compute(dpi: u32, config_top_margin_dp: f32, interactive: bool, theme: &Theme) -> Self {
        let scale = (dpi as f32 / 96.0).max(1.0);
        let pill_w_dp = theme.effective_pill_width(interactive);
        let pill_h_dp = theme.pill_height;
        let top_margin_dp = theme.effective_top_margin(config_top_margin_dp);
        let host_w_dp = pill_w_dp + HOST_PAD_X_DP * 2.0;
        let host_h_dp = top_margin_dp + pill_h_dp + HOST_PAD_BOTTOM_DP;

        let pill_w_px = (pill_w_dp * scale).round();
        let pill_h_px = (pill_h_dp * scale).round();
        let host_w_px = (host_w_dp * scale).round();
        let host_h_px = (host_h_dp * scale).round();
        let pill_left_px = ((host_w_px - pill_w_px) * 0.5).round();
        let top_margin_px = (top_margin_dp * scale).round();
        let shadow_pad_px = (24.0 * scale).round();

        Self {
            dpi,
            scale,
            pill_w_dp,
            pill_h_dp,
            host_w_dp,
            host_h_dp,
            pill_w_px,
            pill_h_px,
            host_w_px,
            host_h_px,
            pill_left_px,
            top_margin_px,
            shadow_pad_px,
            dock_top: theme.dock_top,
        }
    }

    /// Sleek compact standalone Volume OSD dimensions inheriting the active theme's form factor.
    pub fn compute_volume_pill(dpi: u32, config_top_margin_dp: f32, theme: &Theme) -> Self {
        let scale = (dpi as f32 / 96.0).max(1.0);
        let (pill_w_dp, pill_h_dp) = match theme.layout {
            FlyinLayout::Notch => (240.0, 44.0),
            FlyinLayout::CompactBar => (228.0, 40.0),
            FlyinLayout::AlbumCard => (270.0, 56.0),
            FlyinLayout::Standard => (254.0, 48.0),
        };
        let top_margin_dp = theme.effective_top_margin(config_top_margin_dp);
        let host_w_dp = pill_w_dp + HOST_PAD_X_DP * 2.0;
        let host_h_dp = top_margin_dp + pill_h_dp + HOST_PAD_BOTTOM_DP;

        let pill_w_px = (pill_w_dp * scale).round();
        let pill_h_px = (pill_h_dp * scale).round();
        let host_w_px = (host_w_dp * scale).round();
        let host_h_px = (host_h_dp * scale).round();
        let pill_left_px = ((host_w_px - pill_w_px) * 0.5).round();
        let top_margin_px = (top_margin_dp * scale).round();
        let shadow_pad_px = (24.0 * scale).round();

        Self {
            dpi,
            scale,
            pill_w_dp,
            pill_h_dp,
            host_w_dp,
            host_h_dp,
            pill_w_px,
            pill_h_px,
            host_w_px,
            host_h_px,
            pill_left_px,
            top_margin_px,
            shadow_pad_px,
            dock_top: theme.dock_top,
        }
    }
}

pub struct GlassCompositor {
    _dq_controller: DispatcherQueueController,
    compositor: Compositor,
    _target: DesktopWindowTarget,
    _d3d_device: ID3D11Device,
    d2d_factory: ID2D1Factory1,
    d2d_device: ID2D1Device,
    graphics_device: CompositionGraphicsDevice,

    host_root: ContainerVisual,
    pill_root: ContainerVisual,
    shadow_visual: SpriteVisual,
    shadow_surface: CompositionDrawingSurface,
    glass_container: ContainerVisual,
    clip_geometry: CompositionRoundedRectangleGeometry,
    backdrop_visual: SpriteVisual,
    backdrop_blur_brush: Option<CompositionEffectBrush>,
    ui_visual: SpriteVisual,
    ui_surface: CompositionDrawingSurface,

    pub has_live_backdrop: bool,
    pub metrics: LayoutMetrics,
    blur_radius: f32,
    corner_radius_dp: f32,
}

impl GlassCompositor {
    pub fn new(
        hwnd: HWND,
        metrics: LayoutMetrics,
        blur_radius: f32,
        corner_radius_dp: f32,
    ) -> Result<Self> {
        let dq_controller = unsafe {
            CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_STA,
            })?
        };

        let compositor = Compositor::new()?;
        let desktop_interop: ICompositorDesktopInterop = compositor.cast()?;
        let target = unsafe { desktop_interop.CreateDesktopWindowTarget(hwnd, true)? };

        let (d3d_device, d2d_factory, d2d_device) = create_graphics_devices()?;
        let comp_interop: ICompositorInterop = compositor.cast()?;
        let graphics_device = unsafe { comp_interop.CreateGraphicsDevice(&d2d_device)? };

        let host_root = compositor.CreateContainerVisual()?;
        host_root.SetSize(Vector2::new(metrics.host_w_px, metrics.host_h_px))?;
        target.SetRoot(&host_root)?;

        // Pill root animates Offset, Scale, and Opacity directly on the DWM GPU compositor thread.
        let pill_root = compositor.CreateContainerVisual()?;
        pill_root.SetSize(Vector2::new(metrics.pill_w_px, metrics.pill_h_px))?;
        pill_root.SetCenterPoint(Vector3::new(metrics.pill_w_px * 0.5, 0.0, 0.0))?;
        pill_root.SetOffset(Vector3::new(
            metrics.pill_left_px,
            -(metrics.pill_h_px + 24.0 * metrics.scale),
            0.0,
        ))?;
        pill_root.SetOpacity(0.0)?;
        host_root.Children()?.InsertAtTop(&pill_root)?;

        // Layer 1: Soft ambient elevation shadow behind the clipped pill.
        let shadow_w = metrics.pill_w_px + metrics.shadow_pad_px * 2.0;
        let shadow_h = metrics.pill_h_px + metrics.shadow_pad_px * 2.0;
        let shadow_surface = graphics_device.CreateDrawingSurface(
            windows::Foundation::Size {
                Width: shadow_w,
                Height: shadow_h,
            },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        let shadow_brush = compositor.CreateSurfaceBrushWithSurface(&shadow_surface)?;
        let shadow_visual = compositor.CreateSpriteVisual()?;
        shadow_visual.SetSize(Vector2::new(shadow_w, shadow_h))?;
        shadow_visual.SetOffset(Vector3::new(
            -metrics.shadow_pad_px,
            -metrics.shadow_pad_px + 5.0 * metrics.scale,
            0.0,
        ))?;
        shadow_visual.SetBrush(&shadow_brush)?;
        pill_root.Children()?.InsertAtTop(&shadow_visual)?;

        // Layer 2: Rounded-capsule clipped glass container (backdrop blur + D2D UI surface).
        let glass_container = compositor.CreateContainerVisual()?;
        glass_container.SetSize(Vector2::new(metrics.pill_w_px, metrics.pill_h_px))?;

        let clamped_corner = corner_radius_dp.min(metrics.pill_h_dp * 0.5);
        let clip_geometry = compositor.CreateRoundedRectangleGeometry()?;
        let r_px = clamped_corner * metrics.scale;
        if metrics.dock_top {
            clip_geometry.SetOffset(Vector2::new(0.0, -r_px))?;
            clip_geometry.SetSize(Vector2::new(metrics.pill_w_px, metrics.pill_h_px + r_px))?;
        } else {
            clip_geometry.SetOffset(Vector2::new(0.0, 0.0))?;
            clip_geometry.SetSize(Vector2::new(metrics.pill_w_px, metrics.pill_h_px))?;
        }
        clip_geometry.SetCornerRadius(Vector2::new(r_px, r_px))?;
        let clip = compositor.CreateGeometricClipWithGeometry(&clip_geometry)?;
        glass_container.SetClip(&clip)?;
        pill_root.Children()?.InsertAtTop(&glass_container)?;

        // Layer 2a: Live desktop frosted Gaussian blur via HostBackdropBrush.
        let backdrop_visual = compositor.CreateSpriteVisual()?;
        backdrop_visual.SetSize(Vector2::new(metrics.pill_w_px, metrics.pill_h_px))?;
        let backdrop_blur_brush = create_host_blur_brush(&compositor, blur_radius * metrics.scale);
        let has_live_backdrop = if let Some(ref brush) = backdrop_blur_brush {
            backdrop_visual.SetBrush(brush).is_ok()
        } else {
            false
        };
        glass_container.Children()?.InsertAtTop(&backdrop_visual)?;

        // Layer 2b: Hardware Direct2D UI surface (obsidian tint, album art, Segoe UI Variable, timeline, rim).
        let ui_surface = graphics_device.CreateDrawingSurface(
            windows::Foundation::Size {
                Width: metrics.pill_w_px,
                Height: metrics.pill_h_px,
            },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        let ui_brush = compositor.CreateSurfaceBrushWithSurface(&ui_surface)?;
        let ui_visual = compositor.CreateSpriteVisual()?;
        ui_visual.SetSize(Vector2::new(metrics.pill_w_px, metrics.pill_h_px))?;
        ui_visual.SetBrush(&ui_brush)?;
        glass_container.Children()?.InsertAtTop(&ui_visual)?;

        let this = Self {
            _dq_controller: dq_controller,
            compositor,
            _target: target,
            _d3d_device: d3d_device,
            d2d_factory,
            d2d_device,
            graphics_device,
            host_root,
            pill_root,
            shadow_visual,
            shadow_surface,
            glass_container,
            clip_geometry,
            backdrop_visual,
            backdrop_blur_brush,
            ui_visual,
            ui_surface,
            has_live_backdrop,
            metrics,
            blur_radius,
            corner_radius_dp: clamped_corner,
        };
        let _ = this.redraw_shadow();
        Ok(this)
    }

    pub fn d2d_factory(&self) -> &ID2D1Factory1 {
        &self.d2d_factory
    }

    pub fn compositor(&self) -> &Compositor {
        &self.compositor
    }

    pub fn graphics_device(&self) -> &CompositionGraphicsDevice {
        &self.graphics_device
    }

    pub fn update_layout(
        &mut self,
        metrics: LayoutMetrics,
        blur_radius: f32,
        corner_radius_dp: f32,
    ) -> Result<()> {
        let clamped_corner = corner_radius_dp.min(metrics.pill_h_dp * 0.5);
        let size_changed = (self.metrics.pill_w_px - metrics.pill_w_px).abs() > 0.5
            || (self.metrics.pill_h_px - metrics.pill_h_px).abs() > 0.5
            || (self.metrics.scale - metrics.scale).abs() > 0.01
            || (self.metrics.host_w_px - metrics.host_w_px).abs() > 0.5
            || (self.metrics.host_h_px - metrics.host_h_px).abs() > 0.5;
        let corner_changed = (self.corner_radius_dp - clamped_corner).abs() > 0.25
            || self.metrics.dock_top != metrics.dock_top;
        let blur_changed = (self.blur_radius - blur_radius).abs() > 0.25
            || (self.metrics.scale - metrics.scale).abs() > 0.01;

        if size_changed || corner_changed {
            self.host_root
                .SetSize(Vector2::new(metrics.host_w_px, metrics.host_h_px))?;
            self.pill_root
                .SetSize(Vector2::new(metrics.pill_w_px, metrics.pill_h_px))?;
            self.pill_root
                .SetCenterPoint(Vector3::new(metrics.pill_w_px * 0.5, 0.0, 0.0))?;

            let shadow_w = metrics.pill_w_px + metrics.shadow_pad_px * 2.0;
            let shadow_h = metrics.pill_h_px + metrics.shadow_pad_px * 2.0;
            if size_changed {
                self.shadow_surface.Resize(windows::Graphics::SizeInt32 {
                    Width: shadow_w as i32,
                    Height: shadow_h as i32,
                })?;
                self.shadow_visual
                    .SetSize(Vector2::new(shadow_w, shadow_h))?;
                self.shadow_visual.SetOffset(Vector3::new(
                    -metrics.shadow_pad_px,
                    -metrics.shadow_pad_px + 5.0 * metrics.scale,
                    0.0,
                ))?;
            }

            self.glass_container
                .SetSize(Vector2::new(metrics.pill_w_px, metrics.pill_h_px))?;
            let r_px = clamped_corner * metrics.scale;
            if metrics.dock_top {
                self.clip_geometry.SetOffset(Vector2::new(0.0, -r_px))?;
                self.clip_geometry
                    .SetSize(Vector2::new(metrics.pill_w_px, metrics.pill_h_px + r_px))?;
            } else {
                self.clip_geometry.SetOffset(Vector2::new(0.0, 0.0))?;
                self.clip_geometry
                    .SetSize(Vector2::new(metrics.pill_w_px, metrics.pill_h_px))?;
            }
            self.clip_geometry.SetCornerRadius(Vector2::new(r_px, r_px))?;

            if size_changed {
                self.backdrop_visual
                    .SetSize(Vector2::new(metrics.pill_w_px, metrics.pill_h_px))?;
                self.ui_surface.Resize(windows::Graphics::SizeInt32 {
                    Width: metrics.pill_w_px as i32,
                    Height: metrics.pill_h_px as i32,
                })?;
                self.ui_visual
                    .SetSize(Vector2::new(metrics.pill_w_px, metrics.pill_h_px))?;
            }
        }

        // Commit state only after all fallible Composition calls succeed so device-reset errors retry cleanly.
        self.metrics = metrics;
        self.blur_radius = blur_radius;
        self.corner_radius_dp = clamped_corner;

        if size_changed || corner_changed {
            let _ = self.redraw_shadow();
        }

        if blur_changed {
            self.backdrop_blur_brush =
                create_host_blur_brush(&self.compositor, blur_radius * metrics.scale);
            self.has_live_backdrop = if let Some(ref brush) = self.backdrop_blur_brush {
                self.backdrop_visual.SetBrush(brush).is_ok()
            } else {
                false
            };
        }

        Ok(())
    }

    /// Snap visual smoothly to resting visible coordinates (e.g. if layout width changed while open).
    pub fn snap_to_visible(&self) -> Result<()> {
        self.pill_root.SetOffset(Vector3::new(
            self.metrics.pill_left_px,
            self.metrics.top_margin_px,
            0.0,
        ))?;
        self.pill_root.SetScale(Vector3::new(1.0, 1.0, 1.0))?;
        self.pill_root.SetOpacity(1.0)?;
        Ok(())
    }

    /// GPU-composited smooth slide-in + micro-scale + fade-in from top-center.
    /// When `from_hiding` is true, omits keyframe `0.0` so DWM smoothly reverses from current state.
    pub fn animate_in(&self, from_hiding: bool) -> Result<()> {
        let ease_out = self
            .compositor
            .CreateCubicBezierEasingFunction(Vector2::new(0.16, 1.0), Vector2::new(0.30, 1.0))?;

        let start_y = -(self.metrics.pill_h_px + 22.0 * self.metrics.scale);
        let end_y = self.metrics.top_margin_px;

        let offset_anim = self.compositor.CreateVector3KeyFrameAnimation()?;
        if !from_hiding {
            offset_anim
                .InsertKeyFrame(0.0, Vector3::new(self.metrics.pill_left_px, start_y, 0.0))?;
        }
        offset_anim.InsertKeyFrameWithEasingFunction(
            1.0,
            Vector3::new(self.metrics.pill_left_px, end_y, 0.0),
            &ease_out,
        )?;
        offset_anim.SetDuration(ms(if from_hiding { 260 } else { 380 }))?;
        offset_anim.SetIterationBehavior(AnimationIterationBehavior::Count)?;

        let scale_anim = self.compositor.CreateVector3KeyFrameAnimation()?;
        if !from_hiding {
            scale_anim.InsertKeyFrame(0.0, Vector3::new(0.94, 0.94, 1.0))?;
        }
        scale_anim.InsertKeyFrameWithEasingFunction(1.0, Vector3::new(1.0, 1.0, 1.0), &ease_out)?;
        scale_anim.SetDuration(ms(if from_hiding { 240 } else { 360 }))?;

        let opacity_anim = self.compositor.CreateScalarKeyFrameAnimation()?;
        if !from_hiding {
            opacity_anim.InsertKeyFrame(0.0, 0.0)?;
        }
        opacity_anim.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease_out)?;
        opacity_anim.SetDuration(ms(if from_hiding { 180 } else { 230 }))?;

        self.pill_root.StartAnimation(h!("Offset"), &offset_anim)?;
        self.pill_root.StartAnimation(h!("Scale"), &scale_anim)?;
        self.pill_root.StartAnimation(h!("Opacity"), &opacity_anim)?;
        Ok(())
    }

    /// GPU-composited smooth slide-out + subtle scale-down + fade-out back to top bezel.
    pub fn animate_out(&self) -> Result<()> {
        let ease_in = self
            .compositor
            .CreateCubicBezierEasingFunction(Vector2::new(0.42, 0.0), Vector2::new(1.0, 1.0))?;

        let end_y = -(self.metrics.pill_h_px + 18.0 * self.metrics.scale);

        let offset_anim = self.compositor.CreateVector3KeyFrameAnimation()?;
        offset_anim.InsertKeyFrameWithEasingFunction(
            1.0,
            Vector3::new(self.metrics.pill_left_px, end_y, 0.0),
            &ease_in,
        )?;
        offset_anim.SetDuration(ms(260))?;

        let scale_anim = self.compositor.CreateVector3KeyFrameAnimation()?;
        scale_anim.InsertKeyFrameWithEasingFunction(
            1.0,
            Vector3::new(0.96, 0.96, 1.0),
            &ease_in,
        )?;
        scale_anim.SetDuration(ms(240))?;

        let opacity_anim = self.compositor.CreateScalarKeyFrameAnimation()?;
        opacity_anim.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease_in)?;
        opacity_anim.SetDuration(ms(200))?;

        self.pill_root.StartAnimation(h!("Offset"), &offset_anim)?;
        self.pill_root.StartAnimation(h!("Scale"), &scale_anim)?;
        self.pill_root.StartAnimation(h!("Opacity"), &opacity_anim)?;
        Ok(())
    }

    /// Direct 1:1 GPU-composited offset/fade tracking during an interactive swipe-up gesture.
    pub fn set_swipe_offset(&self, delta_y_px: f32) -> Result<()> {
        let y = self.metrics.top_margin_px + delta_y_px;
        let travel = (self.metrics.pill_h_px + self.metrics.top_margin_px).max(1.0);
        let up_frac = ((-delta_y_px) / travel).clamp(0.0, 1.0);
        let opacity = (1.0 - up_frac * 0.72).clamp(0.22, 1.0);
        let scale = 1.0 - up_frac * 0.04;
        self.pill_root
            .SetOffset(Vector3::new(self.metrics.pill_left_px, y, 0.0))?;
        self.pill_root.SetScale(Vector3::new(scale, scale, 1.0))?;
        self.pill_root.SetOpacity(opacity)?;
        Ok(())
    }

    /// Smoothly finishes dismissing the fly-in upward from its current swipe position.
    /// Returns the animation duration in milliseconds.
    pub fn animate_swipe_dismiss(&self, current_delta_y_px: f32) -> Result<u32> {
        let ease_out = self
            .compositor
            .CreateCubicBezierEasingFunction(Vector2::new(0.22, 1.0), Vector2::new(0.36, 1.0))?;

        let end_y = -(self.metrics.pill_h_px + 20.0 * self.metrics.scale);
        let cur_y = self.metrics.top_margin_px + current_delta_y_px;
        let full_travel = (self.metrics.top_margin_px - end_y).max(1.0);
        let rem_frac = ((cur_y - end_y) / full_travel).clamp(0.25, 1.0);
        let dur_ms = (140.0 + rem_frac * 80.0).round() as u32;

        let offset_anim = self.compositor.CreateVector3KeyFrameAnimation()?;
        offset_anim.InsertKeyFrameWithEasingFunction(
            1.0,
            Vector3::new(self.metrics.pill_left_px, end_y, 0.0),
            &ease_out,
        )?;
        offset_anim.SetDuration(ms(dur_ms as i64))?;

        let scale_anim = self.compositor.CreateVector3KeyFrameAnimation()?;
        scale_anim.InsertKeyFrameWithEasingFunction(
            1.0,
            Vector3::new(0.95, 0.95, 1.0),
            &ease_out,
        )?;
        scale_anim.SetDuration(ms(dur_ms as i64))?;

        let opacity_anim = self.compositor.CreateScalarKeyFrameAnimation()?;
        opacity_anim.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease_out)?;
        opacity_anim.SetDuration(ms((dur_ms.saturating_sub(25)).max(100) as i64))?;

        self.pill_root.StartAnimation(h!("Offset"), &offset_anim)?;
        self.pill_root.StartAnimation(h!("Scale"), &scale_anim)?;
        self.pill_root.StartAnimation(h!("Opacity"), &opacity_anim)?;
        Ok(dur_ms)
    }

    /// Spring-returns the fly-in smoothly back to resting position if a swipe-up was released early.
    pub fn animate_swipe_snap_back(&self) -> Result<()> {
        let ease_out = self
            .compositor
            .CreateCubicBezierEasingFunction(Vector2::new(0.16, 1.0), Vector2::new(0.30, 1.0))?;

        let offset_anim = self.compositor.CreateVector3KeyFrameAnimation()?;
        offset_anim.InsertKeyFrameWithEasingFunction(
            1.0,
            Vector3::new(self.metrics.pill_left_px, self.metrics.top_margin_px, 0.0),
            &ease_out,
        )?;
        offset_anim.SetDuration(ms(220))?;

        let scale_anim = self.compositor.CreateVector3KeyFrameAnimation()?;
        scale_anim.InsertKeyFrameWithEasingFunction(1.0, Vector3::new(1.0, 1.0, 1.0), &ease_out)?;
        scale_anim.SetDuration(ms(220))?;

        let opacity_anim = self.compositor.CreateScalarKeyFrameAnimation()?;
        opacity_anim.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease_out)?;
        opacity_anim.SetDuration(ms(180))?;

        self.pill_root.StartAnimation(h!("Offset"), &offset_anim)?;
        self.pill_root.StartAnimation(h!("Scale"), &scale_anim)?;
        self.pill_root.StartAnimation(h!("Opacity"), &opacity_anim)?;
        Ok(())
    }

    /// Begins a hardware Direct2D draw pass into the pill UI surface.
    pub fn draw_ui<F>(&self, draw_fn: F) -> Result<()>
    where
        F: FnOnce(&ID2D1DeviceContext, LayoutMetrics, bool) -> Result<()>,
    {
        let interop: ICompositionDrawingSurfaceInterop = self.ui_surface.cast()?;
        let mut offset = POINT::default();
        let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
        unsafe {
            let dpi = self.metrics.dpi as f32;
            dc.SetDpi(dpi, dpi);
            let scale = self.metrics.scale;
            dc.SetTransform(&windows_numerics::Matrix3x2::translation(
                offset.x as f32 / scale,
                offset.y as f32 / scale,
            ));
        }
        let res = draw_fn(&dc, self.metrics, self.has_live_backdrop);
        let end_res = unsafe { interop.EndDraw() };
        res.and(end_res)
    }

    /// Re-initializes the underlying Direct3D/Direct2D devices after a GPU reset while
    /// preserving `self.d2d_factory` so device-independent geometries/stroke styles stay valid.
    pub fn recover_device(&mut self) -> Result<()> {
        let (d3d_device, d2d_device) = create_d3d_and_d2d_device(&self.d2d_factory)?;
        let graphics_interop: windows::Win32::System::WinRT::Composition::ICompositionGraphicsDeviceInterop =
            self.graphics_device.cast()?;
        unsafe {
            graphics_interop.SetRenderingDevice(&d2d_device)?;
        }
        self._d3d_device = d3d_device;
        self.d2d_device = d2d_device;
        let _ = self.redraw_shadow();
        Ok(())
    }

    /// Pre-renders a crisp, multi-layer soft ambient elevation shadow behind the glass pill.
    fn redraw_shadow(&self) -> Result<()> {
        use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
        use windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT;

        let interop: ICompositionDrawingSurfaceInterop = self.shadow_surface.cast()?;
        let mut offset = POINT::default();
        let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
        let res = unsafe {
            let dpi = self.metrics.dpi as f32;
            dc.SetDpi(dpi, dpi);
            let s = self.metrics.scale;
            dc.SetTransform(&windows_numerics::Matrix3x2::translation(
                offset.x as f32 / s,
                offset.y as f32 / s,
            ));
            dc.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            let pad = self.metrics.shadow_pad_px / s;
            let w = self.metrics.pill_w_dp;
            let h = self.metrics.pill_h_dp;
            let brush = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.01 },
                None,
            )?;

            // Smooth 24-layer Gaussian-weighted elevation shadow reusing one solid brush.
            const STEPS: usize = 24;
            for i in 0..STEPS {
                let t = i as f32 / (STEPS - 1) as f32; // 0.0 (outer) -> 1.0 (inner)
                let spread = 17.0 * (1.0 - t);
                let dy = 6.5 * (1.0 - t) + 0.5;
                let alpha = 0.008 + 0.022 * t * t;
                brush.SetColor(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: alpha,
                });
                let top_edge = if self.metrics.dock_top {
                    pad - self.corner_radius_dp
                } else {
                    pad - spread + dy
                };
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: pad - spread,
                        top: top_edge,
                        right: pad + w + spread,
                        bottom: pad + h + spread + dy,
                    },
                    radiusX: self.corner_radius_dp + spread * 0.60,
                    radiusY: self.corner_radius_dp + spread * 0.60,
                };
                dc.FillRoundedRectangle(&rr, &brush);
            }
            Ok(())
        };
        let end_res = unsafe { interop.EndDraw() };
        res.and(end_res)
    }

    pub fn pill_rect_in_client_px(&self) -> (i32, i32, i32, i32) {
        let l = self.metrics.pill_left_px.round() as i32;
        let t = self.metrics.top_margin_px.round() as i32;
        let r = l + self.metrics.pill_w_px.round() as i32;
        let b = t + self.metrics.pill_h_px.round() as i32;
        (l, t, r, b)
    }
}

fn create_graphics_devices() -> Result<(ID3D11Device, ID2D1Factory1, ID2D1Device)> {
    let d2d_factory: ID2D1Factory1 =
        unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
    let (d3d_device, d2d_device) = create_d3d_and_d2d_device(&d2d_factory)?;
    Ok((d3d_device, d2d_factory, d2d_device))
}

fn create_d3d_and_d2d_device(d2d_factory: &ID2D1Factory1) -> Result<(ID3D11Device, ID2D1Device)> {
    let feature_levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];

    let mut d3d_device: Option<ID3D11Device> = None;
    let hw = unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            windows::Win32::Foundation::HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&feature_levels),
            D3D11_SDK_VERSION,
            Some(&mut d3d_device),
            None,
            None,
        )
    };
    if hw.is_err() {
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                None,
            )?;
        }
    }
    let d3d_device = d3d_device.ok_or_else(windows_core::Error::from_thread)?;
    let dxgi_device: IDXGIDevice = d3d_device.cast()?;
    let d2d_device = unsafe { d2d_factory.CreateDevice(&dxgi_device)? };
    Ok((d3d_device, d2d_device))
}

fn create_host_blur_brush(
    compositor: &Compositor,
    blur_amount_px: f32,
) -> Option<CompositionEffectBrush> {
    let host_backdrop = compositor.CreateHostBackdropBrush().ok()?;
    let source_param = CompositionEffectSourceParameter::Create(h!("backdrop")).ok()?;
    let source: IGraphicsEffectSource = source_param.cast().ok()?;
    let blur_effect = GaussianBlurEffect::new("Blur", blur_amount_px.clamp(0.0, 64.0), source);
    let factory = compositor.CreateEffectFactory(&blur_effect).ok()?;
    let brush = factory.CreateBrush().ok()?;
    brush
        .SetSourceParameter(h!("backdrop"), &host_backdrop)
        .ok()?;
    Some(brush)
}

fn ms(millis: i64) -> TimeSpan {
    TimeSpan {
        Duration: millis * 10_000,
    }
}
