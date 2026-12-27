//! Embeds the multi-res WhatsLite icon + VERSIONINFO into both setup and uninstall binaries,
//! and compresses whatslite.exe + whatslite-uninstall.exe when built with `--features embed-payload`.

use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use flate2::Compression;
use flate2::write::DeflateEncoder;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR set by Cargo"));

    if env::var("CARGO_FEATURE_EMBED_PAYLOAD").is_ok() {
        let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
        let app_exe = manifest_dir
            .parent()
            .unwrap()
            .join("target")
            .join("release")
            .join("whatslite.exe");
        let uninst_exe = manifest_dir
            .join("target")
            .join("release")
            .join("whatslite-uninstall.exe");

        println!("cargo:rerun-if-changed={}", app_exe.display());
        println!("cargo:rerun-if-changed={}", uninst_exe.display());

        compress_file(&app_exe, &out_dir.join("whatslite.exe.deflate"));
        compress_file(&uninst_exe, &out_dir.join("uninstall.exe.deflate"));
    }

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let ico_path = out_dir.join("whatslite.ico");
    fs::write(&ico_path, build_ico(&[16, 32, 48])).expect("failed to write whatslite.ico");

    compile_rc(
        &out_dir,
        "setup.rc",
        "setup_res.o",
        "whatslite-setup",
        "WhatsLite Setup",
        "Installer WhatsLite - Klien WhatsApp Native Ringan",
        "WhatsLite-Setup-0.4.0.exe",
    );
    compile_rc(
        &out_dir,
        "uninstall.rc",
        "uninstall_res.o",
        "whatslite-uninstall",
        "WhatsLite Uninstaller",
        "Penghapus Instalasi WhatsLite",
        "uninstall.exe",
    );
}

fn compress_file(src: &Path, dst: &Path) {
    let raw = fs::read(src).unwrap_or_else(|e| {
        panic!(
            "Gagal membaca payload {}: {e} (build whatslite.exe & whatslite-uninstall.exe terlebih dahulu)",
            src.display()
        )
    });
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
    enc.write_all(&raw).expect("deflate write");
    let compressed = enc.finish().expect("deflate finish");
    fs::write(dst, compressed).expect("write compressed payload");
}

#[allow(clippy::too_many_arguments)]
fn compile_rc(
    out_dir: &Path,
    rc_name: &str,
    obj_name: &str,
    bin_name: &str,
    product: &str,
    desc: &str,
    orig_file: &str,
) {
    let rc = format!(
        r#"1 ICON "whatslite.ico"

1 VERSIONINFO
FILEVERSION 0,4,0,0
PRODUCTVERSION 0,4,0,0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "ProductName", "{product}\0"
      VALUE "FileDescription", "{desc}\0"
      VALUE "OriginalFilename", "{orig_file}\0"
      VALUE "FileVersion", "0.4.0\0"
      VALUE "ProductVersion", "0.4.0\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#
    );
    fs::write(out_dir.join(rc_name), rc).expect("write rc");
    let status = Command::new("windres")
        .current_dir(out_dir)
        .args(["-O", "coff", "-i", rc_name, "-o", obj_name])
        .status()
        .expect("windres gagal dijalankan");
    assert!(status.success(), "windres gagal mengompilasi {rc_name}");
    println!(
        "cargo:rustc-link-arg-bin={bin_name}={}",
        out_dir.join(obj_name).display()
    );
}

