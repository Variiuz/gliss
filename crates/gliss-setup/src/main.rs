#![windows_subsystem = "windows"]

mod blur_effect;

use std::cell::RefCell;
use std::env;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::Effects::IGraphicsEffectSource;
use windows::System::DispatcherQueueController;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionDrawingSurface, CompositionEffectBrush, CompositionEffectSourceParameter,
    CompositionGraphicsDevice, Compositor,
};
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_BRUSH_PROPERTIES1, D2D1_BITMAP_PROPERTIES1,
    D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_CAP_STYLE_ROUND,
    D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED, D2D1_COLOR_SPACE_SRGB, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_LINE_JOIN_ROUND, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES1, D2D1CreateFactory, ID2D1Device,
    ID2D1DeviceContext, ID2D1Factory1, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, ScreenToClient,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::Win32::System::WinRT::Composition::{
    ICompositorDesktopInterop, ICompositorInterop, ICompositionDrawingSurfaceInterop,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
    RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellExecuteW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW,
    GetCursorPos, GetMessageW, HTCLIENT, HTTRANSPARENT, IDC_ARROW, IDC_HAND, LoadCursorW,
    LoadIconW, MB_ICONINFORMATION, MB_OK, MSG, MessageBoxW, PostMessageW, PostQuitMessage,
    RegisterClassW, SW_MINIMIZE, SW_SHOW, SW_SHOWNORMAL, SendMessageW, SetCursor, ShowWindow,
    TranslateMessage, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NCHITTEST, WM_NCLBUTTONDOWN, WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
};
use windows_core::{BOOL, Interface, PCWSTR, Result, h, w};
use windows_numerics::{Matrix3x2, Vector2, Vector3};

use crate::blur_effect::GaussianBlurEffect;

static GLISS_EXE_PAYLOAD: &[u8] = include_bytes!(env!("GLISS_PAYLOAD_PATH"));
static HEADER_ART_JPG: &[u8] = include_bytes!("../../../assets/gliss_installer_art.jpg");
static ICON_128_PNG: &[u8] = include_bytes!("../../../assets/gliss_icon_128.png");

struct DecodedImage {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
}

fn decode_embedded_image(bytes: &[u8]) -> Option<DecodedImage> {
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = wic
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let mut w = 0u32;
        let mut h = 0u32;
        frame.GetSize(&mut w, &mut h).ok()?;
        let conv = wic.CreateFormatConverter().ok()?;
        conv.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;
        let stride = w * 4;
        let mut bgra = vec![0u8; (stride * h) as usize];
        conv.CopyPixels(std::ptr::null(), stride, &mut bgra).ok()?;
        Some(DecodedImage {
            width: w,
            height: h,
            bgra,
        })
    }
}

const APP_NAME: &str = "Gliss";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const TRAY_HOST_CLASS: PCWSTR = w!("GlissTrayHostWindow");
const WM_APP_EXTERNAL_QUIT: u32 = 0x8000 + 202;
const WM_MOUSELEAVE: u32 = 0x02A3;
const HTCAPTION_WPARAM: usize = 2;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const CARD_W_DP: f32 = 436.0;
const CARD_H_DP: f32 = 342.0;
const SHADOW_PAD_DP: f32 = 24.0;
const CORNER_R_DP: f32 = 20.0;
const TITLEBAR_H_DP: f32 = 42.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HitZone {
    TitleDrag,
    BtnMinimize,
    BtnClose,
    ToggleAutostart,
    ToggleLaunch,
    PrimaryBtn,
    UninstallBtn,
}

struct SetupUi {
    hwnd: HWND,
    dpi: u32,
    scale: f32,
    pad_px: f32,
    has_live_backdrop: bool,

    _dq: DispatcherQueueController,
    _compositor: Compositor,
    _target: DesktopWindowTarget,
    _d3d: ID3D11Device,
    _d2d_factory: ID2D1Factory1,
    _d2d_device: ID2D1Device,
    _graphics_device: CompositionGraphicsDevice,
    _backdrop_brush: Option<CompositionEffectBrush>,
    ui_surface: CompositionDrawingSurface,
    shadow_surface: CompositionDrawingSurface,

    dwrite: IDWriteFactory,
    titlebar_fmt: IDWriteTextFormat,
    badge_fmt: IDWriteTextFormat,
    hero_fmt: IDWriteTextFormat,
    sub_fmt: IDWriteTextFormat,
    row_title_fmt: IDWriteTextFormat,
    row_sub_fmt: IDWriteTextFormat,
    btn_fmt: IDWriteTextFormat,
    small_fmt: IDWriteTextFormat,
    round_stroke: ID2D1StrokeStyle,
    header_art: Option<DecodedImage>,
    icon_img: Option<DecodedImage>,

    already_installed: bool,
    start_with_windows: bool,
    launch_after: bool,
    tracking_leave: bool,
    hovered: Option<HitZone>,
    pressed: Option<HitZone>,
    status_text: String,
    done: bool,
}

thread_local! {
    static UI: RefCell<Option<SetupUi>> = const { RefCell::new(None) };
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let do_uninstall = args.iter().any(|a| a.eq_ignore_ascii_case("--uninstall"));
    let do_silent = args
        .iter()
        .any(|a| a.eq_ignore_ascii_case("--silent") || a.eq_ignore_ascii_case("/S"));
    let do_install = args.iter().any(|a| a.eq_ignore_ascii_case("--install"));

    let ro_ok = unsafe { RoInitialize(RO_INIT_SINGLETHREADED) }.is_ok();

    if do_uninstall {
        let res = perform_uninstall();
        if !do_silent {
            let msg = match res {
                Ok(()) => "Gliss has been uninstalled cleanly.",
                Err(ref e) => e.as_str(),
            };
            show_info_box(msg);
        }
        if ro_ok {
            unsafe { RoUninitialize() };
        }
        return;
    }

    if do_install || do_silent {
        let _ = perform_install(true, true);
        if ro_ok {
            unsafe { RoUninitialize() };
        }
        return;
    }

    let _ = run_gui();
    if ro_ok {
        unsafe { RoUninitialize() };
    }
}

