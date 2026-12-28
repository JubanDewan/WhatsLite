//! Shared Windows registry, shortcut (IShellLinkW), window-closing, and theme utilities
//! for both whatslite-setup and whatslite-uninstall.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, IPersistFile,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{Interface, PCWSTR};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, HICON, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, PostMessageW, SWP_FRAMECHANGED,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, WM_CLOSE,
};

pub const APP_NAME: &str = "WhatsLite";
pub const APP_VERSION: &str = "1.0.0";
pub const UNINSTALL_REG_KEY: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\WhatsLite";
pub const RUN_REG_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
pub const WHATSAPP_PROTO_KEY: &str = "Software\\Classes\\whatsapp";
/// Matches `WM_APP_FORCE_QUIT` (`WM_APP + 40`) in `whatslite` so close-to-tray builds exit cleanly.
const WM_APP_FORCE_QUIT: u32 = 0x8000 + 40;

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn default_install_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA")
        && !local.is_empty()
    {
        return Path::new(&local).join("Programs").join(APP_NAME);
    }
    PathBuf::from("C:\\Program Files\\WhatsLite")
}

pub fn app_data_dir() -> Option<PathBuf> {
    std::env::var("LOCALAPPDATA")
        .ok()
        .filter(|s| !s.is_empty())
        .map(|local| Path::new(&local).join(APP_NAME))
}

pub fn start_menu_shortcut() -> Option<PathBuf> {
    std::env::var("APPDATA")
        .ok()
        .filter(|s| !s.is_empty())
        .map(|roaming| {
            Path::new(&roaming)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("WhatsLite.lnk")
        })
}

pub fn desktop_shortcut() -> Option<PathBuf> {
    std::env::var("USERPROFILE")
        .ok()
        .filter(|s| !s.is_empty())
        .map(|home| Path::new(&home).join("Desktop").join("WhatsLite.lnk"))
}

/// Closes any running WhatsLite window cleanly (including background tray builds)
/// so `whatslite.exe` can be replaced or removed.
pub fn close_running_whatslite() {
    let class = to_wide("WhatsLiteMainWindow");
    for _ in 0..15 {
        let hwnd = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
        if hwnd.is_null() {
            return;
        }
        unsafe {
            PostMessageW(hwnd, WM_APP_FORCE_QUIT, 0, 0);
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Creates a native Windows `.lnk` shortcut using COM `IShellLinkW` + `IPersistFile` (zero subprocesses).
pub fn create_shortcut(lnk_path: &Path, target_exe: &Path, description: &str) -> Result<(), String> {
    if let Some(parent) = lnk_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let target_w = to_wide(&target_exe.to_string_lossy());
    let work_dir = target_exe
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let work_w = to_wide(&work_dir);
    let desc_w = to_wide(description);
    let lnk_w = to_wide(&lnk_path.to_string_lossy());

    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> windows::core::Result<()> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(PCWSTR(target_w.as_ptr()))?;
            link.SetWorkingDirectory(PCWSTR(work_w.as_ptr()))?;
            link.SetDescription(PCWSTR(desc_w.as_ptr()))?;
            link.SetIconLocation(PCWSTR(target_w.as_ptr()), 0)?;
            let persist: IPersistFile = link.cast()?;
            persist.Save(PCWSTR(lnk_w.as_ptr()), true)?;
            Ok(())
        })();
        if hr.is_ok() {
            CoUninitialize();
        }
        result.map_err(|e| e.to_string())
    }
}

pub fn register_uninstall_entry(
    install_dir: &Path,
    app_exe: &Path,
    uninstall_exe: &Path,
    size_kb: u32,
) -> Result<(), String> {
    let subkey = to_wide(UNINSTALL_REG_KEY);
    let mut hkey: HKEY = std::ptr::null_mut();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    if status != 0 {
        return Err(format!("RegCreateKeyExW gagal (kode {status})"));
    }

    let icon_val = format!("{},0", app_exe.to_string_lossy());
    let uninst_cmd = format!("\"{}\"", uninstall_exe.to_string_lossy());
    let quiet_cmd = format!("\"{}\" --silent", uninstall_exe.to_string_lossy());

    set_reg_sz(hkey, "DisplayName", APP_NAME);
    set_reg_sz(hkey, "DisplayVersion", APP_VERSION);
    set_reg_sz(hkey, "Publisher", APP_NAME);
    set_reg_sz(hkey, "DisplayIcon", &icon_val);
    set_reg_sz(hkey, "InstallLocation", &install_dir.to_string_lossy());
    set_reg_sz(hkey, "UninstallString", &uninst_cmd);
    set_reg_sz(hkey, "QuietUninstallString", &quiet_cmd);
    set_reg_dword(hkey, "EstimatedSize", size_kb);
    set_reg_dword(hkey, "NoModify", 1);
    set_reg_dword(hkey, "NoRepair", 1);

    unsafe {
        RegCloseKey(hkey);
    }
    Ok(())
}

