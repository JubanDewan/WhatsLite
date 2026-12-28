//! Zero-dependency Windows Imaging Component (WIC) helper:
//! - Lazy aspect-preserving thumbnail decode (JPG/PNG/BMP/GIF/WebP) into 32bpp PBGRA for Direct2D
//! - Fast lossless PNG encoding from 32bpp BGRA clipboard screenshots (`Win+Shift+S`, PrintScreen)

use std::path::Path;

use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat24bppBGR,
    GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::core::PCWSTR;

use crate::model::{CensorKind, CensorRect};
use crate::ui::theme::to_wide;

/// Maximum source dimension allowed for safe bounded decoding (prevents decompression bombs).
const MAX_SOURCE_DIM: u32 = 16_384;

pub struct DecodedThumb {
    pub width: u32,
    pub height: u32,
    /// Premultiplied 32-bit BGRA pixels (stride = `width * 4`).
    pub pixels: Vec<u8>,
}

/// RAII wrapper ensuring COM STA is initialized for WIC on the UI thread and cleaned up on exit.
pub struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    pub fn init_sta() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self {
            should_uninit: hr.is_ok(),
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn create_factory() -> windows::core::Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

/// Decodes an image file lazily with WIC (or pure-Rust WebP decoder for `.webp` stickers/images),
/// scaling down to fit inside `max_w x max_h` while preserving aspect ratio.
/// Returns premultiplied BGRA pixels ready for Direct2D.
pub fn decode_thumbnail(path: &Path, max_w: u32, max_h: u32) -> Option<DecodedThumb> {
    if !path.is_file() || max_w == 0 || max_h == 0 {
        return None;
    }
    let is_webp = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("webp"));
    if is_webp {
        if let Some(decoded) = decode_webp_thumbnail(path, max_w, max_h) {
            return Some(decoded);
        }
    }
    if let Some(decoded) = decode_wic_thumbnail(path, max_w, max_h) {
        return Some(decoded);
    }
    if !is_webp {
        return decode_webp_thumbnail(path, max_w, max_h);
    }
    None
}

/// Pure-Rust WebP decoder (frame 1 for animated stickers) into premultiplied 32bpp BGRA.
/// Works on every Windows 10/11 machine even without the Microsoft Store WebP Codec extension.
fn decode_webp_thumbnail(path: &Path, max_w: u32, max_h: u32) -> Option<DecodedThumb> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() == 0 || meta.len() > 8 * 1024 * 1024 {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let reader = std::io::BufReader::new(file);
    let mut decoder = image_webp::WebPDecoder::new(reader).ok()?;
    let (src_w, src_h) = decoder.dimensions();
    if src_w == 0 || src_h == 0 || src_w > 4096 || src_h > 4096 {
        return None;
    }
    let has_alpha = decoder.has_alpha();
    let buf_len = decoder.output_buffer_size()?;
    if buf_len > 64 * 1024 * 1024 {
        return None;
    }
    let mut raw = vec![0u8; buf_len];
    decoder.read_image(&mut raw).ok()?;

    let (dst_w, dst_h) = fit_dimensions(src_w, src_h, max_w, max_h);
    let bpp = if has_alpha { 4usize } else { 3usize };
    let expected = (src_w as usize).checked_mul(src_h as usize)?.checked_mul(bpp)?;
    if raw.len() < expected {
        return None;
    }

    let mut out = vec![0u8; (dst_w as usize).checked_mul(dst_h as usize)?.checked_mul(4)?];
    for dy in 0..dst_h {
        let sy_f = ((dy as f64 + 0.5) * (src_h as f64) / (dst_h as f64) - 0.5)
            .clamp(0.0, (src_h - 1) as f64);
        let sy0 = sy_f.floor() as u32;
        let sy1 = (sy0 + 1).min(src_h - 1);
        let fy = sy_f - sy0 as f64;
        for dx in 0..dst_w {
            let sx_f = ((dx as f64 + 0.5) * (src_w as f64) / (dst_w as f64) - 0.5)
                .clamp(0.0, (src_w - 1) as f64);
            let sx0 = sx_f.floor() as u32;
            let sx1 = (sx0 + 1).min(src_w - 1);
            let fx = sx_f - sx0 as f64;

            let sample = |x: u32, y: u32| -> [f64; 4] {
                let idx = ((y as usize) * (src_w as usize) + (x as usize)) * bpp;
                let r = raw[idx] as f64;
                let g = raw[idx + 1] as f64;
                let b = raw[idx + 2] as f64;
                let a = if has_alpha { raw[idx + 3] as f64 } else { 255.0 };
                [r, g, b, a]
            };
            let p00 = sample(sx0, sy0);
            let p10 = sample(sx1, sy0);
            let p01 = sample(sx0, sy1);
            let p11 = sample(sx1, sy1);
            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;

            let r = (p00[0] * w00 + p10[0] * w10 + p01[0] * w01 + p11[0] * w11).round().clamp(0.0, 255.0) as u32;
            let g = (p00[1] * w00 + p10[1] * w10 + p01[1] * w01 + p11[1] * w11).round().clamp(0.0, 255.0) as u32;
            let b = (p00[2] * w00 + p10[2] * w10 + p01[2] * w01 + p11[2] * w11).round().clamp(0.0, 255.0) as u32;
            let a = (p00[3] * w00 + p10[3] * w10 + p01[3] * w01 + p11[3] * w11).round().clamp(0.0, 255.0) as u32;

            // Direct2D expects premultiplied alpha in BGRA byte order.
            let di = ((dy as usize) * (dst_w as usize) + (dx as usize)) * 4;
            out[di] = ((b * a + 127) / 255) as u8;
            out[di + 1] = ((g * a + 127) / 255) as u8;
            out[di + 2] = ((r * a + 127) / 255) as u8;
            out[di + 3] = a as u8;
        }
    }
    Some(DecodedThumb {
        width: dst_w,
        height: dst_h,
        pixels: out,
    })
}

