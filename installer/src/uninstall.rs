//! Lightweight native Windows uninstaller for WhatsLite.
#![windows_subsystem = "windows"]

mod common;

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MessageBoxW,
};

use common::{
    app_data_dir, close_running_whatslite, delete_uninstall_entry, delete_whatsapp_protocol,
    desktop_shortcut, set_autostart, start_menu_shortcut, to_wide,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn main() {
    let mut silent = false;
    let mut remove_data = false;
    let mut no_system_changes = false;
    let mut custom_dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--silent" => silent = true,
            "--remove-data" => remove_data = true,
            "--no-system-changes" => no_system_changes = true,
            "--dir" => {
                if let Some(d) = args.next() {
                    custom_dir = Some(PathBuf::from(d));
                }
            }
            _ => {}
        }
    }

    if !silent
        && !confirm(
            "Hapus Instalasi WhatsLite",
            "Apakah Anda yakin ingin menghapus aplikasi WhatsLite dari komputer ini?",
        )
    {
        return;
    }

    let should_remove_data = if silent {
        remove_data
    } else if app_data_dir().is_some_and(|p| p.exists()) {
        confirm(
            "Hapus Data Lokal?",
            "Hapus juga riwayat chat, lampiran, dan sesi WhatsApp lokal di %LOCALAPPDATA%\\WhatsLite?\n\nPilih 'No' jika ingin menyimpan arsip chat Anda.",
        )
    } else {
        false
    };

    close_running_whatslite();

    let current_exe = std::env::current_exe().ok();
    let install_dir = custom_dir
        .or_else(|| {
            current_exe
                .as_ref()
                .and_then(|p| p.parent().map(PathBuf::from))
        })
        .unwrap_or_else(common::default_install_dir);

    let app_exe = install_dir.join("whatslite.exe");
    let _ = std::fs::remove_file(&app_exe);

    if !no_system_changes {
        if let Some(lnk) = start_menu_shortcut() {
            let _ = std::fs::remove_file(lnk);
        }
        if let Some(lnk) = desktop_shortcut() {
            let _ = std::fs::remove_file(lnk);
        }

        set_autostart(&app_exe, false);
        delete_whatsapp_protocol();
        delete_uninstall_entry();

        if should_remove_data
            && let Some(data_dir) = app_data_dir()
        {
            let _ = std::fs::remove_dir_all(data_dir);
        }
    }

    // Schedule clean removal of uninstall.exe itself and the empty install folder after exit,
    // only when running from inside the target install directory.
    if let Some(self_exe) = current_exe
        && self_exe.parent() == Some(install_dir.as_path())
    {
        let self_str = self_exe.to_string_lossy();
        let dir_str = install_dir.to_string_lossy();
        let raw = format!(
            "/C ping 127.0.0.1 -n 3 > nul & del /f /q \"{self_str}\" & rmdir \"{dir_str}\""
        );
        let _ = Command::new("cmd.exe")
            .raw_arg(&raw)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }

    if !silent {
        info(
            "WhatsLite Dihapus",
            "WhatsLite berhasil dihapus dari komputer Anda.",
        );
    }
}

fn confirm(title: &str, msg: &str) -> bool {
    let t = to_wide(title);
    let m = to_wide(msg);
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            m.as_ptr(),
            t.as_ptr(),
            MB_YESNO | MB_ICONQUESTION,
        ) == IDYES
    }
}

fn info(title: &str, msg: &str) {
    let t = to_wide(title);
    let m = to_wide(msg);
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            m.as_ptr(),
            t.as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}
