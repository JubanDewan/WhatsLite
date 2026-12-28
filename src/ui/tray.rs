//! Native Windows application icons (Taskbar 32x32, Titlebar/Tray 16x16) and System Tray notifications.

use std::path::Path;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject,
};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_NOSOUND, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateIconIndirect, DestroyIcon, FindWindowW, HICON, ICONINFO,
    IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, SendMessageW, WM_APP, WM_COPYDATA,
};

pub const WM_TRAY_CALLBACK: u32 = WM_APP + 2;
/// Dedicated message sent by the installer/uninstaller to exit WhatsLite even when close-to-tray is active.
pub const WM_APP_FORCE_QUIT: u32 = WM_APP + 40;
/// `COPYDATASTRUCT.dwData` tag used by a secondary instance to restore/open a deep link in the running instance.
pub const COPYDATA_OPEN_TARGET: usize = 0x574C_4F50;
/// Shell notification sent via `WM_TRAY_CALLBACK` when the user clicks a tray balloon popup.
pub const NIN_BALLOONUSERCLICK: u32 = 0x0405;
const TRAY_UID: u32 = 1;
const RESOURCE_ICON_ID: usize = 1;
const ASFW_ANY: u32 = 0xFFFF_FFFF;

/// Holds the per-data-dir Windows named mutex while WhatsLite is running.
pub struct SingleInstanceGuard(HANDLE);

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: handle returned by CreateMutexW.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// Ensures only one WhatsLite instance uses `data_dir`. If one is already running (even hidden in
/// the System Tray), activates it, forwards any `open_target` (`whatsapp://` / `wa.me` / phone),
/// and returns `None` so the caller can exit immediately.
pub fn acquire_single_instance_or_activate(
    data_dir: &Path,
    open_target: Option<&str>,
) -> Option<SingleInstanceGuard> {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in data_dir.to_string_lossy().to_ascii_lowercase().bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let name: Vec<u16> = format!("Local\\WhatsLite_Instance_{hash:016x}\0")
        .encode_utf16()
        .collect();
    // SAFETY: NUL-terminated UTF-16 mutex name.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        return Some(SingleInstanceGuard(std::ptr::null_mut()));
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe { CloseHandle(handle) };
        let class: Vec<u16> = "WhatsLiteMainWindow\0".encode_utf16().collect();
        let existing = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
        if !existing.is_null() {
            let payload = open_target.unwrap_or("").as_bytes();
            let cds = COPYDATASTRUCT {
                dwData: COPYDATA_OPEN_TARGET,
                cbData: payload.len() as u32,
                lpData: if payload.is_empty() {
                    std::ptr::null_mut()
                } else {
                    payload.as_ptr() as *mut core::ffi::c_void
                },
            };
            unsafe {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                SendMessageW(
                    existing,
                    WM_COPYDATA,
                    0,
                    (&cds as *const COPYDATASTRUCT) as LPARAM,
                );
            }
        }
        return None;
    }
    Some(SingleInstanceGuard(handle))
}

/// Loads the crisp embedded multi-resolution icon from `whatslite.exe` resources at `size` px,
/// falling back to a procedural anti-aliased icon if running outside the linked binary.
pub fn load_app_icon(size: i32) -> HICON {
    // SAFETY: MAKEINTRESOURCEW(1) loads the embedded `1 ICON` compiled by build.rs.
    let loaded = unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        LoadImageW(
            hinst,
            RESOURCE_ICON_ID as *const u16,
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        ) as HICON
    };
    if !loaded.is_null() {
        loaded
    } else {
        create_programmatic_icon(size)
    }
}

pub struct TrayIcon {
    hwnd: HWND,
    hicon_small: HICON,
    hicon_big: HICON,
    added: bool,
}

impl TrayIcon {
    pub fn install(hwnd: HWND) -> Self {
        let hicon_small = load_app_icon(16);
        let hicon_big = load_app_icon(32);

        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = TRAY_UID;
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.uCallbackMessage = WM_TRAY_CALLBACK;
        data.hIcon = hicon_small;
        write_wide_slice(&mut data.szTip, "WhatsLite — WhatsApp Ringan");

        // SAFETY: `data` has valid cbSize, hwnd, and icon handle.
        let added = unsafe { Shell_NotifyIconW(NIM_ADD, &data) != 0 };
        Self {
            hwnd,
            hicon_small,
            hicon_big,
            added,
        }
    }

