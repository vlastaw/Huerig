//! Run Huerig when the signed-in user logs on.
//!
//! The Run value is the current exe path. Settings stay in `settings.json`.

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegCreateKeyW, RegDeleteValueW,
    RegOpenKeyExW, RegSetValueExW,
};

const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE: &str = "Huerig";

pub fn sync_run_at_startup(enabled: bool) -> Result<(), String> {
    if enabled {
        write_run_value()
    } else {
        delete_run_value()
    }
}

fn write_run_value() -> Result<(), String> {
    let exe =
        std::env::current_exe().map_err(|error| format!("cannot find huerig.exe: {error}"))?;
    let command = format!("\"{}\"", exe.display());
    let mut wide: Vec<u16> = command.encode_utf16().collect();
    wide.push(0);
    let bytes = wide.len() * 2;
    with_run_key(|key| {
        let status = unsafe {
            RegSetValueExW(
                key,
                wide_name(RUN_VALUE).as_ptr(),
                0,
                REG_SZ,
                wide.as_ptr().cast(),
                bytes as u32,
            )
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("cannot write the startup entry ({status})"))
        }
    })
}

fn delete_run_value() -> Result<(), String> {
    let subkey = wide_name(RUN_SUBKEY);
    let mut key: HKEY = std::ptr::null_mut();
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut key,
        )
    };
    if opened == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    if opened != ERROR_SUCCESS {
        return Err(format!("cannot open the startup key ({opened})"));
    }
    let status = unsafe { RegDeleteValueW(key, wide_name(RUN_VALUE).as_ptr()) };
    unsafe {
        RegCloseKey(key);
    }
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("cannot remove the startup entry ({status})"))
    }
}

fn with_run_key(body: impl FnOnce(HKEY) -> Result<(), String>) -> Result<(), String> {
    let mut key: HKEY = std::ptr::null_mut();
    let created =
        unsafe { RegCreateKeyW(HKEY_CURRENT_USER, wide_name(RUN_SUBKEY).as_ptr(), &mut key) };
    if created != ERROR_SUCCESS {
        return Err(format!("cannot open the startup key ({created})"));
    }
    let result = body(key);
    unsafe {
        RegCloseKey(key);
    }
    result
}

fn wide_name(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
