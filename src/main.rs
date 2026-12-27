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
    let mut data_dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--demo" => demo = true,
            "--data-dir" => {
                if let Some(p) = args.next() {
                    data_dir = Some(PathBuf::from(p));
                }
            }
            "--help" | "-h" => {
                println!(
                    "WhatsLite — Klien WhatsApp Native Ringan\n\n\
                     Penggunaan:\n  \
                     whatslite [--demo] [--data-dir <folder>]\n\n\
                     Opsi:\n  \
                     --demo              Jalankan mode demo offline tanpa koneksi WhatsApp\n  \
                     --data-dir <folder> Gunakan folder penyimpanan lokal khusus"
                );
                return;
            }
            _ => {}
        }
    }

    let dir = data_dir.unwrap_or_else(default_data_dir);

    #[cfg(windows)]
    {
        if let Err(err) = whatslite::ui::run(dir, demo) {
            eprintln!("WhatsLite gagal dimulai: {err:#}");
            std::process::exit(1);
        }
    }

    #[cfg(not(windows))]
    {
        let _ = (dir, demo);
        eprintln!("WhatsLite GUI ditargetkan khusus untuk Windows (Win32 native).");
        std::process::exit(1);
    }
}