fn install_dir() -> PathBuf {
    let base = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Gliss")
}

fn installed_exe_path() -> PathBuf {
    install_dir().join("gliss.exe")
}

fn uninstaller_exe_path() -> PathBuf {
    install_dir().join("gliss-uninstall.exe")
}

fn start_menu_shortcut_path() -> PathBuf {
    let appdata = env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    appdata
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("Gliss.lnk")
}

fn stop_running_gliss() {
    unsafe {
        if let Ok(hwnd) = FindWindowW(TRAY_HOST_CLASS, PCWSTR::null())
            && !hwnd.0.is_null()
        {
            let _ = PostMessageW(Some(hwnd), WM_APP_EXTERNAL_QUIT, WPARAM(0), LPARAM(0));
            for _ in 0..25 {
                thread::sleep(Duration::from_millis(80));
                if FindWindowW(TRAY_HOST_CLASS, PCWSTR::null()).is_err() {
                    break;
                }
            }
        }
    }
}

fn perform_install(start_with_windows: bool, launch_after: bool) -> std::result::Result<(), String> {
    if GLISS_EXE_PAYLOAD.len() < 1024 {
        return Err("Installer payload is empty. Rebuild with .\\build.ps1 first.".into());
    }

    stop_running_gliss();

    let dir = install_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;

    let target_exe = installed_exe_path();
    let mut last_err = None;
    for _ in 0..10 {
        match fs::write(&target_exe, GLISS_EXE_PAYLOAD) {
            Ok(()) => {
                last_err = None;
                break;
            }
            Err(e) => {
                last_err = Some(e);
                thread::sleep(Duration::from_millis(120));
            }
        }
    }
    if let Some(e) = last_err {
        return Err(format!("Could not write {}: {e}", target_exe.display()));
    }

    let uninst = uninstaller_exe_path();
    if let Ok(self_exe) = env::current_exe()
        && !paths_equal(&self_exe, &uninst)
    {
        let _ = fs::copy(&self_exe, &uninst);
    }

    let _ = create_start_menu_shortcut(&target_exe);
    set_autostart_registry(start_with_windows, &target_exe);
    register_uninstall_entry(&dir, &target_exe, &uninst, GLISS_EXE_PAYLOAD.len());

    if launch_after {
        launch_gliss(&target_exe);
    }

    Ok(())
}

fn perform_uninstall() -> std::result::Result<(), String> {
    stop_running_gliss();
    set_autostart_registry(false, &installed_exe_path());
    let _ = fs::remove_file(start_menu_shortcut_path());
    remove_uninstall_entry();

    let dir = install_dir();
    let _ = fs::remove_file(installed_exe_path());

    let self_in_dir = env::current_exe()
        .ok()
        .map(|p| p.starts_with(&dir))
        .unwrap_or(false);

    if self_in_dir {
        let dir_str = dir.to_string_lossy().replace('"', "");
        let cmd_str = format!("ping 127.0.0.1 -n 2 > nul & rmdir /s /q \"{}\"", dir_str);
        let _ = Command::new("cmd.exe")
            .args(["/C", &cmd_str])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    } else {
        let _ = fs::remove_dir_all(&dir);
    }

    Ok(())
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

fn create_start_menu_shortcut(target_exe: &Path) -> Result<()> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let exe_w = to_wide(&target_exe.to_string_lossy());
        let dir_w = to_wide(&install_dir().to_string_lossy());
        link.SetPath(PCWSTR(exe_w.as_ptr()))?;
        link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr()))?;
        link.SetDescription(w!("Gliss — Minimal Dark Glass Now Playing Fly-In"))?;
        link.SetIconLocation(PCWSTR(exe_w.as_ptr()), 0)?;

        let persist: IPersistFile = link.cast()?;
        let lnk_path = start_menu_shortcut_path();
        if let Some(parent) = lnk_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let lnk_w = to_wide(&lnk_path.to_string_lossy());
        persist.Save(PCWSTR(lnk_w.as_ptr()), true)?;
    }
    Ok(())
}

fn set_autostart_registry(enable: bool, target_exe: &Path) {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            Some(0),
            KEY_SET_VALUE,
            &mut hkey,
        )
        .is_err()
        {
            return;
        }
        if enable {
            let cmd = format!("\"{}\"", target_exe.display());
            set_reg_sz(hkey, w!("Gliss"), &cmd);
        } else {
            let _ = RegDeleteValueW(hkey, w!("Gliss"));
        }
        let _ = RegCloseKey(hkey);
    }
}

fn register_uninstall_entry(dir: &Path, exe: &Path, uninst: &Path, payload_bytes: usize) {
    unsafe {
        let mut hkey = HKEY::default();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Gliss"),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
        .is_err()
        {
            return;
        }

        set_reg_sz(hkey, w!("DisplayName"), APP_NAME);
        set_reg_sz(hkey, w!("DisplayVersion"), APP_VERSION);
        set_reg_sz(hkey, w!("Publisher"), "Gliss");
        set_reg_sz(hkey, w!("DisplayIcon"), &format!("{},0", exe.display()));
        set_reg_sz(hkey, w!("InstallLocation"), &dir.to_string_lossy());
        set_reg_sz(
            hkey,
            w!("UninstallString"),
            &format!("\"{}\" --uninstall", uninst.display()),
        );
        set_reg_sz(
            hkey,
            w!("QuietUninstallString"),
            &format!("\"{}\" --uninstall --silent", uninst.display()),
        );
        set_reg_dword(hkey, w!("NoModify"), 1);
        set_reg_dword(hkey, w!("NoRepair"), 1);
        let kb = ((payload_bytes / 1024) as u32).max(512);
        set_reg_dword(hkey, w!("EstimatedSize"), kb);

        let _ = RegCloseKey(hkey);
    }
}

