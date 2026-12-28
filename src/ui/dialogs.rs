//! Native Windows dialogs, clipboard helpers, and safe attachment opening.

use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{GlobalFree, HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    GetDIBits, GetObjectW, HBITMAP,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GetProcessHeap, GlobalAlloc, GlobalLock, GlobalUnlock, HeapCompact,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
use windows_sys::Win32::UI::Controls::Dialogs::{
    CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW, GetOpenFileNameW, GetSaveFileNameW,
    OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::Shell::{
    DragFinish, DragQueryFileW, DragQueryPoint, HDROP, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx, IDYES, MB_ICONQUESTION, MB_YESNO,
    MessageBoxW, SW_SHOWNORMAL,
};

use crate::model::{PendingFile, format_bytes, now_unix};
use crate::safety;
use crate::ui::theme::to_wide;
use crate::ui::wic;

/// Maximum files accepted in a single drag-and-drop / paste / picker batch.
pub const MAX_DROP_FILES: usize = 10;

const CF_BITMAP: u32 = 2;
const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;

/// Result of inspecting the Windows clipboard on `Ctrl+V`.
pub enum ClipboardPaste {
    /// Files copied from Explorer (`CF_HDROP`).
    Files(Vec<PathBuf>),
    /// Bitmap/screenshot saved to a PNG file via Windows WIC.
    ImageFile(PathBuf),
    /// Clipboard contains plain text (or nothing attachable) — let standard EDIT paste handle it.
    PlainText,
}

/// Opens the native Windows file picker supporting multi-selection of images or documents.
pub fn pick_files_to_send(hwnd: HWND) -> Vec<PathBuf> {
    let mut file_buf = vec![0u16; 32_768];
    let filter: Vec<u16> =
        "Semua File (*.*)\0*.*\0Gambar (*.jpg;*.png;*.webp)\0*.jpg;*.jpeg;*.png;*.webp\0Dokumen (*.pdf;*.docx;*.xlsx;*.txt)\0*.pdf;*.docx;*.xlsx;*.txt\0\0"
            .encode_utf16()
            .collect();
    let title = to_wide("Pilih Foto atau Dokumen untuk Dikirim");
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = file_buf.as_mut_ptr();
    ofn.nMaxFile = file_buf.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_FILEMUSTEXIST
        | OFN_PATHMUSTEXIST
        | OFN_NOCHANGEDIR
        | OFN_ALLOWMULTISELECT
        | OFN_EXPLORER;

    // SAFETY: `ofn` and all pointed buffers remain valid for the duration of the modal dialog.
    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if ok == 0 {
        return Vec::new();
    }
    parse_multi_open_buffer(&file_buf)
}

fn parse_multi_open_buffer(buf: &[u16]) -> Vec<PathBuf> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    while start < buf.len() {
        let Some(rel_end) = buf[start..].iter().position(|&c| c == 0) else {
            break;
        };
        if rel_end == 0 {
            break;
        }
        parts.push(String::from_utf16_lossy(&buf[start..start + rel_end]));
        start += rel_end + 1;
    }
    match parts.len() {
        0 => Vec::new(),
        1 => vec![PathBuf::from(&parts[0])],
        _ => {
            let dir = Path::new(&parts[0]);
            parts[1..]
                .iter()
                .take(MAX_DROP_FILES)
                .map(|name| dir.join(name))
                .collect()
        }
    }
}

/// Checks if the Windows clipboard holds copied files (`CF_HDROP`) or an image/screenshot
/// (`CF_BITMAP` / `CF_DIB` / `CF_DIBV5`). If an image is present, encodes it to a PNG inside `paste_dir`.
pub fn read_clipboard_attachment(hwnd: HWND, paste_dir: &Path) -> Result<ClipboardPaste, String> {
    unsafe {
        let has_files = IsClipboardFormatAvailable(CF_HDROP) != 0;
        let has_img = IsClipboardFormatAvailable(CF_BITMAP) != 0
            || IsClipboardFormatAvailable(CF_DIB) != 0
            || IsClipboardFormatAvailable(CF_DIBV5) != 0;
        if !has_files && !has_img {
            return Ok(ClipboardPaste::PlainText);
        }
        if OpenClipboard(hwnd) == 0 {
            return Ok(ClipboardPaste::PlainText);
        }

        // 1. Prefer CF_HDROP (copied files from Windows Explorer)
        if has_files {
            let h = GetClipboardData(CF_HDROP) as HDROP;
            if !h.is_null() {
                let mut paths = Vec::new();
                let count = DragQueryFileW(h, 0xFFFF_FFFF, std::ptr::null_mut(), 0);
                let limit = (count as usize).min(MAX_DROP_FILES);
                for idx in 0..limit {
                    let len = DragQueryFileW(h, idx as u32, std::ptr::null_mut(), 0);
                    if len == 0 {
                        continue;
                    }
                    let mut buf = vec![0u16; (len + 1) as usize];
                    let written =
                        DragQueryFileW(h, idx as u32, buf.as_mut_ptr(), buf.len() as u32);
                    if written > 0 {
                        paths.push(PathBuf::from(String::from_utf16_lossy(
                            &buf[..written as usize],
                        )));
                    }
                }
                CloseClipboard();
                if !paths.is_empty() {
                    return Ok(ClipboardPaste::Files(paths));
                }
                return Ok(ClipboardPaste::PlainText);
            }
        }

        // 2. Screenshot / copied image via Windows auto-synthesized CF_BITMAP -> GetDIBits -> WIC PNG
        if has_img {
            let hbmp = GetClipboardData(CF_BITMAP) as HBITMAP;
            if !hbmp.is_null() {
                let mut bm: BITMAP = std::mem::zeroed();
                let got = GetObjectW(
                    hbmp,
                    size_of::<BITMAP>() as i32,
                    (&mut bm as *mut BITMAP).cast(),
                );
                if got > 0 && bm.bmWidth > 0 && bm.bmHeight > 0 {
                    let w = bm.bmWidth as u32;
                    let h = bm.bmHeight as u32;
                    let mut bmi: BITMAPINFO = std::mem::zeroed();
                    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
                    bmi.bmiHeader.biWidth = bm.bmWidth;
                    bmi.bmiHeader.biHeight = -bm.bmHeight; // top-down
                    bmi.bmiHeader.biPlanes = 1;
                    bmi.bmiHeader.biBitCount = 32;
                    bmi.bmiHeader.biCompression = BI_RGB;

                    let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
                    let hdc = CreateCompatibleDC(std::ptr::null_mut());
                    let lines = if !hdc.is_null() {
                        let r = GetDIBits(
                            hdc,
                            hbmp,
                            0,
                            h,
                            pixels.as_mut_ptr().cast(),
                            &mut bmi,
                            DIB_RGB_COLORS,
                        );
                        DeleteDC(hdc);
                        r
                    } else {
                        0
                    };
                    CloseClipboard();

                    if lines > 0 {
                        let ts = now_unix();
                        let nanos = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.subsec_millis())
                            .unwrap_or(0);
                        let out = paste_dir.join(format!("screenshot-{ts}-{nanos:03}.png"));
                        wic::encode_bgra_to_png(w, h, &pixels, &out)?;
                        return Ok(ClipboardPaste::ImageFile(out));
                    }
                    return Err("Gagal membaca piksel gambar dari clipboard.".into());
                }
            }
        }

        CloseClipboard();
        Ok(ClipboardPaste::PlainText)
    }
}