fn decode_wic_thumbnail(path: &Path, max_w: u32, max_h: u32) -> Option<DecodedThumb> {
    let wide = to_wide(&path.to_string_lossy());
    unsafe {
        let factory = create_factory().ok()?;
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                windows::Win32::Foundation::GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let mut src_w = 0u32;
        let mut src_h = 0u32;
        frame.GetSize(&mut src_w, &mut src_h).ok()?;
        if src_w == 0 || src_h == 0 || src_w > MAX_SOURCE_DIM || src_h > MAX_SOURCE_DIM {
            return None;
        }

        let (dst_w, dst_h) = fit_dimensions(src_w, src_h, max_w, max_h);
        let converter = factory.CreateFormatConverter().ok()?;

        if dst_w != src_w || dst_h != src_h {
            let scaler = factory.CreateBitmapScaler().ok()?;
            scaler
                .Initialize(&frame, dst_w, dst_h, WICBitmapInterpolationModeFant)
                .ok()?;
            converter
                .Initialize(
                    &scaler,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;
        } else {
            converter
                .Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;
        }

        let stride = dst_w.checked_mul(4)?;
        let total = (stride as usize).checked_mul(dst_h as usize)?;
        let mut pixels = vec![0u8; total];
        converter.CopyPixels(std::ptr::null(), stride, &mut pixels).ok()?;
        Some(DecodedThumb {
            width: dst_w,
            height: dst_h,
            pixels,
        })
    }
}

/// Encodes top-down 32-bit BGRA pixels (from Windows clipboard screenshot) into a PNG file via WIC.
pub fn encode_bgra_to_png(width: u32, height: u32, bgra: &[u8], out_path: &Path) -> Result<(), String> {
    if width == 0 || height == 0 || width > MAX_SOURCE_DIM || height > MAX_SOURCE_DIM {
        return Err("Dimensi gambar clipboard tidak valid.".into());
    }
    let stride = width
        .checked_mul(4)
        .ok_or_else(|| "Overflow stride gambar.".to_owned())?;
    let expected = (stride as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| "Overflow ukuran gambar.".to_owned())?;
    if bgra.len() < expected {
        return Err("Buffer piksel gambar tidak lengkap.".into());
    }
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let wide = to_wide(&out_path.to_string_lossy());
    unsafe {
        let factory = create_factory().map_err(|e| e.to_string())?;
        let bmp = factory
            .CreateBitmapFromMemory(
                width,
                height,
                &GUID_WICPixelFormat32bppBGRA,
                stride,
                &bgra[..expected],
            )
            .map_err(|e| e.to_string())?;

        // Convert to opaque 24bpp BGR for compact, universally compatible WhatsApp PNGs.
        let converter = factory.CreateFormatConverter().map_err(|e| e.to_string())?;
        converter
            .Initialize(
                &bmp,
                &GUID_WICPixelFormat24bppBGR,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(|e| e.to_string())?;

        let stream = factory.CreateStream().map_err(|e| e.to_string())?;
        stream
            .InitializeFromFilename(PCWSTR(wide.as_ptr()), GENERIC_WRITE.0)
            .map_err(|e| e.to_string())?;

        let encoder = factory
            .CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())
            .map_err(|e| e.to_string())?;
        encoder
            .Initialize(
                &stream,
                windows::Win32::Graphics::Imaging::WICBitmapEncoderNoCache,
            )
            .map_err(|e| e.to_string())?;

        let mut frame = None;
        encoder
            .CreateNewFrame(&mut frame, std::ptr::null_mut())
            .map_err(|e| e.to_string())?;
        let frame = frame.ok_or_else(|| "WIC gagal membuat frame PNG.".to_owned())?;
        frame.Initialize(None).map_err(|e| e.to_string())?;
        frame.SetSize(width, height).map_err(|e| e.to_string())?;
        let mut fmt = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut fmt).map_err(|e| e.to_string())?;
        frame
            .WriteSource(&converter, std::ptr::null())
            .map_err(|e| e.to_string())?;
        frame.Commit().map_err(|e| e.to_string())?;
        encoder.Commit().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Resizes an arbitrary user wallpaper image (JPG/PNG/WebP/BMP) down to at most `960x600`
/// and saves a fast-loading PNG cache so startup & RAM stay ultra-lightweight (~2.3 MB max).
pub fn prepare_wallpaper_cache(src: &Path, dst_png: &Path) -> Result<(), String> {
    let decoded = decode_thumbnail(src, 960, 600)
        .ok_or_else(|| "Gagal membaca file gambar wallpaper (format tidak didukung).".to_owned())?;
    encode_bgra_to_png(decoded.width, decoded.height, &decoded.pixels, dst_png)
}

/// Decodes a contact/group avatar, center-crops to a crisp `size x size` square, and applies
/// an anti-aliased circular alpha mask in premultiplied 32bpp BGRA (zero D2D layers needed).
pub fn decode_circular_avatar(path: &Path, size: u32) -> Option<DecodedThumb> {
    let target = size.clamp(16, 128);
    let src = decode_thumbnail(path, target * 2, target * 2)?;
    let sw = src.width;
    let sh = src.height;
    if sw == 0 || sh == 0 {
        return None;
    }
    let side = sw.min(sh);
    let crop_x = (sw - side) / 2;
    let crop_y = (sh - side) / 2;

    let mut out = vec![0u8; (target as usize) * (target as usize) * 4];
    let center = (target as f64 - 1.0) * 0.5;
    let radius = (target as f64) * 0.5 - 0.5;

    for dy in 0..target {
        let sy_f = (crop_y as f64)
            + (((dy as f64 + 0.5) * (side as f64) / (target as f64)) - 0.5)
                .clamp(0.0, (side.saturating_sub(1)) as f64);
        let sy0 = (sy_f.floor() as u32).min(sh - 1);
        let sy1 = (sy0 + 1).min(sh - 1);
        let fy = sy_f - sy0 as f64;
        let fy_dist = dy as f64 - center;

        for dx in 0..target {
            let fx_dist = dx as f64 - center;
            let dist = (fx_dist * fx_dist + fy_dist * fy_dist).sqrt();
            let mask = (radius - dist + 0.5).clamp(0.0, 1.0);
            if mask <= 0.0 {
                continue;
            }

            let sx_f = (crop_x as f64)
                + (((dx as f64 + 0.5) * (side as f64) / (target as f64)) - 0.5)
                    .clamp(0.0, (side.saturating_sub(1)) as f64);
            let sx0 = (sx_f.floor() as u32).min(sw - 1);
            let sx1 = (sx0 + 1).min(sw - 1);
            let fx = sx_f - sx0 as f64;

            let sample = |x: u32, y: u32| -> [f64; 4] {
                let idx = ((y as usize) * (sw as usize) + (x as usize)) * 4;
                [
                    src.pixels[idx] as f64,
                    src.pixels[idx + 1] as f64,
                    src.pixels[idx + 2] as f64,
                    src.pixels[idx + 3] as f64,
                ]
            };
            let p00 = sample(sx0, sy0);
            let p10 = sample(sx1, sy0);
            let p01 = sample(sx0, sy1);
            let p11 = sample(sx1, sy1);
            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;

            let di = ((dy as usize) * (target as usize) + (dx as usize)) * 4;
            for c in 0..4 {
                let v = (p00[c] * w00 + p10[c] * w10 + p01[c] * w01 + p11[c] * w11) * mask;
                out[di + c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    Some(DecodedThumb {
        width: target,
        height: target,
        pixels: out,
    })
}

/// Applies irreversible BlackBox / mosaic Pixelate redactions onto a copy of `src`
/// and writes the censored result to `dst_png` via Windows WIC (0 KB RAM retained after return).
pub fn apply_redactions_to_png(
    src: &Path,
    rects: &[CensorRect],
    dst_png: &Path,
) -> Result<(), String> {
    let mut decoded = decode_thumbnail(src, 4096, 4096)
        .ok_or_else(|| "Gagal membaca gambar untuk disensor.".to_owned())?;
    let w = decoded.width as usize;
    let h = decoded.height as usize;
    if w == 0 || h == 0 {
        return Err("Dimensi gambar tidak valid.".into());
    }

    let block = ((w.min(h)) / 42).clamp(10, 28);
    for r in rects {
        let fx0 = r.x0.min(r.x1).clamp(0.0, 1.0);
        let fy0 = r.y0.min(r.y1).clamp(0.0, 1.0);
        let fx1 = r.x0.max(r.x1).clamp(0.0, 1.0);
        let fy1 = r.y0.max(r.y1).clamp(0.0, 1.0);
        let x0 = ((fx0 * w as f32).floor() as usize).min(w);
        let y0 = ((fy0 * h as f32).floor() as usize).min(h);
        let x1 = ((fx1 * w as f32).ceil() as usize).min(w);
        let y1 = ((fy1 * h as f32).ceil() as usize).min(h);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        match r.kind {
            CensorKind::BlackBox => {
                for y in y0..y1 {
                    let row_off = y * w * 4;
                    for x in x0..x1 {
                        let i = row_off + x * 4;
                        decoded.pixels[i] = 16;
                        decoded.pixels[i + 1] = 12;
                        decoded.pixels[i + 2] = 10;
                        decoded.pixels[i + 3] = 255;
                    }
                }
            }
            CensorKind::Pixelate => {
                let mut by = y0;
                while by < y1 {
                    let by_end = (by + block).min(y1);
                    let mut bx = x0;
                    while bx < x1 {
                        let bx_end = (bx + block).min(x1);
                        let mut sum_b = 0u64;
                        let mut sum_g = 0u64;
                        let mut sum_r = 0u64;
                        let mut cnt = 0u64;
                        for y in by..by_end {
                            let row_off = y * w * 4;
                            for x in bx..bx_end {
                                let i = row_off + x * 4;
                                sum_b += u64::from(decoded.pixels[i]);
                                sum_g += u64::from(decoded.pixels[i + 1]);
                                sum_r += u64::from(decoded.pixels[i + 2]);
                                cnt += 1;
                            }
                        }
                        if cnt > 0 {
                            let avg_b = (sum_b / cnt) as u8;
                            let avg_g = (sum_g / cnt) as u8;
                            let avg_r = (sum_r / cnt) as u8;
                            for y in by..by_end {
                                let row_off = y * w * 4;
                                for x in bx..bx_end {
                                    let i = row_off + x * 4;
                                    decoded.pixels[i] = avg_b;
                                    decoded.pixels[i + 1] = avg_g;
                                    decoded.pixels[i + 2] = avg_r;
                                    decoded.pixels[i + 3] = 255;
                                }
                            }
                        }
                        bx = bx_end;
                    }
                    by = by_end;
                }
            }
        }
    }

    encode_bgra_to_png(decoded.width, decoded.height, &decoded.pixels, dst_png)
}

pub fn fit_dimensions(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if src_w <= max_w && src_h <= max_h {
        return (src_w.max(1), src_h.max(1));
    }
    let scale_w = max_w as f64 / src_w as f64;
    let scale_h = max_h as f64 / src_h as f64;
    let scale = scale_w.min(scale_h);
    (
        ((src_w as f64 * scale).round() as u32).clamp(1, max_w),
        ((src_h as f64 * scale).round() as u32).clamp(1, max_h),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_dimensions_preserves_aspect_ratio_without_upscaling() {
        assert_eq!(fit_dimensions(100, 80, 240, 180), (100, 80));
        assert_eq!(fit_dimensions(1920, 1080, 240, 180), (240, 135));
        assert_eq!(fit_dimensions(1080, 1920, 240, 180), (101, 180));
    }

    #[test]
    fn wic_roundtrips_bgra_png_and_decodes_thumbnail() {
        let _com = ComGuard::init_sta();
        let dir = tempfile::tempdir().unwrap();
        let png_path = dir.path().join("clip.png");
        let (w, h) = (64u32, 32u32);
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for px in bgra.chunks_exact_mut(4) {
            px[0] = 132;
            px[1] = 168;
            px[2] = 0;
            px[3] = 255;
        }
        encode_bgra_to_png(w, h, &bgra, &png_path).unwrap();
        let decoded = decode_thumbnail(&png_path, 32, 32).unwrap();
        assert_eq!(decoded.width, 32);
        assert_eq!(decoded.height, 16);
        assert_eq!(decoded.pixels.len(), (32 * 16 * 4) as usize);

        let wp_out = dir.path().join("wallpaper.png");
        prepare_wallpaper_cache(&png_path, &wp_out).unwrap();
        assert!(wp_out.is_file());
    }

    #[test]
    fn webp_decoder_decodes_sticker_with_alpha_and_scales_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let webp_path = dir.path().join("sticker.webp");
        let (w, h) = (32u32, 32u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for (i, px) in rgba.chunks_exact_mut(4).enumerate() {
            let x = (i as u32) % w;
            if x < 16 {
                // Opaque emerald pixel
                px.copy_from_slice(&[0, 168, 132, 255]);
            } else {
                // Fully transparent pixel
                px.copy_from_slice(&[0, 0, 0, 0]);
            }
        }
        let mut out_file = std::fs::File::create(&webp_path).unwrap();
        let enc = image_webp::WebPEncoder::new(&mut out_file);
        enc.encode(&rgba, w, h, image_webp::ColorType::Rgba8).unwrap();

        let decoded = decode_thumbnail(&webp_path, 16, 16).unwrap();
        assert_eq!((decoded.width, decoded.height), (16, 16));
        // Left-most pixel is opaque emerald in BGRA order; right-most is transparent.
        assert_eq!(decoded.pixels[3], 255);
        let right_idx = (15 * 4) as usize;
        assert_eq!(decoded.pixels[right_idx + 3], 0);
    }

    #[test]
    fn circular_avatar_masks_corners_to_transparent() {
        let _com = ComGuard::init_sta();
        let dir = tempfile::tempdir().unwrap();
        let png_path = dir.path().join("avatar.png");
        let (w, h) = (48u32, 48u32);
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for px in bgra.chunks_exact_mut(4) {
            px.copy_from_slice(&[200, 140, 40, 255]);
        }
        encode_bgra_to_png(w, h, &bgra, &png_path).unwrap();
        let circle = decode_circular_avatar(&png_path, 36).unwrap();
        assert_eq!((circle.width, circle.height), (36, 36));
        // Top-left corner (0,0) must be fully transparent; center (18,18) must be opaque.
        assert_eq!(circle.pixels[3], 0);
        let center_idx = ((18 * 36 + 18) * 4) as usize;
        assert_eq!(circle.pixels[center_idx + 3], 255);
    }

    #[test]
    fn apply_redactions_destroys_pixels_for_blackbox_and_pixelate() {
        let _com = ComGuard::init_sta();
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("orig.png");
        let dst = dir.path().join("redacted.png");
        let (w, h) = (64u32, 64u32);
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                // Alternating bright white / bright green stripes
                if (x + y) % 2 == 0 {
                    bgra[i..i + 4].copy_from_slice(&[250, 250, 250, 255]);
                } else {
                    bgra[i..i + 4].copy_from_slice(&[50, 220, 40, 255]);
                }
            }
        }
        encode_bgra_to_png(w, h, &bgra, &src).unwrap();

        let rects = [
            CensorRect {
                x0: 0.0,
                y0: 0.0,
                x1: 0.5,
                y1: 0.5,
                kind: CensorKind::BlackBox,
            },
            CensorRect {
                x0: 0.5,
                y0: 0.5,
                x1: 1.0,
                y1: 1.0,
                kind: CensorKind::Pixelate,
            },
        ];
        apply_redactions_to_png(&src, &rects, &dst).unwrap();
        let out = decode_thumbnail(&dst, 64, 64).unwrap();

        // Top-left quadrant must be solid dark black
        let tl = ((8 * 64 + 8) * 4) as usize;
        assert!(out.pixels[tl] < 24 && out.pixels[tl + 1] < 24 && out.pixels[tl + 2] < 24);

        // Bottom-right mosaic block must have uniform averaged pixels across adjacent coordinates
        let p1 = ((40 * 64 + 40) * 4) as usize;
        let p2 = ((40 * 64 + 41) * 4) as usize;
        assert_eq!(out.pixels[p1..p1 + 3], out.pixels[p2..p2 + 3]);
    }
}