    pub fn icon_small(&self) -> HICON {
        self.hicon_small
    }

    pub fn icon_big(&self) -> HICON {
        self.hicon_big
    }

    pub fn show_balloon(&self, title: &str, body: &str) {
        if !self.added {
            return;
        }
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = self.hwnd;
        data.uID = TRAY_UID;
        data.uFlags = NIF_INFO;
        // NIIF_NOSOUND prevents Windows Shell from double-playing its own beep on top of WhatsLite's sound setting.
        data.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
        write_wide_slice(&mut data.szInfoTitle, title);
        write_wide_slice(&mut data.szInfo, body);
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }

    pub fn set_tooltip(&self, tip: &str) {
        if !self.added {
            return;
        }
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = self.hwnd;
        data.uID = TRAY_UID;
        data.uFlags = NIF_TIP;
        write_wide_slice(&mut data.szTip, tip);
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.added {
            let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
            data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
            data.hWnd = self.hwnd;
            data.uID = TRAY_UID;
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &data);
            }
        }
        for icon in [self.hicon_small, self.hicon_big] {
            if !icon.is_null() {
                unsafe {
                    DestroyIcon(icon);
                }
            }
        }
    }
}

fn write_wide_slice(dst: &mut [u16], text: &str) {
    dst.fill(0);
    if dst.is_empty() {
        return;
    }
    let max = dst.len() - 1;
    for (slot, unit) in dst.iter_mut().take(max).zip(text.encode_utf16()) {
        *slot = unit;
    }
}

/// Fallback in-memory 32-bit anti-aliased WhatsLite icon (emerald speech bubble + white 'W').
fn create_programmatic_icon(size: i32) -> HICON {
    let w = size.max(16);
    let h = size.max(16);
    let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    unsafe {
        let color_bmp = CreateDIBSection(
            std::ptr::null_mut(),
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        if color_bmp.is_null() || bits.is_null() {
            return std::ptr::null_mut();
        }
        let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), (w * h) as usize);
        let sf = w as f32;
        for y in 0..h {
            for x in 0..w {
                let u = (x as f32 + 0.5) / sf;
                let v = (y as f32 + 0.5) / sf;
                let dx = u - 0.52;
                let dy = v - 0.48;
                let in_circle = dx * dx + dy * dy <= 0.43 * 0.43;
                let in_tail = u >= 0.09
                    && u <= 0.40
                    && v >= 0.62
                    && v <= 0.91
                    && (u - 0.09) <= (0.91 - v) * 1.15
                    && (v - 0.62) <= (u - 0.09) * 1.35 + 0.22;
                let px = if in_circle || in_tail {
                    let thick = 0.068;
                    let in_w = seg_dist(u, v, 0.28, 0.34, 0.38, 0.64) <= thick
                        || seg_dist(u, v, 0.38, 0.64, 0.52, 0.44) <= thick
                        || seg_dist(u, v, 0.52, 0.44, 0.66, 0.64) <= thick
                        || seg_dist(u, v, 0.66, 0.64, 0.76, 0.34) <= thick;
                    if in_w { 0xFFFF_FFFFu32 } else { 0xFF00_A884u32 }
                } else {
                    0x0000_0000u32
                };
                pixels[(y * w + x) as usize] = px;
            }
        }
        let mask_bmp = CreateBitmap(w, h, 1, 1, std::ptr::null());
        let info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&info);
        DeleteObject(color_bmp);
        DeleteObject(mask_bmp);
        icon
    }
}

fn seg_dist(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let abx = bx - ax;
    let aby = by - ay;
    let len2 = abx * abx + aby * aby;
    if len2 <= 1e-6 {
        return ((px - ax).powi(2) + (py - ay).powi(2)).sqrt();
    }
    let t = (((px - ax) * abx + (py - ay) * aby) / len2).clamp(0.0, 1.0);
    ((px - (ax + abx * t)).powi(2) + (py - (ay + aby * t)).powi(2)).sqrt()
}