/// Converts validated local paths into `PendingFile` items for the staging preview bar.
pub fn build_pending_files(paths: Vec<PathBuf>, cleanup_on_cancel: bool) -> Vec<PendingFile> {
    paths
        .into_iter()
        .filter_map(|path| {
            let meta = std::fs::metadata(&path).ok()?;
            if !meta.is_file() {
                return None;
            }
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file")
                .to_owned();
            let (_, is_image) = safety::classify_upload_file(&path);
            Some(PendingFile {
                path,
                name,
                size: meta.len(),
                is_image,
                cleanup_on_cancel,
            })
        })
        .collect()
}

/// Opens a single-image native Windows picker for selecting a custom chat wallpaper.
pub fn pick_wallpaper_image(hwnd: HWND) -> Option<PathBuf> {
    let mut file_buf = vec![0u16; 4096];
    let filter: Vec<u16> =
        "Gambar Wallpaper (*.jpg;*.png;*.webp;*.bmp)\0*.jpg;*.jpeg;*.png;*.webp;*.bmp\0Semua File (*.*)\0*.*\0\0"
            .encode_utf16()
            .collect();
    let title = to_wide("Pilih Gambar Wallpaper Area Chat");
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = file_buf.as_mut_ptr();
    ofn.nMaxFile = file_buf.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    if unsafe { GetOpenFileNameW(&mut ofn) } == 0 {
        return None;
    }
    let len = file_buf.iter().position(|&c| c == 0).unwrap_or(0);
    (len > 0).then(|| PathBuf::from(String::from_utf16_lossy(&file_buf[..len])))
}

