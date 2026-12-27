//! Generates a crisp multi-resolution (16/32/48 px) anti-aliased Windows .ico
//! and embeds it with version metadata into whatslite.exe via windres (0 external crates).

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR set by Cargo"));
    let ico_path = out_dir.join("whatslite.ico");
    let rc_path = out_dir.join("whatslite.rc");
    let obj_path = out_dir.join("whatslite_res.o");

    let ico_bytes = build_ico(&[16, 32, 48]);
    fs::write(&ico_path, ico_bytes).expect("failed to write whatslite.ico");

    let rc = r#"1 ICON "whatslite.ico"

1 VERSIONINFO
FILEVERSION 0,6,0,0
PRODUCTVERSION 0,6,0,0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "ProductName", "WhatsLite\0"
      VALUE "FileDescription", "WhatsLite - Klien WhatsApp Native Ringan\0"
      VALUE "OriginalFilename", "whatslite.exe\0"
      VALUE "InternalName", "whatslite\0"
      VALUE "FileVersion", "0.6.0\0"
      VALUE "ProductVersion", "0.6.0\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#;
    fs::write(&rc_path, rc).expect("failed to write whatslite.rc");

    let status = Command::new("windres")
        .current_dir(&out_dir)
        .args(["-O", "coff", "-i", "whatslite.rc", "-o", "whatslite_res.o"])
        .status();

    match status {
        Ok(s) if s.success() => {
            println!("cargo:rustc-link-arg-bin=whatslite={}", obj_path.display());
        }
        Ok(s) => {
            println!("cargo:warning=windres exited with {s}; exe icon not embedded");
        }
        Err(err) => {
            println!("cargo:warning=windres unavailable ({err}); exe icon not embedded");
        }
    }
}

/// Builds a standard multi-size 32-bit BGRA ICO file with 4x4 supersampled anti-aliasing.
fn build_ico(sizes: &[u32]) -> Vec<u8> {
    let mut images: Vec<(u32, Vec<u8>)> = Vec::with_capacity(sizes.len());
    for &sz in sizes {
        images.push((sz, render_dib_icon(sz)));
    }

    let count = images.len() as u16;
    let mut out = Vec::new();
    // ICONDIR header (6 bytes)
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type = ICO
    out.extend_from_slice(&count.to_le_bytes());

    let mut offset = 6u32 + (images.len() as u32) * 16;
    for (sz, dib) in &images {
        let dim = if *sz >= 256 { 0u8 } else { *sz as u8 };
        out.push(dim); // width
        out.push(dim); // height
        out.push(0); // color palette
        out.push(0); // reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bpp
        out.extend_from_slice(&(dib.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += dib.len() as u32;
    }
    for (_, dib) in images {
        out.extend_from_slice(&dib);
    }
    out
}

/// Renders an anti-aliased emerald chat bubble with a crisp white "W" emblem as an ICO DIB.
fn render_dib_icon(size: u32) -> Vec<u8> {
    let w = size as usize;
    let h = size as usize;
    let mask_stride = ((w + 31) / 32) * 4;
    let pixel_bytes = w * h * 4;
    let mask_bytes = mask_stride * h;

    let mut dib = Vec::with_capacity(40 + pixel_bytes + mask_bytes);
    // BITMAPINFOHEADER (40 bytes); ICO height is 2*h (XOR + AND masks).
    dib.extend_from_slice(&40u32.to_le_bytes());
    dib.extend_from_slice(&(size as i32).to_le_bytes());
    dib.extend_from_slice(&((size * 2) as i32).to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes()); // planes
    dib.extend_from_slice(&32u16.to_le_bytes()); // bit count
    dib.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    dib.extend_from_slice(&((pixel_bytes + mask_bytes) as u32).to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());

    // ICO DIB pixel rows are stored bottom-up (y = h-1 down to 0).
    let mut mask = vec![0u8; mask_bytes];
    for row in 0..h {
        let y = (h - 1 - row) as f32;
        for col in 0..w {
            let x = col as f32;
            let (b, g, r, a) = sample_icon_pixel(x, y, size as f32);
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

/// 4x4 supersampled procedural WhatsLite icon: emerald speech bubble + bold white 'W'.
fn sample_icon_pixel(px: f32, py: f32, size: f32) -> (u8, u8, u8, u8) {
    let mut acc_r = 0.0f32;
    let mut acc_g = 0.0f32;
    let mut acc_b = 0.0f32;
    let mut acc_a = 0.0f32;

    for sy in 0..4 {
        for sx in 0..4 {
            let u = (px + (sx as f32 + 0.5) * 0.25) / size;
            let v = (py + (sy as f32 + 0.5) * 0.25) / size;
            let (r, g, b, a) = eval_icon(u, v);
            acc_r += r * a;
            acc_g += g * a;
            acc_b += b * a;
            acc_a += a;
        }
    }

    let a = acc_a / 16.0;
    if a <= 0.001 {
        return (0, 0, 0, 0);
    }
    let r = (acc_r / acc_a).clamp(0.0, 255.0) as u8;
    let g = (acc_g / acc_a).clamp(0.0, 255.0) as u8;
    let b = (acc_b / acc_a).clamp(0.0, 255.0) as u8;
    let alpha = (a * 255.0).clamp(0.0, 255.0) as u8;
    (b, g, r, alpha)
}

fn eval_icon(u: f32, v: f32) -> (f32, f32, f32, f32) {
    // Main circle centered at (0.52, 0.48) radius 0.43 + crisp bottom-left chat bubble tail.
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

    // Crisp white geometric "W" glyph inside bubble (4 connected thick strokes).
    let thick = 0.062;
    let in_w = seg_dist(u, v, 0.28, 0.34, 0.38, 0.64) <= thick
        || seg_dist(u, v, 0.38, 0.64, 0.52, 0.44) <= thick
        || seg_dist(u, v, 0.52, 0.44, 0.66, 0.64) <= thick
        || seg_dist(u, v, 0.66, 0.64, 0.76, 0.34) <= thick;

    if in_w {
        (255.0, 255.0, 255.0, 1.0)
    } else {
        // Vibrant WhatsApp-emerald vertical gradient (#00C49A top -> #008F6F bottom)
        let t = v.clamp(0.0, 1.0);
        let r = 0.0;
        let g = 196.0 * (1.0 - t) + 143.0 * t;
        let b = 154.0 * (1.0 - t) + 111.0 * t;
        (r, g, b, 1.0)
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
    let cx = ax + abx * t;
    let cy = ay + aby * t;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}
