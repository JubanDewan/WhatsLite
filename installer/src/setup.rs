//! Native Win32 GUI Installer for WhatsLite (per-user, no UAC admin prompt, DEFLATE-compressed payload).
#![windows_subsystem = "windows"]

mod common;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use flate2::read::DeflateDecoder;
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_PITCH,
    DeleteObject, EndPaint, FF_SWISS, FW_BOLD, FW_NORMAL, FillRect, HBRUSH, HDC, HFONT,
    PAINTSTRUCT, SetBkColor, SetTextColor, UpdateWindow,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem,
    GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CreateWindowExW,
    DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetClientRect, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, IDC_ARROW, ICON_BIG, ICON_SMALL, LoadCursorW,
    MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MSG, MessageBoxW, PostQuitMessage, RegisterClassExW,
    SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SendMessageW, SetWindowLongPtrW, SetWindowTextW, ShowWindow,
    TranslateMessage, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_CTLCOLORBTN, WM_CTLCOLORSTATIC,
    WM_DESTROY, WM_PAINT, WM_SETFONT, WM_SETICON, WNDCLASSEXW, WS_CAPTION, WS_CHILD,
    WS_EX_APPWINDOW, WS_MINIMIZEBOX, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

use common::{
    APP_NAME, APP_VERSION, apply_dark_titlebar, close_running_whatslite, create_shortcut,
    default_install_dir, desktop_shortcut, load_embedded_icon, register_uninstall_entry,
    register_whatsapp_protocol, set_autostart, start_menu_shortcut, system_uses_dark_mode, to_wide,
};

#[cfg(feature = "embed-payload")]
const APP_DEFLATE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/whatslite.exe.deflate"));
#[cfg(feature = "embed-payload")]
const UNINST_DEFLATE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/uninstall.exe.deflate"));

#[cfg(not(feature = "embed-payload"))]
const APP_DEFLATE: &[u8] = &[];
#[cfg(not(feature = "embed-payload"))]
const UNINST_DEFLATE: &[u8] = &[];

const ID_CHK_START: isize = 101;
const ID_CHK_DESKTOP: isize = 102;
const ID_CHK_AUTOSTART: isize = 103;
const ID_CHK_LAUNCH: isize = 104;
const ID_BTN_INSTALL: isize = 105;
const ID_BTN_CANCEL: isize = 106;
const BST_CHECKED: usize = 1;

struct InstallOptions {
    install_dir: PathBuf,
    start_menu: bool,
    desktop: bool,
    autostart: bool,
    launch_after: bool,
    register_arp: bool,
}

fn perform_install(opts: &InstallOptions) -> Result<PathBuf, String> {
    if APP_DEFLATE.is_empty() || UNINST_DEFLATE.is_empty() {
        return Err("Payload installer belum disematkan (build dengan --features embed-payload).".into());
    }

    close_running_whatslite();

    std::fs::create_dir_all(&opts.install_dir)
        .map_err(|e| format!("Gagal membuat folder instalasi: {e}"))?;

    let app_exe = opts.install_dir.join("whatslite.exe");
    let uninst_exe = opts.install_dir.join("uninstall.exe");

    let app_bytes = decompress_to_file(APP_DEFLATE, &app_exe)?;
    let uninst_bytes = decompress_to_file(UNINST_DEFLATE, &uninst_exe)?;

    if opts.start_menu
        && let Some(lnk) = start_menu_shortcut()
    {
        create_shortcut(&lnk, &app_exe, "WhatsLite — Klien WhatsApp Native Ringan")?;
    }
    if opts.desktop
        && let Some(lnk) = desktop_shortcut()
    {
        create_shortcut(&lnk, &app_exe, "WhatsLite — Klien WhatsApp Native Ringan")?;
    }

    if opts.register_arp {
        let size_kb = ((app_bytes + uninst_bytes) / 1024).max(1) as u32;
        register_uninstall_entry(&opts.install_dir, &app_exe, &uninst_exe, size_kb)?;
        set_autostart(&app_exe, opts.autostart);
        register_whatsapp_protocol(&app_exe);
    }

    if opts.launch_after {
        let _ = Command::new(&app_exe).spawn();
    }
    Ok(app_exe)
}