/// Opens a native Windows file picker for selecting a custom `.wav` notification sound.
pub fn pick_notification_wav(hwnd: HWND) -> Option<PathBuf> {
    let mut file_buf = vec![0u16; 4096];
    let filter: Vec<u16> = "File Suara WAV (*.wav)\0*.wav\0\0"
        .encode_utf16()
        .collect();
    let title = to_wide("Pilih Suara Notifikasi Custom (.wav)");
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = file_buf.as_mut_ptr();
    ofn.nMaxFile = file_buf.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    if unsafe { GetOpenFileNameW(&mut ofn) } == 0 {
        return None;
    }
    let len = file_buf.iter().position(|&c| c == 0).unwrap_or(0);
    (len > 0).then(|| PathBuf::from(String::from_utf16_lossy(&file_buf[..len])))
}

/// Opens the native Windows Color Picker (`ChooseColorW`) and returns the chosen `0x00RRGGBB`.
pub fn pick_custom_color(hwnd: HWND, initial_rrggbb: u32) -> Option<u32> {
    let r = (initial_rrggbb >> 16) & 0xFF;
    let g = (initial_rrggbb >> 8) & 0xFF;
    let b = initial_rrggbb & 0xFF;
    let mut custom = [
        0x0084_A800u32, // Emerald
        0x00E9_7D2B,    // Ocean Blue
        0x00A7_9A0E,    // Teal
        0x00F1_6663,    // Indigo
        0x0006_77D9,    // Amber
        0x0048_1DE1,    // Rose
        0x008B_7464,    // Slate
        0x00FF_FFFF,
        0x00FF_FFFF,
        0x00FF_FFFF,
        0x00FF_FFFF,
        0x00FF_FFFF,
        0x00FF_FFFF,
        0x00FF_FFFF,
        0x00FF_FFFF,
        0x00FF_FFFF,
    ];
    let mut cc: CHOOSECOLORW = unsafe { std::mem::zeroed() };
    cc.lStructSize = size_of::<CHOOSECOLORW>() as u32;
    cc.hwndOwner = hwnd;
    cc.rgbResult = r | (g << 8) | (b << 16);
    cc.lpCustColors = custom.as_mut_ptr();
    cc.Flags = CC_FULLOPEN | CC_RGBINIT;
    if unsafe { ChooseColorW(&mut cc) } == 0 {
        return None;
    }
    let cr = cc.rgbResult & 0xFF;
    let cg = (cc.rgbResult >> 8) & 0xFF;
    let cb = (cc.rgbResult >> 16) & 0xFF;
    Some((cr << 16) | (cg << 8) | cb)
}