fn remove_uninstall_entry() {
    unsafe {
        let _ = RegDeleteTreeW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Gliss"),
        );
    }
}

unsafe fn set_reg_sz(hkey: HKEY, name: PCWSTR, value: &str) {
    let wide = to_wide(value);
    let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };
    let _ = unsafe { RegSetValueExW(hkey, name, Some(0), REG_SZ, Some(bytes)) };
}

unsafe fn set_reg_dword(hkey: HKEY, name: PCWSTR, value: u32) {
    let bytes = value.to_le_bytes();
    let _ = unsafe { RegSetValueExW(hkey, name, Some(0), REG_DWORD, Some(&bytes)) };
}

fn launch_gliss(exe: &Path) {
    let exe_w = to_wide(&exe.to_string_lossy());
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(exe_w.as_ptr()),
            w!("--preview"),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn show_info_box(text: &str) {
    let msg_w = to_wide(text);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(msg_w.as_ptr()),
            w!("Gliss Setup"),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

fn run_gui() -> Result<()> {
    let hinstance = unsafe { GetModuleHandleW(None)? };
    let class_name = w!("GlissNativeSetupWindow");

    let icon = unsafe { LoadIconW(Some(hinstance.into()), PCWSTR(1usize as *const u16)).ok() };
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance.into(),
        hIcon: icon.unwrap_or_default(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe { RegisterClassW(&wc) };

    let (mon_rect, dpi) = unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(hmon, &mut mi);
        let mut dx = 96u32;
        let mut dy = 96u32;
        let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        (mi.rcWork, dx.max(96))
    };

    let scale = dpi as f32 / 96.0;
    let pad_px = (SHADOW_PAD_DP * scale).round();
    let card_w_px = (CARD_W_DP * scale).round();
    let card_h_px = (CARD_H_DP * scale).round();
    let host_w_px = card_w_px + pad_px * 2.0;
    let host_h_px = card_h_px + pad_px * 2.0;

    let x = mon_rect.left + ((mon_rect.right - mon_rect.left) - host_w_px as i32) / 2;
    let y = mon_rect.top + ((mon_rect.bottom - mon_rect.top) - host_h_px as i32) / 2;

    // 100% frameless DirectComposition frosted glass window — zero OS accent title bar!
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            class_name,
            w!("Gliss Setup"),
            WS_POPUP,
            x,
            y,
            host_w_px as i32,
            host_h_px as i32,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?
    };

    unsafe {
        let enable = BOOL(1);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_HOSTBACKDROPBRUSH,
            &enable as *const BOOL as *const _,
            std::mem::size_of::<BOOL>() as u32,
        );
    }

    let dq = unsafe {
        CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        })?
    };

    let compositor = Compositor::new()?;
    let desktop_interop: ICompositorDesktopInterop = compositor.cast()?;
    let target = unsafe { desktop_interop.CreateDesktopWindowTarget(hwnd, true)? };

    let (d3d, d2d_factory, d2d_device) = create_graphics_devices()?;
    let comp_interop: ICompositorInterop = compositor.cast()?;
    let graphics_device = unsafe { comp_interop.CreateGraphicsDevice(&d2d_device)? };

    let host_root = compositor.CreateContainerVisual()?;
    host_root.SetSize(Vector2::new(host_w_px, host_h_px))?;
    target.SetRoot(&host_root)?;

    // Layer 1: Soft ambient elevation shadow
    let shadow_surface = graphics_device.CreateDrawingSurface(
        windows::Foundation::Size {
            Width: host_w_px,
            Height: host_h_px,
        },
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        DirectXAlphaMode::Premultiplied,
    )?;
    let shadow_brush = compositor.CreateSurfaceBrushWithSurface(&shadow_surface)?;
    let shadow_visual = compositor.CreateSpriteVisual()?;
    shadow_visual.SetSize(Vector2::new(host_w_px, host_h_px))?;
    shadow_visual.SetBrush(&shadow_brush)?;
    host_root.Children()?.InsertAtTop(&shadow_visual)?;

    // Layer 2: Clipped rounded frosted dark glass container
    let glass_container = compositor.CreateContainerVisual()?;
    glass_container.SetSize(Vector2::new(card_w_px, card_h_px))?;
    glass_container.SetOffset(Vector3::new(pad_px, pad_px, 0.0))?;
    let clip_geom = compositor.CreateRoundedRectangleGeometry()?;
    clip_geom.SetSize(Vector2::new(card_w_px, card_h_px))?;
    let r_px = CORNER_R_DP * scale;
    clip_geom.SetCornerRadius(Vector2::new(r_px, r_px))?;
    let clip = compositor.CreateGeometricClipWithGeometry(&clip_geom)?;
    glass_container.SetClip(&clip)?;
    host_root.Children()?.InsertAtTop(&glass_container)?;

    // Layer 2a: Real live desktop Gaussian blur
    let backdrop_visual = compositor.CreateSpriteVisual()?;
    backdrop_visual.SetSize(Vector2::new(card_w_px, card_h_px))?;
    let backdrop_brush = create_blur_brush(&compositor, 16.0 * scale);
    let has_live_backdrop = if let Some(ref b) = backdrop_brush {
        backdrop_visual.SetBrush(b).is_ok()
    } else {
        false
    };
    glass_container.Children()?.InsertAtTop(&backdrop_visual)?;

    // Layer 2b: Hardware Direct2D frosted UI surface
    let ui_surface = graphics_device.CreateDrawingSurface(
        windows::Foundation::Size {
            Width: card_w_px,
            Height: card_h_px,
        },
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        DirectXAlphaMode::Premultiplied,
    )?;
    let ui_brush = compositor.CreateSurfaceBrushWithSurface(&ui_surface)?;
    let ui_visual = compositor.CreateSpriteVisual()?;
    ui_visual.SetSize(Vector2::new(card_w_px, card_h_px))?;
    ui_visual.SetBrush(&ui_brush)?;
    glass_container.Children()?.InsertAtTop(&ui_visual)?;

    let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
    let titlebar_fmt = make_fmt(
        &dwrite,
        w!("Segoe UI Variable Display"),
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        13.0,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    )?;
    let badge_fmt = make_fmt(
        &dwrite,
        w!("Segoe UI Variable Text"),
        DWRITE_FONT_WEIGHT_NORMAL,
        10.0,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    )?;
    let hero_fmt = make_fmt(
        &dwrite,
        w!("Segoe UI Variable Display"),
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        21.0,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    )?;
    let sub_fmt = make_fmt(
        &dwrite,
        w!("Segoe UI Variable Text"),
        DWRITE_FONT_WEIGHT_NORMAL,
        12.0,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    )?;
    let row_title_fmt = make_fmt(
        &dwrite,
        w!("Segoe UI Variable Text"),
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        12.6,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    )?;
    let row_sub_fmt = make_fmt(
        &dwrite,
        w!("Segoe UI Variable Text"),
        DWRITE_FONT_WEIGHT_NORMAL,
        10.8,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    )?;
    let btn_fmt = make_fmt(
        &dwrite,
        w!("Segoe UI Variable Text"),
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        13.0,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    )?;
    let small_fmt = make_fmt(
        &dwrite,
        w!("Segoe UI Variable Text"),
        DWRITE_FONT_WEIGHT_NORMAL,
        11.0,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    )?;
    let round_stroke: ID2D1StrokeStyle = unsafe {
        d2d_factory
            .CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    ..Default::default()
                },
                None,
            )?
            .into()
    };

    let already_installed = installed_exe_path().exists();
    let default_status = format!("Install path · {}", install_dir().display());
    let header_art = decode_embedded_image(HEADER_ART_JPG);
    let icon_img = decode_embedded_image(ICON_128_PNG);

    let ui = SetupUi {
        hwnd,
        dpi,
        scale,
        pad_px,
        has_live_backdrop,
        _dq: dq,
        _compositor: compositor,
        _target: target,
        _d3d: d3d,
        _d2d_factory: d2d_factory,
        _d2d_device: d2d_device,
        _graphics_device: graphics_device,
        _backdrop_brush: backdrop_brush,
        ui_surface,
        shadow_surface,
        dwrite,
        titlebar_fmt,
        badge_fmt,
        hero_fmt,
        sub_fmt,
        row_title_fmt,
        row_sub_fmt,
        btn_fmt,
        small_fmt,
        round_stroke,
        header_art,
        icon_img,
        already_installed,
        start_with_windows: true,
        launch_after: true,
        tracking_leave: false,
        hovered: None,
        pressed: None,
        status_text: default_status,
        done: false,
    };

    let _ = ui.redraw_shadow();
    let _ = ui.redraw();

    UI.with(|cell| *cell.borrow_mut() = Some(ui));

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    UI.with(|cell| {
        let _ = cell.borrow_mut().take();
    });
    Ok(())
}

