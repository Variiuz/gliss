use std::env;
use std::ffi::OsString;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::{PCWSTR, w};

const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE_NAME: PCWSTR = w!("Gliss");

pub fn is_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, Some(0), KEY_READ, &mut hkey).is_err() {
            return false;
        }
        let mut reg_type = REG_VALUE_TYPE(0);
        let mut buf = [0u16; 520];
        let mut size = (buf.len() * 2) as u32;
        let ok = RegQueryValueExW(
            hkey,
            VALUE_NAME,
            None,
            Some(&mut reg_type),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if !ok || reg_type != REG_SZ || size <= 2 {
            return false;
        }
        let wlen = ((size as usize) / 2).min(buf.len());
        let val = String::from_utf16_lossy(&buf[..wlen])
            .trim_end_matches('\0')
            .trim()
            .to_ascii_lowercase();
        val.contains("gliss.exe")
    }
}

pub fn set_enabled(enable: bool) -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            Some(0),
            KEY_SET_VALUE,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }

        let ok = if enable {
            if let Ok(exe) = env::current_exe() {
                let mut cmd = OsString::from("\"");
                cmd.push(exe.as_os_str());
                cmd.push("\"");
                let wide: Vec<u16> = cmd.encode_wide().chain(std::iter::once(0)).collect();
                let bytes =
                    std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
                RegSetValueExW(hkey, VALUE_NAME, Some(0), REG_SZ, Some(bytes)).is_ok()
            } else {
                false
            }
        } else {
            let _ = RegDeleteValueW(hkey, VALUE_NAME);
            true
        };

        let _ = RegCloseKey(hkey);
        ok
    }
}