fn build_ico(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<(u32, Vec<u8>)> = sizes
        .iter()
        .map(|&sz| (sz, render_dib_icon(sz)))
        .collect();
    let count = images.len() as u16;
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    let mut offset = 6u32 + (images.len() as u32) * 16;
    for (sz, dib) in &images {
        let dim = if *sz >= 256 { 0u8 } else { *sz as u8 };
        out.push(dim);
        out.push(dim);
        out.push(0);
        out.push(0);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(dib.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += dib.len() as u32;
    }
    for (_, dib) in images {
        out.extend_from_slice(&dib);
    }
    out
}

fn render_dib_icon(size: u32) -> Vec<u8> {
    let w = size as usize;
    let h = size as usize;
    let mask_stride = w.div_ceil(32) * 4;
    let pixel_bytes = w * h * 4;
    let mask_bytes = mask_stride * h;
    let mut dib = Vec::with_capacity(40 + pixel_bytes + mask_bytes);
    dib.extend_from_slice(&40u32.to_le_bytes());
    dib.extend_from_slice(&(size as i32).to_le_bytes());
    dib.extend_from_slice(&((size * 2) as i32).to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&((pixel_bytes + mask_bytes) as u32).to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    let mut mask = vec![0u8; mask_bytes];
    for row in 0..h {
        let y = (h - 1 - row) as f32;
        for col in 0..w {
            let (b, g, r, a) = sample_icon_pixel(col as f32, y, size as f32);
            dib.push(b);
            dib.push(g);
            dib.push(r);
            dib.push(a);
            if a < 128 {
                mask[row * mask_stride + (col / 8)] |= 1 << (7 - (col % 8));
            }
        }
    }
    dib.extend_from_slice(&mask);
    dib
}

fn sample_icon_pixel(px: f32, py: f32, size: f32) -> (u8, u8, u8, u8) {
    let (mut ar, mut ag, mut ab, mut aa) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for sy in 0..4 {
        for sx in 0..4 {
            let u = (px + (sx as f32 + 0.5) * 0.25) / size;
            let v = (py + (sy as f32 + 0.5) * 0.25) / size;
            let (r, g, b, a) = eval_icon(u, v);
            ar += r * a;
            ag += g * a;
            ab += b * a;
            aa += a;
        }
    }
    let a = aa / 16.0;
    if a <= 0.001 {
        return (0, 0, 0, 0);
    }
    (
        (ab / aa).clamp(0.0, 255.0) as u8,
        (ag / aa).clamp(0.0, 255.0) as u8,
        (ar / aa).clamp(0.0, 255.0) as u8,
        (a * 255.0).clamp(0.0, 255.0) as u8,
    )
}

fn eval_icon(u: f32, v: f32) -> (f32, f32, f32, f32) {
    let dx = u - 0.52;
    let dy = v - 0.48;
    let in_circle = dx * dx + dy * dy <= 0.43 * 0.43;
    let in_tail = u >= 0.09
        && u <= 0.40
        && v >= 0.62
        && v <= 0.91
        && (u - 0.09) <= (0.91 - v) * 1.15
        && (v - 0.62) <= (u - 0.09) * 1.35 + 0.22;
    if !in_circle && !in_tail {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let thick = 0.062;
    let in_w = seg_dist(u, v, 0.28, 0.34, 0.38, 0.64) <= thick
        || seg_dist(u, v, 0.38, 0.64, 0.52, 0.44) <= thick
        || seg_dist(u, v, 0.52, 0.44, 0.66, 0.64) <= thick
        || seg_dist(u, v, 0.66, 0.64, 0.76, 0.34) <= thick;
    if in_w {
        (255.0, 255.0, 255.0, 1.0)
    } else {
        let t = v.clamp(0.0, 1.0);
        (0.0, 196.0 * (1.0 - t) + 143.0 * t, 154.0 * (1.0 - t) + 111.0 * t, 1.0)
    }
}

fn seg_dist(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (abx, aby) = (bx - ax, by - ay);
    let len2 = abx * abx + aby * aby;
    if len2 <= 1e-6 {
        return ((px - ax).powi(2) + (py - ay).powi(2)).sqrt();
    }
    let t = (((px - ax) * abx + (py - ay) * aby) / len2).clamp(0.0, 1.0);
    ((px - (ax + abx * t)).powi(2) + (py - (ay + aby * t)).powi(2)).sqrt()
}