impl SetupUi {
    fn client_to_card_dp(&self, cx: i32, cy: i32) -> Option<(f32, f32)> {
        let x = (cx as f32 - self.pad_px) / self.scale;
        let y = (cy as f32 - self.pad_px) / self.scale;
        if (0.0..=CARD_W_DP).contains(&x) && (0.0..=CARD_H_DP).contains(&y) {
            Some((x, y))
        } else {
            None
        }
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<HitZone> {
        if hit(rect_close(), x, y) {
            return Some(HitZone::BtnClose);
        }
        if hit(rect_minimize(), x, y) {
            return Some(HitZone::BtnMinimize);
        }
        if y <= TITLEBAR_H_DP {
            return Some(HitZone::TitleDrag);
        }
        if hit(rect_primary_btn(), x, y) {
            return Some(HitZone::PrimaryBtn);
        }
        if !self.done && hit(rect_row_autostart(), x, y) {
            return Some(HitZone::ToggleAutostart);
        }
        if !self.done && hit(rect_row_launch(), x, y) {
            return Some(HitZone::ToggleLaunch);
        }
        if self.already_installed && !self.done && hit(rect_uninstall_btn(), x, y) {
            return Some(HitZone::UninstallBtn);
        }
        None
    }

    fn redraw(&self) -> Result<()> {
        let interop: ICompositionDrawingSurfaceInterop = self.ui_surface.cast()?;
        let mut offset = POINT::default();
        let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
        unsafe {
            dc.SetDpi(self.dpi as f32, self.dpi as f32);
            dc.SetTransform(&Matrix3x2::translation(
                offset.x as f32 / self.scale,
                offset.y as f32 / self.scale,
            ));
        }

        let res = self.draw_contents(&dc);
        unsafe {
            let _ = interop.EndDraw();
        }
        res
    }

    fn draw_contents(&self, dc: &ID2D1DeviceContext) -> Result<()> {
        let accent = (0.34f32, 0.84f32, 0.64f32);
        let px = 1.0 / self.scale;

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
                    right: CARD_W_DP,
                    bottom: CARD_H_DP,
                },
                radiusX: CORNER_R_DP,
                radiusY: CORNER_R_DP,
            };

