#![windows_subsystem = "windows"]

mod app;
mod autostart;
mod blur_effect;
mod compositor;
mod config;
mod fullscreen;
mod media;
mod menu_window;
mod metadata;
mod monitor;
mod renderer;
mod theme;
mod tray;
mod updater;
mod volume;

use std::env;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WPARAM,
};
use windows::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};
use windows_core::{PCWSTR, w};

use crate::app::{
    TRAY_HOST_CLASS, WM_APP_EXTERNAL_MENU, WM_APP_EXTERNAL_PREVIEW, WM_APP_EXTERNAL_QUIT,
};

fn main() {
    // Harden dynamic DLL loading strictly to System32 (mitigates side-loading).
    unsafe {
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
    }

    let args: Vec<String> = env::args().skip(1).collect();
    let want_quit = args.iter().any(|a| a == "--quit" || a == "-q");
    let want_preview = args.iter().any(|a| a == "--preview" || a == "-p");
    let want_preview_vol = args.iter().any(|a| a == "--preview-volume");
    let want_preview_vol_idle = args.iter().any(|a| a == "--preview-volume-idle");
    let want_menu = args.iter().any(|a| a == "--menu" || a == "-m");
    let theme_override = args
        .windows(2)
        .find(|w| w[0] == "--theme" || w[0] == "-t")
        .map(|w| config::sanitize_theme_id(&w[1]))
        .filter(|s| !s.is_empty());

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
    let last_err = unsafe { GetLastError() };
    let already_running = last_err == ERROR_ALREADY_EXISTS
        || (mutex.is_err() && last_err == ERROR_ACCESS_DENIED);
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

    updater::cleanup_stale_updates();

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