pub fn delete_uninstall_entry() {
    let subkey = to_wide(UNINSTALL_REG_KEY);
    unsafe {
        RegDeleteTreeW(HKEY_CURRENT_USER, subkey.as_ptr());
    }
}

pub fn set_autostart(app_exe: &Path, enabled: bool) {
    let subkey = to_wide(RUN_REG_KEY);
    let mut hkey: HKEY = std::ptr::null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_WRITE,
            &mut hkey,
        )
    };
    if status != 0 {
        return;
    }
    if enabled {
        let cmd = format!("\"{}\" --background", app_exe.to_string_lossy());
        set_reg_sz(hkey, APP_NAME, &cmd);
    } else {
        let name = to_wide(APP_NAME);
        unsafe {
            RegDeleteValueW(hkey, name.as_ptr());
        }
    }
    unsafe {
        RegCloseKey(hkey);
    }
}

/// Registers the per-user `whatsapp://` URI protocol handler so `whatsapp://` links open WhatsLite (no UAC).
pub fn register_whatsapp_protocol(app_exe: &Path) {
    let exe_str = app_exe.to_string_lossy();
    let pairs = [
        (WHATSAPP_PROTO_KEY, "", "URL:WhatsApp Protocol (WhatsLite)".to_owned()),
        (WHATSAPP_PROTO_KEY, "URL Protocol", String::new()),
        (
            "Software\\Classes\\whatsapp\\DefaultIcon",
            "",
            format!("\"{exe_str}\",0"),
        ),
        (
            "Software\\Classes\\whatsapp\\shell\\open\\command",
            "",
            format!("\"{exe_str}\" \"%1\""),
        ),
    ];
    for (subkey, name, val) in pairs {
        let sk = to_wide(subkey);
        let mut hkey: HKEY = std::ptr::null_mut();
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                sk.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                std::ptr::null(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        };
        if status == 0 {
            if name.is_empty() {
                let v = to_wide(&val);
                unsafe {
                    RegSetValueExW(
                        hkey,
                        std::ptr::null(),
                        0,
                        REG_SZ,
                        v.as_ptr().cast::<u8>(),
                        (v.len() * 2) as u32,
                    );
                }
            } else {
                set_reg_sz(hkey, name, &val);
            }
            unsafe { RegCloseKey(hkey) };
        }
    }
}

pub fn delete_whatsapp_protocol() {
    let subkey = to_wide(WHATSAPP_PROTO_KEY);
    unsafe {
        RegDeleteTreeW(HKEY_CURRENT_USER, subkey.as_ptr());
    }
}

fn set_reg_sz(hkey: HKEY, name: &str, value: &str) {
    let n = to_wide(name);
    let v = to_wide(value);
    unsafe {
        RegSetValueExW(
            hkey,
            n.as_ptr(),
            0,
            REG_SZ,
            v.as_ptr().cast::<u8>(),
            (v.len() * size_of::<u16>()) as u32,
        );
    }
}

fn set_reg_dword(hkey: HKEY, name: &str, value: u32) {
    let n = to_wide(name);
    unsafe {
        RegSetValueExW(
            hkey,
            n.as_ptr(),
            0,
            REG_DWORD,
            (&value as *const u32).cast::<u8>(),
            size_of::<u32>() as u32,
        );
    }
}

pub fn system_uses_dark_mode() -> bool {
    let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let value = to_wide("AppsUseLightTheme");
    let mut hkey: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) } != 0 {
        return false;
    }
    let mut light: u32 = 1;
    let mut ty: u32 = 0;
    let mut sz: u32 = size_of::<u32>() as u32;
    let ok = unsafe {
        RegQueryValueExW(
            hkey,
            value.as_ptr(),
            std::ptr::null_mut(),
            &mut ty,
            (&mut light as *mut u32).cast::<u8>(),
            &mut sz,
        )
    };
    unsafe { RegCloseKey(hkey) };
    ok == 0 && ty == REG_DWORD && light == 0
}

pub fn apply_dark_titlebar(hwnd: HWND, dark: bool) {
    let val: i32 = i32::from(dark);
    unsafe {
        if DwmSetWindowAttribute(hwnd, 20, (&val as *const i32).cast(), 4) != 0 {
            let _ = DwmSetWindowAttribute(hwnd, 19, (&val as *const i32).cast(), 4);
        }
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
        );
    }
}

pub fn load_embedded_icon(size: i32) -> HICON {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        LoadImageW(
            hinst,
            1usize as *const u16,
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        ) as HICON
    }
}