            // 1. Airy smoked frosted dark glass fill
            let base = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.042,
                    g: 0.048,
                    b: 0.068,
                    a: if self.has_live_backdrop { 0.42 } else { 0.94 },
                },
                None,
            )?;
            dc.FillRoundedRectangle(&card_rr, &base);

            // 2. Flowing translucent emerald-pearl-indigo glass ribbons dissolving right into the frosted glass!
            if let Some(ref art) = self.header_art {
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                };
                if let Ok(bmp) = dc.CreateBitmap(
                    D2D_SIZE_U {
                        width: art.width,
                        height: art.height,
                    },
                    Some(art.bgra.as_ptr() as *const _),
                    art.width * 4,
                    &props,
                ) && let Ok(bmp_brush) = dc.CreateBitmapBrush(
                    &bmp,
                    Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                        extendModeX: D2D1_EXTEND_MODE_CLAMP,
                        extendModeY: D2D1_EXTEND_MODE_CLAMP,
                        interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                    }),
                    None,
                ) {
                    let s_cover =
                        (CARD_W_DP / art.width.max(1) as f32).max(230.0 / art.height.max(1) as f32);
                    bmp_brush.SetTransform(&Matrix3x2 {
                        M11: s_cover,
                        M12: 0.0,
                        M21: 0.0,
                        M22: s_cover,
                        M31: 0.0,
                        M32: -10.0,
                    });

                    let fade_stops = [
                        D2D1_GRADIENT_STOP {
                            position: 0.0,
                            color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.56 },
                        },
                        D2D1_GRADIENT_STOP {
                            position: 0.52,
                            color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.24 },
                        },
                        D2D1_GRADIENT_STOP {
                            position: 0.88,
                            color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.04 },
                        },
                        D2D1_GRADIENT_STOP {
                            position: 1.0,
                            color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.0 },
                        },
                    ];
                    let fade_col = dc.CreateGradientStopCollection(
                        &fade_stops,
                        D2D1_COLOR_SPACE_SRGB,
                        D2D1_COLOR_SPACE_SRGB,
                        D2D1_BUFFER_PRECISION_8BPC_UNORM,
                        D2D1_EXTEND_MODE_CLAMP,
                        D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
                    )?;
                    let fade_brush = dc.CreateRadialGradientBrush(
                        &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                            center: Vector2::new(74.0, 62.0),
                            gradientOriginOffset: Vector2::new(-18.0, -14.0),
                            radiusX: 340.0,
                            radiusY: 220.0,
                        },
                        None,
                        &fade_col,
                    )?;
                    let layer_params = D2D1_LAYER_PARAMETERS1 {
                        contentBounds: card_rr.rect,
                        geometricMask: std::mem::ManuallyDrop::new(None),
                        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                        maskTransform: Matrix3x2::identity(),
                        opacity: 1.0,
                        opacityBrush: std::mem::ManuallyDrop::new(Some(fade_brush.into())),
                        layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                    };
                    dc.PushLayer(&layer_params, None);
                    dc.FillRoundedRectangle(&card_rr, &bmp_brush);
                    dc.PopLayer();
                    std::mem::ManuallyDrop::into_inner(layer_params.opacityBrush);
                }
            } else {
                let aura_stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: D2D1_COLOR_F {
                            r: accent.0,
                            g: accent.1,
                            b: accent.2,
                            a: 0.16,
                        },
                    },
                    D2D1_GRADIENT_STOP {
                        position: 1.0,
                        color: D2D1_COLOR_F {
                            r: accent.0,
                            g: accent.1,
                            b: accent.2,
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
                        center: Vector2::new(62.0, 76.0),
                        gradientOriginOffset: Vector2::new(0.0, 0.0),
                        radiusX: 220.0,
                        radiusY: 145.0,
                    },
                    None,
                    &aura_col,
                )?;
                dc.FillRoundedRectangle(&card_rr, &aura_brush);
            }

            // 3. Crisp curved top glass sheen
            let sheen_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.12,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 0.30,
                    color: D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.024,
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
                    endPoint: Vector2::new(0.0, CARD_H_DP),
                },
                None,
                &sheen_col,
            )?;
            dc.FillRoundedRectangle(&card_rr, &sheen_brush);

            // 4. Custom Frameless Dark-Glass Title Bar
            let white = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.96,
                    g: 0.97,
                    b: 0.99,
                    a: 0.96,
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
            let accent_brush = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: accent.0 * 0.65 + 0.35,
                    g: accent.1 * 0.65 + 0.35,
                    b: accent.2 * 0.65 + 0.35,
                    a: 0.96,
                },
                None,
            )?;

            // Ascending 3-bar frosted emblem matching gliss_icon.png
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
                    &accent_brush,
                );
            }
            self.draw_text(
                dc,
                "Gliss Setup",
                &self.titlebar_fmt,
                D2D_RECT_F {
                    left: 38.0,
                    top: 10.0,
                    right: 122.0,
                    bottom: 34.0,
                },
                &white,
            )?;

            let badge_r = D2D_RECT_F {
                left: 112.0,
                top: 14.0,
                right: 152.0,
                bottom: 30.0,
            };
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
                    a: 0.11,
                },
                None,
            )?;
            let badge_rr = D2D1_ROUNDED_RECT {
                rect: badge_r,
                radiusX: 8.0,
                radiusY: 8.0,
            };
            dc.FillRoundedRectangle(&badge_rr, &pill_bg);
            dc.DrawRoundedRectangle(&badge_rr, &pill_rim, px, None);
            self.draw_text(
                dc,
                &format!("v{}", APP_VERSION),
                &self.badge_fmt,
                badge_r,
                &muted,
            )?;

            // Custom dark-glass Minimize & Close buttons
            for (kind, r, is_close) in [
                (HitZone::BtnMinimize, rect_minimize(), false),
                (HitZone::BtnClose, rect_close(), true),
            ] {
                let hov = self.hovered == Some(kind);
                let prs = self.pressed == Some(kind);
                if hov || prs {
                    let bg_col = if is_close {
                        D2D1_COLOR_F {
                            r: 0.85,
                            g: 0.25,
                            b: 0.28,
                            a: if prs { 0.44 } else { 0.28 },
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
                        r: 0.95,
                        g: 0.96,
                        b: 0.99,
                        a: if hov || prs { 0.98 } else { 0.68 },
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

            // 5. Hero section (real embedded obsidian-glass Gliss emblem + title + tagline)
            let hero_rect = D2D_RECT_F {
                left: 20.0,
                top: 50.0,
                right: 74.0,
                bottom: 104.0,
            };
            let mut drew_icon = false;
            if let Some(ref icon_img) = self.icon_img {
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                };
                if let Ok(bmp) = dc.CreateBitmap(
                    D2D_SIZE_U {
                        width: icon_img.width,
                        height: icon_img.height,
                    },
                    Some(icon_img.bgra.as_ptr() as *const _),
                    icon_img.width * 4,
                    &props,
                ) {
                    dc.DrawBitmap(
                        &bmp,
                        Some(&hero_rect),
                        1.0,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        None,
                        None,
                    );
                    drew_icon = true;
                }
            }
            if !drew_icon {
                let tile_rr = D2D1_ROUNDED_RECT {
                    rect: hero_rect,
                    radiusX: 13.0,
                    radiusY: 13.0,
                };
                let tile_bg = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.06,
                    },
                    None,
                )?;
                let tile_rim = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.16,
                    },
                    None,
                )?;
                dc.FillRoundedRectangle(&tile_rr, &tile_bg);
                dc.DrawRoundedRectangle(&tile_rr, &tile_rim, px, None);
            }

            self.draw_text(
                dc,
                "Gliss",
                &self.hero_fmt,
                D2D_RECT_F {
                    left: 88.0,
                    top: 52.0,
                    right: CARD_W_DP - 20.0,
                    bottom: 80.0,
                },
                &white,
            )?;
            let subtitle = if self.already_installed {
                "Minimal dark glass Now Playing fly-in · Installed"
            } else {
                "Minimal dark glass Now Playing fly-in for Windows 11"
            };
            self.draw_text(
                dc,
                subtitle,
                &self.sub_fmt,
                D2D_RECT_F {
                    left: 88.0,
                    top: 80.0,
                    right: CARD_W_DP - 20.0,
                    bottom: 100.0,
                },
                &muted,
            )?;

            // 6. Frosted inner option card (or confirmation card once done)
            let inner = D2D_RECT_F {
                left: 20.0,
                top: 118.0,
                right: CARD_W_DP - 20.0,
                bottom: 222.0,
            };
            let inner_rr = D2D1_ROUNDED_RECT {
                rect: inner,
                radiusX: 14.0,
                radiusY: 14.0,
            };
            let inner_bg = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.03,
                    g: 0.04,
                    b: 0.06,
                    a: 0.22,
                },
                None,
            )?;
            let inner_rim = dc.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.13,
                },
                None,
            )?;
            dc.FillRoundedRectangle(&inner_rr, &inner_bg);
            dc.DrawRoundedRectangle(&inner_rr, &inner_rim, px, None);

            if !self.done {
                self.draw_toggle_row(
                    dc,
                    rect_row_autostart(),
                    "Start with Windows",
                    "Launch silently in your system tray at sign-in",
                    self.start_with_windows,
                    self.hovered == Some(HitZone::ToggleAutostart),
                    accent,
                )?;
                let div = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.065,
                    },
                    None,
                )?;
                dc.DrawLine(
                    Vector2::new(inner.left + 14.0, inner.top + 52.0),
                    Vector2::new(inner.right - 14.0, inner.top + 52.0),
                    &div,
                    px,
                    None,
                );
                self.draw_toggle_row(
                    dc,
                    rect_row_launch(),
                    "Launch Gliss right away",
                    "Slide down a live preview after installation",
                    self.launch_after,
                    self.hovered == Some(HitZone::ToggleLaunch),
                    accent,
                )?;
            } else {
                self.draw_text(
                    dc,
                    &self.status_text,
                    &self.row_title_fmt,
                    D2D_RECT_F {
                        left: inner.left + 16.0,
                        top: inner.top + 16.0,
                        right: inner.right - 16.0,
                        bottom: inner.bottom - 16.0,
                    },
                    &accent_brush,
                )?;
            }

            // 7. Muted path footer pill
            if !self.done {
                self.draw_text(
                    dc,
                    &self.status_text,
                    &self.small_fmt,
                    D2D_RECT_F {
                        left: 24.0,
                        top: 234.0,
                        right: CARD_W_DP - 24.0,
                        bottom: 262.0,
                    },
                    &muted,
                )?;
            }

            // 8. Frosted glass footer buttons
            let primary_label = if self.done {
                "Done"
            } else if self.already_installed {
                "Update Gliss"
            } else {
                "Install Gliss"
            };
            self.draw_button(
                dc,
                rect_primary_btn(),
                primary_label,
                true,
                self.hovered == Some(HitZone::PrimaryBtn),
                self.pressed == Some(HitZone::PrimaryBtn),
                accent,
            )?;
            if self.already_installed && !self.done {
                self.draw_button(
                    dc,
                    rect_uninstall_btn(),
                    "Uninstall",
                    false,
                    self.hovered == Some(HitZone::UninstallBtn),
                    self.pressed == Some(HitZone::UninstallBtn),
                    accent,
                )?;
            }

            // 9. Crisp 1px top-lit specular glass outer rim
            let rim_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.35,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 0.45,
                    color: D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.14,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.09,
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
                    endPoint: Vector2::new(0.0, CARD_H_DP),
                },
                None,
                &rim_col,
            )?;
            dc.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: px * 0.5,
                        top: px * 0.5,
                        right: CARD_W_DP - px * 0.5,
                        bottom: CARD_H_DP - px * 0.5,
                    },
                    radiusX: CORNER_R_DP - px * 0.5,
                    radiusY: CORNER_R_DP - px * 0.5,
                },
                &rim_brush,
                px,
                None,
            );
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_toggle_row(
        &self,
        dc: &ID2D1DeviceContext,
        r: D2D_RECT_F,
        title: &str,
        desc: &str,
        checked: bool,
        hovered: bool,
        accent: (f32, f32, f32),
    ) -> Result<()> {
        unsafe {
            if hovered {
                let hbg = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.05,
                    },
                    None,
                )?;
                dc.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: r.left + 4.0,
                            top: r.top + 3.0,
                            right: r.right - 4.0,
                            bottom: r.bottom - 3.0,
                        },
                        radiusX: 10.0,
                        radiusY: 10.0,
                    },
                    &hbg,
                );
            }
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
                    a: 0.88,
                },
                None,
            )?;
            self.draw_text(
                dc,
                title,
                &self.row_title_fmt,
                D2D_RECT_F {
                    left: r.left + 14.0,
                    top: r.top + 8.0,
                    right: r.right - 64.0,
                    bottom: r.top + 26.0,
                },
                &white,
            )?;
            self.draw_text(
                dc,
                desc,
                &self.row_sub_fmt,
                D2D_RECT_F {
                    left: r.left + 14.0,
                    top: r.top + 26.0,
                    right: r.right - 64.0,
                    bottom: r.top + 43.0,
                },
                &sub,
            )?;

            let sw_w = 38.0f32;
            let sw_h = 20.0f32;
            let cy = (r.top + r.bottom) * 0.5;
            let sw_r = D2D_RECT_F {
                left: r.right - 14.0 - sw_w,
                top: cy - sw_h * 0.5,
                right: r.right - 14.0,
                bottom: cy + sw_h * 0.5,
            };
            let sw_rr = D2D1_ROUNDED_RECT {
                rect: sw_r,
                radiusX: sw_h * 0.5,
                radiusY: sw_h * 0.5,
            };

            if checked {
                let on_bg = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: accent.0 * 0.65 + 0.20,
                        g: accent.1 * 0.65 + 0.20,
                        b: accent.2 * 0.65 + 0.20,
                        a: 0.56,
                    },
                    None,
                )?;
                let on_rim = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.34,
                    },
                    None,
                )?;
                dc.FillRoundedRectangle(&sw_rr, &on_bg);
                dc.DrawRoundedRectangle(&sw_rr, &on_rim, 1.0, None);
                let knob_glow = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.22,
                    },
                    None,
                )?;
                dc.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2::new(sw_r.right - 10.0, cy),
                        radiusX: 7.8,
                        radiusY: 7.8,
                    },
                    &knob_glow,
                );
                let knob = dc.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.98,
                        g: 0.99,
                        b: 1.0,
                        a: 0.98,
                    },
                    None,
                )?;
                dc.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2::new(sw_r.right - 10.0, cy),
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
                        a: 0.88,
                    },
                    None,
                )?;
                dc.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2::new(sw_r.left + 10.0, cy),
                        radiusX: 5.8,
                        radiusY: 5.8,
                    },
                    &knob,
                );
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_button(
        &self,
        dc: &ID2D1DeviceContext,
        rect: D2D_RECT_F,
        label: &str,
        primary: bool,
        hovered: bool,
        pressed: bool,
        accent: (f32, f32, f32),
    ) -> Result<()> {
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: 11.0,
            radiusY: 11.0,
        };
        let (bg_col, rim_col, fg_col) = if primary {
            let a = if pressed {
                0.36
            } else if hovered {
                0.29
            } else {
                0.22
            };
            (
                D2D1_COLOR_F {
                    r: accent.0,
                    g: accent.1,
                    b: accent.2,
                    a,
                },
                D2D1_COLOR_F {
                    r: accent.0 * 0.7 + 0.3,
                    g: accent.1 * 0.7 + 0.3,
                    b: accent.2 * 0.7 + 0.3,
                    a: 0.44,
                },
                D2D1_COLOR_F {
                    r: 0.96,
                    g: 0.99,
                    b: 0.98,
                    a: 0.99,
                },
            )
        } else {
            let a = if pressed {
                0.14
            } else if hovered {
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
                    a: 0.12,
                },
                D2D1_COLOR_F {
                    r: 0.90,
                    g: 0.92,
                    b: 0.97,
                    a: 0.92,
                },
            )
        };

        unsafe {
            let bg = dc.CreateSolidColorBrush(&bg_col, None)?;
            let rim = dc.CreateSolidColorBrush(&rim_col, None)?;
            let fg = dc.CreateSolidColorBrush(&fg_col, None)?;
            dc.FillRoundedRectangle(&rr, &bg);
            dc.DrawRoundedRectangle(&rr, &rim, 1.0 / self.scale, None);
            self.draw_text(dc, label, &self.btn_fmt, rect, &fg)?;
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
    ) -> Result<()> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let w = (rect.right - rect.left).max(1.0);
        let h = (rect.bottom - rect.top).max(1.0);
        unsafe {
            let layout = self.dwrite.CreateTextLayout(&wide, fmt, w, h)?;
            dc.DrawTextLayout(
                Vector2::new(rect.left, rect.top),
                &layout,
                brush,
                windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
        Ok(())
    }

    fn redraw_shadow(&self) -> Result<()> {
        let interop: ICompositionDrawingSurfaceInterop = self.shadow_surface.cast()?;
        let mut offset = POINT::default();
        let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
        let res = unsafe {
            dc.SetDpi(self.dpi as f32, self.dpi as f32);
            dc.SetTransform(&Matrix3x2::translation(
                offset.x as f32 / self.scale,
                offset.y as f32 / self.scale,
            ));
            dc.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            let pad = SHADOW_PAD_DP;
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
                            right: pad + CARD_W_DP + spread,
                            bottom: pad + CARD_H_DP + spread + dy,
                        },
                        radiusX: CORNER_R_DP + spread * 0.60,
                        radiusY: CORNER_R_DP + spread * 0.60,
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

    fn on_click(&mut self, zone: HitZone) {
        match zone {
            HitZone::BtnClose => {
                unsafe { PostQuitMessage(0) };
                return;
            }
            HitZone::BtnMinimize => {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
                }
                return;
            }
            HitZone::TitleDrag => return,
            HitZone::ToggleAutostart => {
                self.start_with_windows = !self.start_with_windows;
            }
            HitZone::ToggleLaunch => {
                self.launch_after = !self.launch_after;
            }
            HitZone::PrimaryBtn => {
                if self.done {
                    unsafe { PostQuitMessage(0) };
                    return;
                }
                match perform_install(self.start_with_windows, self.launch_after) {
                    Ok(()) => {
                        self.done = true;
                        self.already_installed = true;
                        self.status_text = if self.launch_after {
                            "Installed cleanly! Gliss is now running in your tray.".into()
                        } else {
                            "Installed cleanly! Launch Gliss anytime from Start.".into()
                        };
                    }
                    Err(err) => {
                        self.status_text = format!("Install error: {err}");
                    }
                }
            }
            HitZone::UninstallBtn => match perform_uninstall() {
                Ok(()) => {
                    self.done = true;
                    self.already_installed = false;
                    self.status_text = "Gliss has been uninstalled cleanly.".into();
                }
                Err(err) => {
                    self.status_text = format!("Uninstall error: {err}");
                }
            },
        }
        let _ = self.redraw();
    }
}

