//! WhatsLite entry point: lightweight CLI parsing, zero-bloat stderr logger, and native Win32 UI launch.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use whatslite::backend::default_data_dir;

struct TinyLogger;

impl log::Log for TinyLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("[{}] {}: {}", record.level(), record.target(), record.args());
        }
    }

    fn flush(&self) {}
}

static LOGGER: TinyLogger = TinyLogger;

fn main() {
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Warn);

    let mut demo = false;
    let mut start_in_background = false;
    let mut data_dir: Option<PathBuf> = None;
    let mut open_target: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--demo" => demo = true,
            "--background" | "--tray" => start_in_background = true,
            "--data-dir" => {
                if let Some(p) = args.next() {
                    data_dir = Some(PathBuf::from(p));
                }
            }
            "--help" | "-h" => {
                println!(
                    "WhatsLite v1.0.0 — Klien WhatsApp Native Ringan\n\n\
                     Penggunaan:\n  \
                     whatslite [--background] [--demo] [--data-dir <folder>] [<nomor | wa.me | whatsapp://>]\n\n\
                     Opsi:\n  \
                     --background        Mulai diam-diam di System Tray (hemat RAM)\n  \
                     --demo              Jalankan mode demo offline tanpa koneksi WhatsApp\n  \
                     --data-dir <folder> Gunakan folder penyimpanan lokal khusus"
                );
                return;
            }
            other if !other.starts_with('-') => {
                if open_target.is_none() {
                    open_target = Some(other.to_owned());
                }
            }
            _ => {}
        }
    }

    // Explicit deep link / phone argument always surfaces the window so the user sees the chat.
    if open_target.is_some() {
        start_in_background = false;
    }

    let dir = data_dir.unwrap_or_else(default_data_dir);

    #[cfg(windows)]
    {
        // Enforce single instance for live sessions: clicking shortcut or wa.me/whatsapp:// focuses existing window.
        let _instance_guard = if !demo {
            match whatslite::ui::tray::acquire_single_instance_or_activate(
                &dir,
                open_target.as_deref(),
            ) {
                Some(guard) => Some(guard),
                None => return,
            }
        } else {
            None
        };

        if let Err(err) = whatslite::ui::run(dir, demo, start_in_background, open_target) {
            eprintln!("WhatsLite gagal dimulai: {err:#}");
            std::process::exit(1);
        }
    }

    #[cfg(not(windows))]
    {
        let _ = (dir, demo, start_in_background, open_target);
        eprintln!("WhatsLite GUI ditargetkan khusus untuk Windows (Win32 native).");
        std::process::exit(1);
    }
}