/// Gently flashes the Windows taskbar button when an unmuted message arrives in the background.
pub fn flash_taskbar_once(hwnd: HWND) {
    let mut info = FLASHWINFO {
        cbSize: size_of::<FLASHWINFO>() as u32,
        hwnd,
        dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
        uCount: 2,
        dwTimeout: 0,
    };
    unsafe {
        FlashWindowEx(&mut info);
    }
}

/// Compacts the process default heap and hints Windows to trim unused pages from the working set,
/// dropping idle & post-sync RAM dramatically without touching active app state.
pub fn trim_working_set() {
    unsafe {
        let heap = GetProcessHeap();
        if !heap.is_null() {
            let _ = HeapCompact(heap, 0);
        }
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// Opens an external HTTP/HTTPS URL in the user's default browser only after strict validation.
pub fn open_url_safely(hwnd: HWND, raw_url: &str) -> bool {
    let Some(valid) = safety::validate_external_url(raw_url) else {
        return false;
    };
    let verb = to_wide("open");
    let target = to_wide(valid);
    // SAFETY: validated HTTP(S) URL with NUL-terminated UTF-16 buffers.
    unsafe {
        ShellExecuteW(
            hwnd,
            verb.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        ) as isize
            > 32
    }
}

/// Copies UTF-8 text to the Windows clipboard cleanly without external crates.
pub fn copy_to_clipboard(hwnd: HWND, text: &str) -> bool {
    let wide = to_wide(text);
    let byte_len = wide.len() * size_of::<u16>();
    // SAFETY: standard Win32 clipboard ownership transfer protocol.
    unsafe {
        if OpenClipboard(hwnd) == 0 {
            return false;
        }
        EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            CloseClipboard();
            return false;
        }
        let ptr = GlobalLock(hmem).cast::<u16>();
        if !ptr.is_null() {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            GlobalUnlock(hmem);
            if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                CloseClipboard();
                return false;
            }
        }
        CloseClipboard();
        true
    }
}

/// Copies an image file (JPG/PNG/WebP/BMP) onto the Windows clipboard as a standard `CF_DIB`
/// so users can paste directly from WhatsLite's Lightbox into any Windows app.
pub fn copy_image_to_clipboard(hwnd: HWND, path: &Path) -> Result<(), String> {
    let decoded = wic::decode_thumbnail(path, 4096, 4096)
        .ok_or_else(|| "Gagal membaca gambar untuk disalin.".to_owned())?;
    let w = decoded.width;
    let h = decoded.height;
    let header_sz = size_of::<BITMAPINFOHEADER>();
    let pixels_sz = (w as usize)
        .checked_mul(h as usize)
        .and_then(|v| v.checked_mul(4))
        .ok_or_else(|| "Ukuran gambar terlalu besar untuk clipboard.".to_owned())?;
    let total = header_sz + pixels_sz;

    // SAFETY: standard Win32 CF_DIB clipboard ownership transfer; frees handle on failure.
    unsafe {
        if OpenClipboard(hwnd) == 0 {
            return Err("Clipboard sedang sibuk.".into());
        }
        EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, total);
        if hmem.is_null() {
            CloseClipboard();
            return Err("Gagal mengalokasi memori clipboard.".into());
        }
        let ptr = GlobalLock(hmem).cast::<u8>();
        if ptr.is_null() {
            GlobalFree(hmem);
            CloseClipboard();
            return Err("Gagal mengunci memori clipboard.".into());
        }
        let mut hdr: BITMAPINFOHEADER = std::mem::zeroed();
        hdr.biSize = header_sz as u32;
        hdr.biWidth = w as i32;
        hdr.biHeight = h as i32; // bottom-up DIB for maximum app compatibility
        hdr.biPlanes = 1;
        hdr.biBitCount = 32;
        hdr.biCompression = BI_RGB;
        hdr.biSizeImage = pixels_sz as u32;
        std::ptr::copy_nonoverlapping((&hdr as *const BITMAPINFOHEADER).cast::<u8>(), ptr, header_sz);

        let dst_pixels = std::slice::from_raw_parts_mut(ptr.add(header_sz), pixels_sz);
        let row_bytes = (w as usize) * 4;
        for y in 0..h as usize {
            let src_row = &decoded.pixels[y * row_bytes..(y + 1) * row_bytes];
            let dst_y = (h as usize) - 1 - y;
            let dst_row = &mut dst_pixels[dst_y * row_bytes..(dst_y + 1) * row_bytes];
            for (spx, dpx) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
                // Composite premultiplied BGRA onto white so opaque DIB viewers show crisp colors.
                let inv_a = 255u16 - spx[3] as u16;
                dpx[0] = (spx[0] as u16 + inv_a).min(255) as u8;
                dpx[1] = (spx[1] as u16 + inv_a).min(255) as u8;
                dpx[2] = (spx[2] as u16 + inv_a).min(255) as u8;
                dpx[3] = 255;
            }
        }
        GlobalUnlock(hmem);
        if SetClipboardData(CF_DIB, hmem).is_null() {
            GlobalFree(hmem);
            CloseClipboard();
            return Err("Gagal menulis gambar ke clipboard.".into());
        }
        CloseClipboard();
    }
    Ok(())
}

