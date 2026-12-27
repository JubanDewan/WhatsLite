//! Automatic Windows Light/Dark theme detection, DWM dark titlebar, and cached GDI resources.

use windows_sys::Win32::Foundation::{COLORREF, HWND};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CreateFontW, CreatePen, CreateSolidBrush, DEFAULT_CHARSET,
    DEFAULT_PITCH, DeleteObject, FF_SWISS, FW_BOLD, FW_NORMAL, FW_SEMIBOLD, HBRUSH, HFONT,
    HGDIOBJ, HPEN, OUT_DEFAULT_PRECIS, PS_SOLID,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
};

const DWMWA_USE_IMMERSIVE_DARK_MODE_BEFORE_20H1: u32 = 19;
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_CAPTION_COLOR: u32 = 35;

#[inline]
pub const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    pub bg: COLORREF,
    pub sidebar_bg: COLORREF,
    pub sidebar_active: COLORREF,
    pub sidebar_hover: COLORREF,
    pub header_bg: COLORREF,
    pub composer_bg: COLORREF,
    pub input_bg: COLORREF,
    pub border: COLORREF,
    pub text: COLORREF,
    pub text_muted: COLORREF,
    pub accent: COLORREF,
    pub accent_text: COLORREF,
    pub bubble_out: COLORREF,
    pub bubble_in: COLORREF,
    pub bubble_border: COLORREF,
    pub quote_bg: COLORREF,
    pub badge_bg: COLORREF,
    pub badge_text: COLORREF,
    pub danger: COLORREF,
    pub warning: COLORREF,
    pub tick_read: COLORREF,
    pub link: COLORREF,
}

impl Palette {
    pub fn light() -> Self {
        Self {
            dark: false,
            bg: rgb(244, 245, 247),
            sidebar_bg: rgb(255, 255, 255),
            sidebar_active: rgb(232, 245, 238),
            sidebar_hover: rgb(245, 247, 249),
            header_bg: rgb(255, 255, 255),
            composer_bg: rgb(255, 255, 255),
            input_bg: rgb(242, 244, 247),
            border: rgb(224, 228, 234),
            text: rgb(23, 28, 36),
            text_muted: rgb(102, 112, 128),
            accent: rgb(0, 148, 108),
            accent_text: rgb(255, 255, 255),
            bubble_out: rgb(217, 245, 229),
            bubble_in: rgb(255, 255, 255),
            bubble_border: rgb(216, 222, 230),
            quote_bg: rgb(232, 238, 243),
            badge_bg: rgb(0, 168, 132),
            badge_text: rgb(255, 255, 255),
            danger: rgb(208, 56, 56),
            warning: rgb(186, 120, 12),
            tick_read: rgb(0, 149, 246),
            link: rgb(10, 102, 194),
        }
    }

    pub fn dark() -> Self {
        Self {
            dark: true,
            bg: rgb(16, 20, 24),
            sidebar_bg: rgb(22, 27, 33),
            sidebar_active: rgb(24, 52, 45),
            sidebar_hover: rgb(30, 37, 45),
            header_bg: rgb(22, 27, 33),
            composer_bg: rgb(22, 27, 33),
            input_bg: rgb(33, 40, 48),
            border: rgb(44, 52, 62),
            text: rgb(236, 240, 245),
            text_muted: rgb(146, 158, 173),
            accent: rgb(0, 168, 132),
            accent_text: rgb(255, 255, 255),
            bubble_out: rgb(17, 74, 61),
            bubble_in: rgb(31, 38, 46),
            bubble_border: rgb(48, 57, 68),
            quote_bg: rgb(22, 29, 36),
            badge_bg: rgb(0, 168, 132),
            badge_text: rgb(12, 20, 18),
            danger: rgb(232, 92, 92),
            warning: rgb(232, 174, 68),
            tick_read: rgb(83, 189, 235),
            link: rgb(92, 184, 255),
        }
    }

    pub fn for_system() -> Self {
        if system_uses_dark_mode() {
            Self::dark()
        } else {
            Self::light()
        }
    }
}