fn decompress_to_file(deflate: &[u8], dst: &Path) -> Result<usize, String> {
    let mut decoder = DeflateDecoder::new(deflate);
    let mut out = Vec::new();
    decoder
        .read_to_end(&mut out)
        .map_err(|e| format!("Gagal mengekstrak {}: {e}", dst.display()))?;
    let tmp = dst.with_extension("tmp");
    std::fs::write(&tmp, &out)
        .map_err(|e| format!("Gagal menulis {}: {e}", dst.display()))?;
    let _ = std::fs::remove_file(dst);
    std::fs::rename(&tmp, dst)
        .map_err(|e| format!("Gagal memindahkan {}: {e}", dst.display()))?;
    Ok(out.len())
}

struct UiState {
    dark: bool,
    bg_color: COLORREF,
    fg_color: COLORREF,
    bg_brush: HBRUSH,
    font_title: HFONT,
    font_body: HFONT,
    chk_start: HWND,
    chk_desktop: HWND,
    chk_autostart: HWND,
    chk_launch: HWND,
    status_lbl: HWND,
    btn_install: HWND,
    install_dir: PathBuf,
}

impl Drop for UiState {
    fn drop(&mut self) {
        unsafe {
            if !self.bg_brush.is_null() {
                DeleteObject(self.bg_brush);
            }
            if !self.font_title.is_null() {
                DeleteObject(self.font_title);
            }
            if !self.font_body.is_null() {
                DeleteObject(self.font_body);
            }
        }
    }
}