/// Opens the native Windows Save As dialog and copies `src` to the chosen destination path.
pub fn save_file_as(hwnd: HWND, src: &Path) -> Result<Option<PathBuf>, String> {
    if !src.is_file() {
        return Err("File sumber tidak ditemukan.".into());
    }
    let mut file_buf = vec![0u16; 4096];
    if let Some(name) = src.file_name().and_then(|s| s.to_str()) {
        for (slot, ch) in file_buf.iter_mut().zip(name.encode_utf16()) {
            *slot = ch;
        }
    }
    let filter: Vec<u16> =
        "Gambar (*.png;*.jpg;*.webp)\0*.png;*.jpg;*.jpeg;*.webp\0Semua File (*.*)\0*.*\0\0"
            .encode_utf16()
            .collect();
    let title = to_wide("Simpan Gambar Sebagai...");
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = file_buf.as_mut_ptr();
    ofn.nMaxFile = file_buf.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    if unsafe { GetSaveFileNameW(&mut ofn) } == 0 {
        return Ok(None);
    }
    let len = file_buf.iter().position(|&c| c == 0).unwrap_or(0);
    if len == 0 {
        return Ok(None);
    }
    let dst = PathBuf::from(String::from_utf16_lossy(&file_buf[..len]));
    std::fs::copy(src, &dst).map_err(|e| format!("Gagal menyimpan file: {e}"))?;
    Ok(Some(dst))
}

/// Opens a downloaded attachment only if its extension is in `safety::can_open_attachment`;
/// otherwise safely reveals it in Windows Explorer without executing it.
pub fn open_attachment_safely(hwnd: HWND, path: &Path) {
    if !path.is_file() {
        return;
    }
    if safety::can_open_attachment(path) {
        let verb = to_wide("open");
        let target = to_wide(&path.to_string_lossy());
        // SAFETY: both strings are NUL-terminated and live through the call.
        unsafe {
            ShellExecuteW(
                hwnd,
                verb.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
        }
    } else {
        let _ = std::process::Command::new("explorer.exe")
            .arg("/select,")
            .arg(path)
            .spawn();
    }
}

/// Shows a native Windows Yes/No confirmation dialog.
pub fn confirm_yes_no(hwnd: HWND, title: &str, message: &str) -> bool {
    let t = to_wide(title);
    let m = to_wide(message);
    // SAFETY: NUL-terminated UTF-16 strings.
    unsafe { MessageBoxW(hwnd, m.as_ptr(), t.as_ptr(), MB_YESNO | MB_ICONQUESTION) == IDYES }
}

/// Extracts all dropped file paths and drop client coordinates from a Win32 `WM_DROPFILES` handle,
/// always releasing `hdrop` via `DragFinish`.
pub fn extract_dropped_files(hdrop: HDROP) -> (POINT, Vec<PathBuf>) {
    let mut pt = POINT { x: 0, y: 0 };
    let mut paths = Vec::new();
    // SAFETY: `hdrop` is a valid HDROP supplied by WM_DROPFILES and finished unconditionally below.
    unsafe {
        DragQueryPoint(hdrop, &mut pt);
        let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, std::ptr::null_mut(), 0);
        let limit = (count as usize).min(MAX_DROP_FILES);
        for idx in 0..limit {
            let len = DragQueryFileW(hdrop, idx as u32, std::ptr::null_mut(), 0);
            if len == 0 {
                continue;
            }
            let mut buf = vec![0u16; (len + 1) as usize];
            let written = DragQueryFileW(hdrop, idx as u32, buf.as_mut_ptr(), buf.len() as u32);
            if written > 0 {
                paths.push(PathBuf::from(String::from_utf16_lossy(
                    &buf[..written as usize],
                )));
            }
        }
        DragFinish(hdrop);
    }
    (pt, paths)
}