/// Reads Windows `AppsUseLightTheme` from HKCU. Returns `true` for Dark Mode.
pub fn system_uses_dark_mode() -> bool {
    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
        .encode_utf16()
        .collect();
    let value: Vec<u16> = "AppsUseLightTheme\0".encode_utf16().collect();
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: NUL-terminated UTF-16 strings; hkey closed below if opened.
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if status != 0 {
        return false;
    }
    let mut light: u32 = 1;
    let mut reg_type: u32 = 0;
    let mut size: u32 = size_of::<u32>() as u32;
    // SAFETY: buffer matches size and hkey is valid.
    let q = unsafe {
        RegQueryValueExW(
            hkey,
            value.as_ptr(),
            std::ptr::null_mut(),
            &mut reg_type,
            (&mut light as *mut u32).cast::<u8>(),
            &mut size,
        )
    };
    // SAFETY: hkey was opened above.
    unsafe { RegCloseKey(hkey) };
    q == 0 && reg_type == REG_DWORD && light == 0
}

/// Applies the Windows 10/11 dark titlebar attribute (with Win10 pre-20H1 fallback + Win11 caption color)
/// and forces DWM to repaint the non-client frame immediately.
pub fn apply_titlebar_theme(hwnd: HWND, palette: &Palette) {
    let dark_val: i32 = i32::from(palette.dark);
    // SAFETY: 4-byte BOOL/COLORREF attributes matching documented DWMWA sizes.
    unsafe {
        let hr = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark_val as *const i32).cast(),
            size_of::<i32>() as u32,
        );
        if hr != 0 {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE_BEFORE_20H1,
                (&dark_val as *const i32).cast(),
                size_of::<i32>() as u32,
            );
        }
        let caption_color: COLORREF = palette.header_bg;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            (&caption_color as *const COLORREF).cast(),
            size_of::<COLORREF>() as u32,
        );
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

/// Cached GDI fonts and brushes rebuilt only when DPI or OS theme changes.
/// Automatically releases every GDI handle on Drop (zero GDI leaks).
pub struct GdiResources {
    pub font_regular: HFONT,
    pub font_semibold: HFONT,
    pub font_bold: HFONT,
    pub font_small: HFONT,
    pub font_title: HFONT,
    pub font_code: HFONT,
    pub brush_input: HBRUSH,
    pub brush_bg: HBRUSH,
    pub pen_border: HPEN,
}

impl GdiResources {
    pub fn new(dpi: u32, palette: &Palette) -> Self {
        let scale = |pt: i32| -((pt * dpi as i32 + 36) / 72);
        let segoe = to_wide("Segoe UI");
        let consolas = to_wide("Consolas");
        Self {
            font_regular: make_font(&segoe, scale(10), FW_NORMAL as i32),
            font_semibold: make_font(&segoe, scale(10), FW_SEMIBOLD as i32),
            font_bold: make_font(&segoe, scale(11), FW_BOLD as i32),
            font_small: make_font(&segoe, scale(8), FW_NORMAL as i32),
            font_title: make_font(&segoe, scale(15), FW_BOLD as i32),
            font_code: make_font(&consolas, scale(20), FW_BOLD as i32),
            // SAFETY: CreateSolidBrush and CreatePen return valid GDI handles freed in Drop.
            brush_input: unsafe { CreateSolidBrush(palette.input_bg) },
            brush_bg: unsafe { CreateSolidBrush(palette.bg) },
            pen_border: unsafe { CreatePen(PS_SOLID, 1, palette.border) },
        }
    }
}

impl Drop for GdiResources {
    fn drop(&mut self) {
        let objects: [HGDIOBJ; 9] = [
            self.font_regular,
            self.font_semibold,
            self.font_bold,
            self.font_small,
            self.font_title,
            self.font_code,
            self.brush_input,
            self.brush_bg,
            self.pen_border,
        ];
        for obj in objects {
            if !obj.is_null() {
                // SAFETY: each handle was created by this struct and is deleted once here.
                unsafe { DeleteObject(obj) };
            }
        }
    }
}

fn make_font(face: &[u16], height: i32, weight: i32) -> HFONT {
    // SAFETY: `face` is NUL-terminated UTF-16.
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            u32::from(DEFAULT_CHARSET),
            u32::from(OUT_DEFAULT_PRECIS),
            0,
            u32::from(CLEARTYPE_QUALITY),
            u32::from(DEFAULT_PITCH | FF_SWISS),
            face.as_ptr(),
        )
    }
}

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