fn main() {
    let mut silent = false;
    let mut custom_dir: Option<PathBuf> = None;
    let mut no_shortcuts = false;
    let mut no_launch = false;
    let mut no_register = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--silent" => silent = true,
            "--no-shortcuts" => no_shortcuts = true,
            "--no-launch" => no_launch = true,
            "--no-register" => no_register = true,
            "--dir" => {
                if let Some(d) = args.next() {
                    custom_dir = Some(PathBuf::from(d));
                }
            }
            _ => {}
        }
    }

    let install_dir = custom_dir.unwrap_or_else(default_install_dir);

    if silent {
        let opts = InstallOptions {
            install_dir,
            start_menu: !no_shortcuts,
            desktop: !no_shortcuts,
            autostart: false,
            launch_after: !no_launch,
            register_arp: !no_register,
        };
        if let Err(err) = perform_install(&opts) {
            eprintln!("Instalasi gagal: {err}");
            std::process::exit(1);
        }
        return;
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };
    let class_name = to_wide("WhatsLiteSetupWindow");
    let icon_big = load_embedded_icon(32);
    let icon_small = load_embedded_icon(16);

    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: icon_big,
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: icon_small,
    };
    unsafe { RegisterClassExW(&wc) };

    let sys_dpi = unsafe { GetDpiForSystem() }.max(96);
    let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let mut win_rc = RECT {
        left: 0,
        top: 0,
        right: s(468, sys_dpi),
        bottom: s(308, sys_dpi),
    };
    unsafe {
        AdjustWindowRectExForDpi(&mut win_rc, style, 0, WS_EX_APPWINDOW, sys_dpi);
    }
    let w = win_rc.right - win_rc.left;
    let h = win_rc.bottom - win_rc.top;
    let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let x = ((sw - w) / 2).max(0);
    let y = ((sh - h) / 2).max(0);

    let title = to_wide(&format!("Setup {APP_NAME} {APP_VERSION}"));
    let mut dir_box = install_dir;
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW,
            class_name.as_ptr(),
            title.as_ptr(),
            style,
            x,
            y,
            w,
            h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            (&mut dir_box as *mut PathBuf).cast(),
        )
    };
    if hwnd.is_null() {
        return;
    }
    apply_dark_titlebar(hwnd, system_uses_dark_mode());
    unsafe {
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as WPARAM, icon_big as LPARAM);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, icon_small as LPARAM);
        ShowWindow(hwnd, SW_SHOW);
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    unsafe {
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn s(px: i32, dpi: u32) -> i32 {
    (px * dpi as i32 + 48) / 96
}

fn make_font(dpi: u32, pt: i32, bold: bool) -> HFONT {
    let face = to_wide("Segoe UI");
    let height = -((pt * dpi as i32 + 36) / 72);
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            if bold { FW_BOLD as i32 } else { FW_NORMAL as i32 },
            0,
            0,
            0,
            u32::from(DEFAULT_CHARSET),
            0,
            0,
            u32::from(CLEARTYPE_QUALITY),
            u32::from(DEFAULT_PITCH | FF_SWISS),
            face.as_ptr(),
        )
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn make_ctrl(
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: isize,
    font: HFONT,
) -> HWND {
    let c = to_wide(class);
    let t = to_wide(text);
    let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };
    let ctrl = unsafe {
        CreateWindowExW(
            0,
            c.as_ptr(),
            t.as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            x,
            y,
            w,
            h,
            parent,
            id as windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
            hinst,
            std::ptr::null(),
        )
    };
    unsafe {
        SendMessageW(ctrl, WM_SETFONT, font as WPARAM, 1);
    }
    ctrl
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = lparam as *const windows_sys::Win32::UI::WindowsAndMessaging::CREATESTRUCTW;
        let install_dir = unsafe { (&*((*cs).lpCreateParams as *const PathBuf)).clone() };
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
        let dark = system_uses_dark_mode();
        let bg_color: COLORREF = if dark {
            22 | (27 << 8) | (33 << 16)
        } else {
            248 | (249 << 8) | (251 << 16)
        };
        let fg_color: COLORREF = if dark {
            236 | (240 << 8) | (245 << 16)
        } else {
            24 | (28 << 8) | (36 << 16)
        };
        let bg_brush = unsafe { CreateSolidBrush(bg_color) };
        let font_title = make_font(dpi, 14, true);
        let font_body = make_font(dpi, 10, false);

        unsafe {
            make_ctrl(
                hwnd,
                "STATIC",
                &format!("Pasang {APP_NAME} {APP_VERSION}"),
                0,
                s(24, dpi),
                s(18, dpi),
                s(420, dpi),
                s(28, dpi),
                0,
                font_title,
            );
            make_ctrl(
                hwnd,
                "STATIC",
                &format!(
                    "Klien WhatsApp native ultra-ringan (tanpa hak Administrator).\nTujuan: {}",
                    install_dir.display()
                ),
                0,
                s(24, dpi),
                s(50, dpi),
                s(420, dpi),
                s(42, dpi),
                0,
                font_body,
            );
        }

        let chk_start = unsafe {
            let c = make_ctrl(
                hwnd,
                "BUTTON",
                "Buat shortcut di Start Menu",
                BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
                s(24, dpi),
                s(102, dpi),
                s(380, dpi),
                s(24, dpi),
                ID_CHK_START,
                font_body,
            );
            SendMessageW(c, BM_SETCHECK, BST_CHECKED, 0);
            c
        };
        let chk_desktop = unsafe {
            let c = make_ctrl(
                hwnd,
                "BUTTON",
                "Buat shortcut di Desktop",
                BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
                s(24, dpi),
                s(130, dpi),
                s(380, dpi),
                s(24, dpi),
                ID_CHK_DESKTOP,
                font_body,
            );
            SendMessageW(c, BM_SETCHECK, BST_CHECKED, 0);
            c
        };
        let chk_autostart = unsafe {
            make_ctrl(
                hwnd,
                "BUTTON",
                "Jalankan di latar belakang (Tray) saat Windows menyala",
                BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
                s(24, dpi),
                s(158, dpi),
                s(380, dpi),
                s(24, dpi),
                ID_CHK_AUTOSTART,
                font_body,
            )
        };
        let chk_launch = unsafe {
            let c = make_ctrl(
                hwnd,
                "BUTTON",
                "Jalankan WhatsLite setelah instalasi selesai",
                BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
                s(24, dpi),
                s(186, dpi),
                s(380, dpi),
                s(24, dpi),
                ID_CHK_LAUNCH,
                font_body,
            );
            SendMessageW(c, BM_SETCHECK, BST_CHECKED, 0);
            c
        };

        let status_lbl = unsafe {
            make_ctrl(
                hwnd,
                "STATIC",
                "Siap dipasang - data lokal dan arsip chat yang sudah ada tetap aman.",
                0x0080, // SS_NOPREFIX
                s(24, dpi),
                s(222, dpi),
                s(420, dpi),
                s(22, dpi),
                0,
                font_body,
            )
        };

        let btn_install = unsafe {
            make_ctrl(
                hwnd,
                "BUTTON",
                "Pasang",
                BS_DEFPUSHBUTTON as u32 | WS_TABSTOP,
                s(248, dpi),
                s(258, dpi),
                s(96, dpi),
                s(32, dpi),
                ID_BTN_INSTALL,
                font_body,
            )
        };
        unsafe {
            make_ctrl(
                hwnd,
                "BUTTON",
                "Batal",
                BS_PUSHBUTTON as u32 | WS_TABSTOP,
                s(354, dpi),
                s(258, dpi),
                s(90, dpi),
                s(32, dpi),
                ID_BTN_CANCEL,
                font_body,
            );
        }

        let state = Box::new(UiState {
            dark,
            bg_color,
            fg_color,
            bg_brush,
            font_title,
            font_body,
            chk_start,
            chk_desktop,
            chk_autostart,
            chk_launch,
            status_lbl,
            btn_install,
            install_dir,
        });
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize) };
        return 0;
    }

    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut UiState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &mut *ptr };

    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut rc: RECT = unsafe { std::mem::zeroed() };
            unsafe {
                GetClientRect(hwnd, &mut rc);
                FillRect(hdc, &rc, state.bg_brush);
                EndPaint(hwnd, &ps);
            }
            0
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let hdc = wparam as HDC;
            unsafe {
                SetTextColor(hdc, state.fg_color);
                SetBkColor(hdc, state.bg_color);
            }
            let _ = state.dark;
            state.bg_brush as LRESULT
        }
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as isize;
            if id == ID_BTN_CANCEL {
                unsafe { DestroyWindow(hwnd) };
                return 0;
            }
            if id == ID_BTN_INSTALL {
                let txt = to_wide("Sedang memasang WhatsLite...");
                unsafe {
                    SetWindowTextW(state.status_lbl, txt.as_ptr());
                    EnableWindow(state.btn_install, 0);
                    UpdateWindow(hwnd);
                }
                let is_checked =
                    |c: HWND| unsafe { SendMessageW(c, BM_GETCHECK, 0, 0) as usize == BST_CHECKED };
                let opts = InstallOptions {
                    install_dir: state.install_dir.clone(),
                    start_menu: is_checked(state.chk_start),
                    desktop: is_checked(state.chk_desktop),
                    autostart: is_checked(state.chk_autostart),
                    launch_after: is_checked(state.chk_launch),
                    register_arp: true,
                };
                match perform_install(&opts) {
                    Ok(exe) => {
                        if !opts.launch_after {
                            let t = to_wide("Instalasi Selesai");
                            let m = to_wide(&format!(
                                "WhatsLite berhasil dipasang di:\n{}",
                                exe.display()
                            ));
                            unsafe {
                                MessageBoxW(hwnd, m.as_ptr(), t.as_ptr(), MB_OK | MB_ICONINFORMATION);
                            }
                        }
                        unsafe { DestroyWindow(hwnd) };
                    }
                    Err(err) => {
                        let t = to_wide("Instalasi Gagal");
                        let m = to_wide(&err);
                        unsafe {
                            MessageBoxW(hwnd, m.as_ptr(), t.as_ptr(), MB_OK | MB_ICONERROR);
                            EnableWindow(state.btn_install, 1);
                        }
                    }
                }
            }
            0
        }
        WM_CLOSE => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            let _ = unsafe { Box::from_raw(ptr) };
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