/// Filters dropped paths to regular files (skipping directories) up to `MAX_DROP_FILES`,
/// returning `(valid_files, skipped_dirs)`.
pub fn filter_dropped_files(paths: Vec<PathBuf>) -> (Vec<PathBuf>, usize) {
    let mut valid = Vec::new();
    let mut skipped_dirs = 0usize;
    for path in paths {
        if valid.len() >= MAX_DROP_FILES {
            break;
        }
        if path.is_file() {
            valid.push(path);
        } else if path.is_dir() {
            skipped_dirs += 1;
        }
    }
    (valid, skipped_dirs)
}

/// Builds a concise confirmation prompt showing target chat and filenames/sizes before sending.
pub fn format_drop_confirm(chat_name: &str, files: &[PathBuf]) -> String {
    let mut out = if files.len() == 1 {
        format!("Kirim file ini ke \"{chat_name}\"?\n\n")
    } else {
        format!("Kirim {} file ini ke \"{chat_name}\"?\n\n", files.len())
    };
    for path in files {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file");
        let size = std::fs::metadata(path)
            .map(|m| format!(" ({})", format_bytes(m.len())))
            .unwrap_or_default();
        out.push_str(&format!("• {name}{size}\n"));
    }
    out
}

const RUN_REG_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const WHATSAPP_PROTO_KEY: &str = "Software\\Classes\\whatsapp";

/// Returns true if WhatsLite is configured in `HKCU\...\Run` to launch at Windows sign-in.
pub fn is_autostart_enabled() -> bool {
    read_hkcu_sz(RUN_REG_KEY, "WhatsLite")
        .is_some_and(|v| !v.trim().is_empty())
}

/// Enables or disables automatic background startup (`--background`) at Windows sign-in (per-user, no UAC).
pub fn set_autostart_background(enabled: bool) -> Result<(), String> {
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
        return Err(format!("Gagal membuka registry Run (kode {status})"));
    }
    let res = if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let cmd = format!("\"{}\" --background", exe.to_string_lossy());
        write_reg_sz(hkey, "WhatsLite", &cmd)
    } else {
        let name = to_wide("WhatsLite");
        let del = unsafe { RegDeleteValueW(hkey, name.as_ptr()) };
        if del == 0 || del == 2 {
            Ok(())
        } else {
            Err(format!("Gagal menghapus nilai autostart (kode {del})"))
        }
    };
    unsafe { RegCloseKey(hkey) };
    res
}

/// Returns true if the per-user `whatsapp://` URI handler points to WhatsLite.
pub fn is_whatsapp_protocol_registered() -> bool {
    read_hkcu_sz("Software\\Classes\\whatsapp\\shell\\open\\command", "")
        .is_some_and(|v| v.to_ascii_lowercase().contains("whatslite"))
}

