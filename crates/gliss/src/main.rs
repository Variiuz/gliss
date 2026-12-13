#![windows_subsystem = "windows"]

mod app;
mod autostart;
mod blur_effect;
mod compositor;
mod config;
mod fullscreen;
mod media;
mod menu_window;
mod monitor;
mod renderer;
mod theme;
mod tray;
mod updater;
mod volume;

use std::env;

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};
use windows_core::{PCWSTR, w};

use crate::app::{
    TRAY_HOST_CLASS, WM_APP_EXTERNAL_MENU, WM_APP_EXTERNAL_PREVIEW, WM_APP_EXTERNAL_QUIT,
};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let want_quit = args.iter().any(|a| a == "--quit" || a == "-q");
    let want_preview = args.iter().any(|a| a == "--preview" || a == "-p");
    let want_preview_vol = args.iter().any(|a| a == "--preview-volume");
    let want_preview_vol_idle = args.iter().any(|a| a == "--preview-volume-idle");
    let want_menu = args.iter().any(|a| a == "--menu" || a == "-m");
    let theme_override = args
        .windows(2)
        .find(|w| w[0] == "--theme" || w[0] == "-t")
        .map(|w| w[1].clone());

    if want_quit {
        if let Ok(existing) = unsafe { FindWindowW(TRAY_HOST_CLASS, PCWSTR::null()) }
            && !existing.0.is_null()
        {
            unsafe {
                let _ = PostMessageW(Some(existing), WM_APP_EXTERNAL_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }

    let mutex = unsafe { CreateMutexW(None, false, w!("Local\\Gliss_SingleInstance_Mutex_v1")) };
    let already_running = unsafe { GetLastError() == ERROR_ALREADY_EXISTS };
    if already_running {
        if let Ok(existing) = unsafe { FindWindowW(TRAY_HOST_CLASS, PCWSTR::null()) }
            && !existing.0.is_null()
        {
            let msg = if want_preview {
                WM_APP_EXTERNAL_PREVIEW
            } else {
                WM_APP_EXTERNAL_MENU
            };
            unsafe {
                let _ = PostMessageW(Some(existing), msg, WPARAM(0), LPARAM(0));
            }
        }
        if let Ok(h) = mutex {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
        return;
    }

    let ro_ok = unsafe { RoInitialize(RO_INIT_SINGLETHREADED) }.is_ok();
    let _ = app::run(
        want_preview,
        want_preview_vol,
        want_preview_vol_idle,
        want_menu,
        theme_override,
    );
    if ro_ok {
        unsafe { RoUninitialize() };
    }

    if let Ok(h) = mutex {
        unsafe {
            let _ = CloseHandle(h);
        }
    }
}