fn rect_close() -> D2D_RECT_F {
    D2D_RECT_F {
        left: CARD_W_DP - 38.0,
        top: 9.0,
        right: CARD_W_DP - 12.0,
        bottom: 35.0,
    }
}

fn rect_minimize() -> D2D_RECT_F {
    D2D_RECT_F {
        left: CARD_W_DP - 68.0,
        top: 9.0,
        right: CARD_W_DP - 42.0,
        bottom: 35.0,
    }
}

fn rect_row_autostart() -> D2D_RECT_F {
    D2D_RECT_F {
        left: 20.0,
        top: 118.0,
        right: CARD_W_DP - 20.0,
        bottom: 170.0,
    }
}

fn rect_row_launch() -> D2D_RECT_F {
    D2D_RECT_F {
        left: 20.0,
        top: 170.0,
        right: CARD_W_DP - 20.0,
        bottom: 222.0,
    }
}

fn rect_primary_btn() -> D2D_RECT_F {
    D2D_RECT_F {
        left: CARD_W_DP - 20.0 - 144.0,
        top: CARD_H_DP - 20.0 - 38.0,
        right: CARD_W_DP - 20.0,
        bottom: CARD_H_DP - 20.0,
    }
}

fn rect_uninstall_btn() -> D2D_RECT_F {
    D2D_RECT_F {
        left: 20.0,
        top: CARD_H_DP - 20.0 - 38.0,
        right: 20.0 + 108.0,
        bottom: CARD_H_DP - 20.0,
    }
}