/// Registers or unregisters the per-user `whatsapp://` URI handler in `HKCU\Software\Classes\whatsapp` (no UAC).
pub fn set_whatsapp_protocol_registered(enabled: bool) -> Result<(), String> {
    if !enabled {
        let subkey = to_wide(WHATSAPP_PROTO_KEY);
        let status = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, subkey.as_ptr()) };
        if status == 0 || status == 2 {
            return Ok(());
        }
        return Err(format!("Gagal menghapus registrasi whatsapp:// (kode {status})"));
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe_str = exe.to_string_lossy();
    write_hkcu_key_sz(WHATSAPP_PROTO_KEY, "", "URL:WhatsApp Protocol (WhatsLite)")?;
    write_hkcu_key_sz(WHATSAPP_PROTO_KEY, "URL Protocol", "")?;
    write_hkcu_key_sz(
        "Software\\Classes\\whatsapp\\DefaultIcon",
        "",
        &format!("\"{exe_str}\",0"),
    )?;
    write_hkcu_key_sz(
        "Software\\Classes\\whatsapp\\shell\\open\\command",
        "",
        &format!("\"{exe_str}\" \"%1\""),
    )?;
    Ok(())
}

/// Opens a local folder directly in Windows File Explorer.
pub fn open_folder_in_explorer(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
}

fn read_hkcu_sz(subkey: &str, value_name: &str) -> Option<String> {
    let sk = to_wide(subkey);
    let mut hkey: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, sk.as_ptr(), 0, KEY_READ, &mut hkey) } != 0 {
        return None;
    }
    let vn = to_wide(value_name);
    let vn_ptr = if value_name.is_empty() {
        std::ptr::null()
    } else {
        vn.as_ptr()
    };
    let mut reg_type: u32 = 0;
    let mut size: u32 = 0;
    let q1 = unsafe {
        RegQueryValueExW(
            hkey,
            vn_ptr,
            std::ptr::null_mut(),
            &mut reg_type,
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if q1 != 0 || reg_type != REG_SZ || size < 2 {
        unsafe { RegCloseKey(hkey) };
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    let q2 = unsafe {
        RegQueryValueExW(
            hkey,
            vn_ptr,
            std::ptr::null_mut(),
            &mut reg_type,
            buf.as_mut_ptr().cast::<u8>(),
            &mut size,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if q2 != 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

fn write_hkcu_key_sz(subkey: &str, name: &str, value: &str) -> Result<(), String> {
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
    if status != 0 {
        return Err(format!("RegCreateKeyExW gagal (kode {status})"));
    }
    let res = write_reg_sz(hkey, name, value);
    unsafe { RegCloseKey(hkey) };
    res
}

fn write_reg_sz(hkey: HKEY, name: &str, value: &str) -> Result<(), String> {
    let n = to_wide(name);
    let n_ptr = if name.is_empty() {
        std::ptr::null()
    } else {
        n.as_ptr()
    };
    let v = to_wide(value);
    let status = unsafe {
        RegSetValueExW(
            hkey,
            n_ptr,
            0,
            REG_SZ,
            v.as_ptr().cast::<u8>(),
            (v.len() * 2) as u32,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(format!("RegSetValueExW gagal (kode {status})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_dropped_files_keeps_files_and_skips_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("folder");
        std::fs::create_dir(&sub).unwrap();
        let f1 = dir.path().join("foto.png");
        let f2 = dir.path().join("laporan.pdf");
        std::fs::write(&f1, b"png").unwrap();
        std::fs::write(&f2, b"pdf-content").unwrap();

        let (valid, skipped) = filter_dropped_files(vec![sub, f1.clone(), f2.clone()]);
        assert_eq!(valid, vec![f1.clone(), f2]);
        assert_eq!(skipped, 1);

        let prompt = format_drop_confirm("Budi", &[f1]);
        assert!(prompt.contains("Budi"));
        assert!(prompt.contains("foto.png"));
    }
}
