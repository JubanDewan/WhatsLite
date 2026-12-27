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

/// Decodes an image file lazily with WIC, scaling down to fit inside `max_w x max_h`
/// while preserving aspect ratio. Returns premultiplied BGRA pixels ready for Direct2D.
pub fn decode_thumbnail(path: &Path, max_w: u32, max_h: u32) -> Option<DecodedThumb> {
    if !path.is_file() || max_w == 0 || max_h == 0 {
        return None;
    }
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

/// Resizes an arbitrary user wallpaper image (JPG/PNG/WebP/BMP) down to at most `1280x800`
/// and saves a fast-loading PNG cache so startup & RAM stay ultra-lightweight (~2-4 MB max).
pub fn prepare_wallpaper_cache(src: &Path, dst_png: &Path) -> Result<(), String> {
    let decoded = decode_thumbnail(src, 1280, 800)
        .ok_or_else(|| "Gagal membaca file gambar wallpaper (format tidak didukung).".to_owned())?;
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
}