fn hit(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn create_graphics_devices() -> Result<(ID3D11Device, ID2D1Factory1, ID2D1Device)> {
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let mut d3d: Option<ID3D11Device> = None;
    let hw = unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut d3d),
            None,
            None,
        )
    };
    if hw.is_err() {
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                None,
            )?;
        }
    }
    let d3d = d3d.ok_or_else(windows_core::Error::from_thread)?;
    let dxgi: IDXGIDevice = d3d.cast()?;
    let d2d_factory: ID2D1Factory1 =
        unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
    let d2d_device = unsafe { d2d_factory.CreateDevice(&dxgi)? };
    Ok((d3d, d2d_factory, d2d_device))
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

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if !matches!(
        msg,
        WM_NCHITTEST
            | WM_MOUSEMOVE
            | WM_MOUSELEAVE
            | WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | WM_KEYDOWN
            | WM_DESTROY
    ) {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let mut start_drag = false;

    let handled = UI.with(|cell| {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return None;
        };
        let Some(ui) = borrow.as_mut() else {
            return None;
        };

        match msg {
            WM_NCHITTEST => {
                let mut pt = POINT {
                    x: (lparam.0 as i32) << 16 >> 16,
                    y: (lparam.0 as i32) >> 16,
                };
                let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
                if ui.client_to_card_dp(pt.x, pt.y).is_some() {
                    Some(LRESULT(HTCLIENT as isize))
                } else {
                    Some(LRESULT(HTTRANSPARENT as isize))
                }
            }
            WM_MOUSEMOVE => {
                if !ui.tracking_leave {
                    ui.tracking_leave = true;
                    unsafe {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                    }
                }
                let x = (lparam.0 as i32) << 16 >> 16;
                let y = (lparam.0 as i32) >> 16;
                let next = ui
                    .client_to_card_dp(x, y)
                    .and_then(|(dx, dy)| ui.hit_test(dx, dy));
                let cur = match next {
                    Some(HitZone::TitleDrag) | None => IDC_ARROW,
                    Some(_) => IDC_HAND,
                };
                unsafe {
                    if let Ok(c) = LoadCursorW(None, cur) {
                        SetCursor(Some(c));
                    }
                }
                if next != ui.hovered {
                    ui.hovered = next;
                    let _ = ui.redraw();
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                ui.tracking_leave = false;
                ui.hovered = None;
                ui.pressed = None;
                let _ = ui.redraw();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 as i32) << 16 >> 16;
                let y = (lparam.0 as i32) >> 16;
                let zone = ui
                    .client_to_card_dp(x, y)
                    .and_then(|(dx, dy)| ui.hit_test(dx, dy));
                if zone == Some(HitZone::TitleDrag) {
                    start_drag = true;
                } else {
                    ui.pressed = zone;
                    let _ = ui.redraw();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let x = (lparam.0 as i32) << 16 >> 16;
                let y = (lparam.0 as i32) >> 16;
                let released = ui
                    .client_to_card_dp(x, y)
                    .and_then(|(dx, dy)| ui.hit_test(dx, dy));
                if let Some(zone) = ui.pressed.take()
                    && Some(zone) == released
                {
                    ui.on_click(zone);
                } else {
                    let _ = ui.redraw();
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                if wparam.0 as u16 == VK_ESCAPE.0 {
                    unsafe { PostQuitMessage(0) };
                }
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                unsafe { PostQuitMessage(0) };
                Some(LRESULT(0))
            }
            _ => None,
        }
    });

    if start_drag {
        unsafe {
            let _ = ReleaseCapture();
            SendMessageW(
                hwnd,
                WM_NCLBUTTONDOWN,
                Some(WPARAM(HTCAPTION_WPARAM)),
                Some(LPARAM(0)),
            );
        }
        return LRESULT(0);
    }

    handled.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) })
}
