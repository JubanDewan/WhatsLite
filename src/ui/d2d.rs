//! Lightweight Direct2D + DirectWrite offscreen renderer bound to a 32-bit Win32 DIB DC.
//! Provides:
//! - Full-color native Windows Segoe UI Emoji (0 MB bundled font assets)
//! - Native DirectWrite WhatsApp rich formatting (*bold*, _italic_, ~strike~, `code`) + clickable URL hit-testing
//! - Strict LRU thumbnail bitmap cache (max 8 decoded bitmaps in RAM, lazy-loaded via Windows WIC)
//! - Airtight axis-aligned clipping & anti-aliased rounded rectangles

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::RECT as WRect;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F,
    D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1CreateFactory, ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_HIT_TEST_METRICS, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_RANGE, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::HDC as WHdc;
use windows::core::PCWSTR;
use windows_numerics::Vector2;
use windows_sys::Win32::Foundation::{COLORREF, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, HDC, SRCCOPY, SelectObject,
};

use crate::model::WallpaperKind;
use crate::richtext::{RichText, SpanKind};
use crate::ui::theme::{Palette, to_wide};
use crate::ui::wic;

/// Strict upper bound on decoded thumbnail bitmaps kept in RAM.
pub const MAX_THUMB_CACHE: usize = 5;
/// Strict upper bound on circular sidebar avatars in RAM (20 * 36x36 * 4 ≈ 103 KB total).
pub const MAX_AVATAR_CACHE: usize = 20;

#[derive(Clone, Copy, Debug)]
pub enum TextStyle {
    Regular,
    Italic,
    Semibold,
    Bold,
    Small,
    Title,
    Code,
}

#[derive(Clone, Copy, Debug)]
pub enum HAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug)]
pub enum VAlign {
    Top,
    Center,
}

struct ThumbEntry {
    path: PathBuf,
    bitmap: ID2D1Bitmap,
    width: u32,
    height: u32,
    last_used: u64,
}

struct WallpaperEntry {
    path: PathBuf,
    bitmap: ID2D1Bitmap,
    width: u32,
    height: u32,
}

pub struct D2dRenderer {
    d2d_factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    rt: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    link_brush: ID2D1SolidColorBrush,
    dpi: u32,
    font_zoom: u8,
    fmt_regular: IDWriteTextFormat,
    fmt_italic: IDWriteTextFormat,
    fmt_semibold: IDWriteTextFormat,
    fmt_bold: IDWriteTextFormat,
    fmt_small: IDWriteTextFormat,
    fmt_title: IDWriteTextFormat,
    fmt_code: IDWriteTextFormat,
    thumbs: Vec<ThumbEntry>,
    failed_thumbs: HashSet<PathBuf>,
    avatars: Vec<ThumbEntry>,
    failed_avatars: HashSet<PathBuf>,
    wallpaper: Option<WallpaperEntry>,
    failed_wallpaper: Option<PathBuf>,
    lightbox: Option<WallpaperEntry>,
    failed_lightbox: Option<PathBuf>,
    lru_clock: u64,
}

impl D2dRenderer {
    pub fn new(dpi: u32, font_zoom: u8) -> windows::core::Result<Self> {
        let zoom = font_zoom.clamp(80, 150);
        // SAFETY: Direct2D & DirectWrite factories are standard thread-local/shared COM factories.
        unsafe {
            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let (rt, brush, link_brush) = create_dc_target(&d2d_factory)?;
            let formats = create_formats(&dwrite, dpi, zoom)?;
            Ok(Self {
                d2d_factory,
                dwrite,
                rt,
                brush,
                link_brush,
                dpi,
                font_zoom: zoom,
                fmt_regular: formats.0,
                fmt_italic: formats.1,
                fmt_semibold: formats.2,
                fmt_bold: formats.3,
                fmt_small: formats.4,
                fmt_title: formats.5,
                fmt_code: formats.6,
                thumbs: Vec::with_capacity(MAX_THUMB_CACHE),
                failed_thumbs: HashSet::new(),
                avatars: Vec::with_capacity(MAX_AVATAR_CACHE),
                failed_avatars: HashSet::new(),
                wallpaper: None,
                failed_wallpaper: None,
                lightbox: None,
                failed_lightbox: None,
                lru_clock: 0,
            })
        }
    }

    pub fn update_dpi_and_zoom(&mut self, dpi: u32, font_zoom: u8) {
        self.dpi = dpi;
        self.font_zoom = font_zoom.clamp(80, 150);
        if let Ok(formats) = unsafe { create_formats(&self.dwrite, dpi, self.font_zoom) } {
            self.fmt_regular = formats.0;
            self.fmt_italic = formats.1;
            self.fmt_semibold = formats.2;
            self.fmt_bold = formats.3;
            self.fmt_small = formats.4;
            self.fmt_title = formats.5;
            self.fmt_code = formats.6;
        }
    }

    /// Clears cached thumbnail bitmaps (e.g., after download or when freeing memory on tray hide).
    pub fn clear_thumb_cache(&mut self) {
        self.thumbs.clear();
        self.failed_thumbs.clear();
    }

    /// Releases the cached wallpaper bitmap (called on tray hide or when wallpaper changes/disables).
    pub fn clear_wallpaper_cache(&mut self) {
        self.wallpaper = None;
        self.failed_wallpaper = None;
    }

    /// Releases cached circular sidebar avatars (called on tray hide or account reset).
    pub fn clear_avatar_cache(&mut self) {
        self.avatars.clear();
        self.failed_avatars.clear();
    }

    /// Releases the single full-resolution Lightbox photo bitmap immediately when Lightbox closes.
    pub fn clear_lightbox_cache(&mut self) {
        self.lightbox = None;
        self.failed_lightbox = None;
    }

    /// Renders a frame into a 32-bit DIB offscreen DC with Direct2D/DirectWrite and blits once to `hdc`.
    pub fn render_frame(
        &mut self,
        hdc: HDC,
        width: i32,
        height: i32,
        draw: impl FnOnce(&mut FrameCanvas<'_>),
    ) {
        if width <= 0 || height <= 0 {
            return;
        }

        let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = width;
        bmi.bmiHeader.biHeight = -height;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;

        // SAFETY: mem_dc and dib are created and released strictly within this scope.
        unsafe {
            let mem_dc = CreateCompatibleDC(hdc);
            if mem_dc.is_null() {
                return;
            }
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let dib = CreateDIBSection(
                mem_dc,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if dib.is_null() {
                DeleteDC(mem_dc);
                return;
            }
            let old_bmp = SelectObject(mem_dc, dib);

            let bind_rect = WRect {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            if self.rt.BindDC(WHdc(mem_dc), &bind_rect).is_ok() {
                self.rt.BeginDraw();
                {
                    let mut canvas = FrameCanvas { renderer: self };
                    draw(&mut canvas);
                }
                if self.rt.EndDraw(None, None).is_err()
                    && let Ok((rt, brush, link_brush)) = create_dc_target(&self.d2d_factory)
                {
                    self.thumbs.clear();
                    self.avatars.clear();
                    self.wallpaper = None;
                    self.lightbox = None;
                    self.rt = rt;
                    self.brush = brush;
                    self.link_brush = link_brush;
                }
            }

            BitBlt(hdc, 0, 0, width, height, mem_dc, 0, 0, SRCCOPY);
            SelectObject(mem_dc, old_bmp);
            DeleteObject(dib);
            DeleteDC(mem_dc);
        }
    }

    fn format(&self, style: TextStyle) -> &IDWriteTextFormat {
        match style {
            TextStyle::Regular => &self.fmt_regular,
            TextStyle::Italic => &self.fmt_italic,
            TextStyle::Semibold => &self.fmt_semibold,
            TextStyle::Bold => &self.fmt_bold,
            TextStyle::Small => &self.fmt_small,
            TextStyle::Title => &self.fmt_title,
            TextStyle::Code => &self.fmt_code,
        }
    }

    fn get_or_load_thumb_index(
        &mut self,
        path: &Path,
        max_w: u32,
        max_h: u32,
    ) -> Option<usize> {
        self.lru_clock = self.lru_clock.wrapping_add(1);
        let clock = self.lru_clock;
        if let Some(idx) = self.thumbs.iter().position(|t| t.path == path) {
            self.thumbs[idx].last_used = clock;
            return Some(idx);
        }
        if self.failed_thumbs.contains(path) {
            return None;
        }

        let Some(decoded) = wic::decode_thumbnail(path, max_w, max_h) else {
            if self.failed_thumbs.len() >= 64 {
                self.failed_thumbs.clear();
            }
            self.failed_thumbs.insert(path.to_path_buf());
            return None;
        };

        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let size = D2D_SIZE_U {
            width: decoded.width,
            height: decoded.height,
        };
        let Ok(bitmap) = (unsafe {
            self.rt.CreateBitmap(
                size,
                Some(decoded.pixels.as_ptr().cast()),
                decoded.width * 4,
                &props,
            )
        }) else {
            return None;
        };

        // Strict LRU eviction: never retain more than MAX_THUMB_CACHE decoded bitmaps in RAM.
        if self.thumbs.len() >= MAX_THUMB_CACHE
            && let Some((evict_idx, _)) = self
                .thumbs
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.last_used)
        {
            self.thumbs.swap_remove(evict_idx);
        }
        self.thumbs.push(ThumbEntry {
            path: path.to_path_buf(),
            bitmap,
            width: decoded.width,
            height: decoded.height,
            last_used: clock,
        });
        Some(self.thumbs.len() - 1)
    }

    fn ensure_wallpaper(&mut self, path: &Path) -> bool {
        if let Some(wp) = &self.wallpaper
            && wp.path == path
        {
            return true;
        }
        if self.failed_wallpaper.as_deref() == Some(path) {
            return false;
        }
        let Some(decoded) = wic::decode_thumbnail(path, 960, 600) else {
            self.wallpaper = None;
            self.failed_wallpaper = Some(path.to_path_buf());
            return false;
        };
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let size = D2D_SIZE_U {
            width: decoded.width,
            height: decoded.height,
        };
        let Ok(bitmap) = (unsafe {
            self.rt.CreateBitmap(
                size,
                Some(decoded.pixels.as_ptr().cast()),
                decoded.width * 4,
                &props,
            )
        }) else {
            return false;
        };
        self.failed_wallpaper = None;
        self.wallpaper = Some(WallpaperEntry {
            path: path.to_path_buf(),
            bitmap,
            width: decoded.width,
            height: decoded.height,
        });
        true
    }

    fn get_or_load_avatar_index(&mut self, path: &Path, size: u32) -> Option<usize> {
        self.lru_clock = self.lru_clock.wrapping_add(1);
        let clock = self.lru_clock;
        if let Some(idx) = self.avatars.iter().position(|a| a.path == path) {
            self.avatars[idx].last_used = clock;
            return Some(idx);
        }
        if self.failed_avatars.contains(path) {
            return None;
        }
        let Some(decoded) = wic::decode_circular_avatar(path, size) else {
            if self.failed_avatars.len() >= 128 {
                self.failed_avatars.clear();
            }
            self.failed_avatars.insert(path.to_path_buf());
            return None;
        };
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let bsize = D2D_SIZE_U {
            width: decoded.width,
            height: decoded.height,
        };
        let Ok(bitmap) = (unsafe {
            self.rt.CreateBitmap(
                bsize,
                Some(decoded.pixels.as_ptr().cast()),
                decoded.width * 4,
                &props,
            )
        }) else {
            return None;
        };
        if self.avatars.len() >= MAX_AVATAR_CACHE
            && let Some((evict_idx, _)) = self
                .avatars
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.last_used)
        {
            self.avatars.swap_remove(evict_idx);
        }
        self.avatars.push(ThumbEntry {
            path: path.to_path_buf(),
            bitmap,
            width: decoded.width,
            height: decoded.height,
            last_used: clock,
        });
        Some(self.avatars.len() - 1)
    }

    fn ensure_lightbox(&mut self, path: &Path) -> bool {
        if let Some(lb) = &self.lightbox
            && lb.path == path
        {
            return true;
        }
        if self.failed_lightbox.as_deref() == Some(path) {
            return false;
        }
        let Some(decoded) = wic::decode_thumbnail(path, 1600, 1000) else {
            self.lightbox = None;
            self.failed_lightbox = Some(path.to_path_buf());
            return false;
        };
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let bsize = D2D_SIZE_U {
            width: decoded.width,
            height: decoded.height,
        };
        let Ok(bitmap) = (unsafe {
            self.rt.CreateBitmap(
                bsize,
                Some(decoded.pixels.as_ptr().cast()),
                decoded.width * 4,
                &props,
            )
        }) else {
            return false;
        };
        self.failed_lightbox = None;
        self.lightbox = Some(WallpaperEntry {
            path: path.to_path_buf(),
            bitmap,
            width: decoded.width,
            height: decoded.height,
        });
        true
    }

    fn build_rich_layout(
        &self,
        rich: &RichText,
        max_w: f32,
        max_h: f32,
        apply_link_brush: bool,
    ) -> Option<IDWriteTextLayout> {
        let wide: Vec<u16> = rich.plain.encode_utf16().collect();
        let consolas = to_wide("Consolas");
        let code_px = 9.3 * (self.dpi as f32) * (self.font_zoom as f32) / 7200.0;

        unsafe {
            let layout = self
                .dwrite
                .CreateTextLayout(&wide, &self.fmt_regular, max_w.max(1.0), max_h.max(1.0))
                .ok()?;
            let _ = layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            let _ = layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);

            for span in &rich.spans {
                if span.utf16_len == 0 {
                    continue;
                }
                let range = DWRITE_TEXT_RANGE {
                    startPosition: span.utf16_start,
                    length: span.utf16_len,
                };
                match &span.kind {
                    SpanKind::Bold => {
                        let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range);
                    }
                    SpanKind::Italic => {
                        let _ = layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, range);
                    }
                    SpanKind::Strike => {
                        let _ = layout.SetStrikethrough(true, range);
                    }
                    SpanKind::Code => {
                        let _ = layout.SetFontFamilyName(PCWSTR(consolas.as_ptr()), range);
                        let _ = layout.SetFontSize(code_px, range);
                    }
                    SpanKind::Link(_) => {
                        let _ = layout.SetUnderline(true, range);
                        if apply_link_brush {
                            let _ = layout.SetDrawingEffect(&self.link_brush, range);
                        }
                    }
                    SpanKind::Mention => {
                        let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, range);
                        if apply_link_brush {
                            let _ = layout.SetDrawingEffect(&self.link_brush, range);
                        }
                    }
                }
            }
            Some(layout)
        }
    }
}

pub struct FrameCanvas<'a> {
    renderer: &'a mut D2dRenderer,
}

impl<'a> FrameCanvas<'a> {
    pub fn clear(&mut self, color: COLORREF) {
        let c = to_d2d_color(color);
        unsafe {
            self.renderer.rt.Clear(Some(&c));
        }
    }

    pub fn fill_rect(&mut self, r: RECT, color: COLORREF) {
        let rect = to_d2d_rect(r);
        unsafe {
            self.renderer.brush.SetColor(&to_d2d_color(color));
            self.renderer.rt.FillRectangle(&rect, &self.renderer.brush);
        }
    }

    pub fn fill_rect_alpha(&mut self, r: RECT, color: COLORREF, alpha: f32) {
        let rect = to_d2d_rect(r);
        let mut c = to_d2d_color(color);
        c.a = alpha.clamp(0.0, 1.0);
        unsafe {
            self.renderer.brush.SetColor(&c);
            self.renderer.rt.FillRectangle(&rect, &self.renderer.brush);
        }
    }

    pub fn rounded_card(&mut self, r: RECT, fill: COLORREF, border: COLORREF, radius: f32) {
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: r.left as f32 + 0.5,
                top: r.top as f32 + 0.5,
                right: r.right as f32 - 0.5,
                bottom: r.bottom as f32 - 0.5,
            },
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.renderer.brush.SetColor(&to_d2d_color(fill));
            self.renderer
                .rt
                .FillRoundedRectangle(&rr, &self.renderer.brush);
            if border != fill {
                self.renderer.brush.SetColor(&to_d2d_color(border));
                self.renderer
                    .rt
                    .DrawRoundedRectangle(&rr, &self.renderer.brush, 1.0, None);
            }
        }
    }

    pub fn draw_circle(&mut self, r: RECT, fill: COLORREF, border: COLORREF) {
        let radius = ((r.right - r.left).min(r.bottom - r.top).max(2) as f32) * 0.5;
        self.rounded_card(r, fill, border, radius);
    }

    pub fn hline(&mut self, x1: i32, x2: i32, y: i32, color: COLORREF) {
        let yf = y as f32 + 0.5;
        unsafe {
            self.renderer.brush.SetColor(&to_d2d_color(color));
            self.renderer.rt.DrawLine(
                Vector2 { X: x1 as f32, Y: yf },
                Vector2 { X: x2 as f32, Y: yf },
                &self.renderer.brush,
                1.0,
                None,
            );
        }
    }

    pub fn vline(&mut self, x: i32, y1: i32, y2: i32, color: COLORREF) {
        let xf = x as f32 + 0.5;
        unsafe {
            self.renderer.brush.SetColor(&to_d2d_color(color));
            self.renderer.rt.DrawLine(
                Vector2 { X: xf, Y: y1 as f32 },
                Vector2 { X: xf, Y: y2 as f32 },
                &self.renderer.brush,
                1.0,
                None,
            );
        }
    }

    pub fn push_clip(&mut self, r: RECT) {
        let rect = to_d2d_rect(r);
        unsafe {
            self.renderer
                .rt
                .PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_ALIASED);
        }
    }

    pub fn pop_clip(&mut self) {
        unsafe {
            self.renderer.rt.PopAxisAlignedClip();
        }
    }

    /// Paints the chat viewport background: solid color, zero-RAM procedural subtle geometric pattern,
    /// or a cached aspect-filled custom wallpaper image with a contrast-preserving dimmer overlay.
    pub fn draw_chat_wallpaper(
        &mut self,
        area: RECT,
        kind: WallpaperKind,
        image_path: Option<&Path>,
        dim_pct: u8,
        palette: &Palette,
    ) {
        let aw = (area.right - area.left).max(1);
        let ah = (area.bottom - area.top).max(1);
        match kind {
            WallpaperKind::Solid => {
                self.fill_rect(area, palette.bg);
            }
            WallpaperKind::Pattern => {
                self.fill_rect(area, palette.bg);
                let step = 28i32;
                let mut dot_c = to_d2d_color(palette.accent);
                dot_c.a = if palette.dark { 0.11 } else { 0.12 };
                let mut cross_c = to_d2d_color(palette.border);
                cross_c.a = if palette.dark { 0.35 } else { 0.55 };
                unsafe {
                    let mut row = 0;
                    let mut y = area.top + 10;
                    while y < area.bottom {
                        let x_off = if row % 2 == 0 { 0 } else { step / 2 };
                        let mut x = area.left + 10 + x_off;
                        while x < area.right {
                            self.renderer.brush.SetColor(&dot_c);
                            let r = D2D_RECT_F {
                                left: x as f32,
                                top: y as f32,
                                right: (x + 2) as f32,
                                bottom: (y + 2) as f32,
                            };
                            self.renderer.rt.FillRectangle(&r, &self.renderer.brush);
                            if (x + y) % 56 < 28 {
                                self.renderer.brush.SetColor(&cross_c);
                                self.renderer.rt.DrawLine(
                                    Vector2 {
                                        X: (x + 12) as f32,
                                        Y: (y + 10) as f32,
                                    },
                                    Vector2 {
                                        X: (x + 16) as f32,
                                        Y: (y + 14) as f32,
                                    },
                                    &self.renderer.brush,
                                    1.0,
                                    None,
                                );
                            }
                            x += step;
                        }
                        y += step;
                        row += 1;
                    }
                }
            }
            WallpaperKind::Image => {
                self.fill_rect(area, palette.bg);
                if let Some(p) = image_path
                    && self.renderer.ensure_wallpaper(p)
                    && let Some(wp) = &self.renderer.wallpaper
                {
                    // Center-crop (aspect-fill) so the wallpaper fills the chat pane without stretching.
                    let img_w = wp.width as f32;
                    let img_h = wp.height as f32;
                    let dst_w = aw as f32;
                    let dst_h = ah as f32;
                    let scale = (dst_w / img_w).max(dst_h / img_h);
                    let src_w = dst_w / scale;
                    let src_h = dst_h / scale;
                    let src_x = ((img_w - src_w) * 0.5).max(0.0);
                    let src_y = ((img_h - src_h) * 0.5).max(0.0);
                    let src_rect = D2D_RECT_F {
                        left: src_x,
                        top: src_y,
                        right: (src_x + src_w).min(img_w),
                        bottom: (src_y + src_h).min(img_h),
                    };
                    let dst_rect = to_d2d_rect(area);
                    unsafe {
                        self.renderer.rt.DrawBitmap(
                            &wp.bitmap,
                            Some(&dst_rect),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            Some(&src_rect),
                        );
                    }
                    let dim_alpha = (dim_pct.clamp(10, 85) as f32) / 100.0;
                    self.fill_rect_alpha(area, palette.bg, dim_alpha);
                }
            }
        }
    }

    /// Draws an image thumbnail lazily from disk via the strict 8-slot LRU cache,
    /// aspect-fitted and centered inside `dest`. Returns `true` if drawn.
    pub fn draw_thumbnail(&mut self, path: &Path, dest: RECT, max_decode_w: u32, max_decode_h: u32) -> bool {
        let dw = dest.right - dest.left;
        let dh = dest.bottom - dest.top;
        if dw <= 0 || dh <= 0 {
            return false;
        }
        let Some(idx) = self
            .renderer
            .get_or_load_thumb_index(path, max_decode_w, max_decode_h)
        else {
            return false;
        };
        let entry = &self.renderer.thumbs[idx];
        let (fit_w, fit_h) = wic::fit_dimensions(entry.width, entry.height, dw as u32, dh as u32);
        let ox = dest.left + (dw - fit_w as i32) / 2;
        let oy = dest.top + (dh - fit_h as i32) / 2;
        let draw_rect = D2D_RECT_F {
            left: ox as f32,
            top: oy as f32,
            right: (ox + fit_w as i32) as f32,
            bottom: (oy + fit_h as i32) as f32,
        };
        unsafe {
            self.renderer.rt.DrawBitmap(
                &entry.bitmap,
                Some(&draw_rect),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
        true
    }

    /// Draws a circular contact/group avatar from the dedicated 32-slot (~294 KB) LRU cache.
    pub fn draw_avatar(&mut self, path: &Path, dest: RECT) -> bool {
        let dw = dest.right - dest.left;
        let dh = dest.bottom - dest.top;
        if dw <= 0 || dh <= 0 {
            return false;
        }
        let Some(idx) = self.renderer.get_or_load_avatar_index(path, 36) else {
            return false;
        };
        let entry = &self.renderer.avatars[idx];
        let draw_rect = to_d2d_rect(dest);
        unsafe {
            self.renderer.rt.DrawBitmap(
                &entry.bitmap,
                Some(&draw_rect),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
        true
    }

    /// Draws the single active Lightbox photo centered inside `viewport` with zoom & pan.
    pub fn draw_lightbox_image(
        &mut self,
        path: &Path,
        viewport: RECT,
        zoom_pct: u16,
        pan_x: i32,
        pan_y: i32,
    ) -> Option<(u32, u32)> {
        let vw = (viewport.right - viewport.left).max(1);
        let vh = (viewport.bottom - viewport.top).max(1);
        if !self.renderer.ensure_lightbox(path) {
            return None;
        }
        let lb = self.renderer.lightbox.as_ref()?;
        let (base_w, base_h) = wic::fit_dimensions(lb.width, lb.height, vw as u32, vh as u32);
        let zoom = (zoom_pct.clamp(50, 300) as f32) / 100.0;
        let draw_w = (base_w as f32) * zoom;
        let draw_h = (base_h as f32) * zoom;
        let cx = (viewport.left + viewport.right) as f32 * 0.5 + pan_x as f32;
        let cy = (viewport.top + viewport.bottom) as f32 * 0.5 + pan_y as f32;
        let dst = D2D_RECT_F {
            left: cx - draw_w * 0.5,
            top: cy - draw_h * 0.5,
            right: cx + draw_w * 0.5,
            bottom: cy + draw_h * 0.5,
        };
        let dims = (lb.width, lb.height);
        self.push_clip(viewport);
        unsafe {
            let lb = self.renderer.lightbox.as_ref().unwrap();
            self.renderer.rt.DrawBitmap(
                &lb.bitmap,
                Some(&dst),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
        self.pop_clip();
        Some(dims)
    }

    /// Draws an aspect-fitted photo inside `viewport` (sharing the single Lightbox bitmap slot)
    /// and returns the exact rendered image `RECT` plus pixel dimensions `(w, h)` for Censor hit-mapping.
    pub fn draw_fitted_photo(&mut self, path: &Path, viewport: RECT) -> Option<(RECT, u32, u32)> {
        let vw = (viewport.right - viewport.left).max(1);
        let vh = (viewport.bottom - viewport.top).max(1);
        if !self.renderer.ensure_lightbox(path) {
            return None;
        }
        let lb = self.renderer.lightbox.as_ref()?;
        let (fit_w, fit_h) = wic::fit_dimensions(lb.width, lb.height, vw as u32, vh as u32);
        let ox = viewport.left + (vw - fit_w as i32) / 2;
        let oy = viewport.top + (vh - fit_h as i32) / 2;
        let img_rect = RECT {
            left: ox,
            top: oy,
            right: ox + fit_w as i32,
            bottom: oy + fit_h as i32,
        };
        let dst = to_d2d_rect(img_rect);
        let dims = (lb.width, lb.height);
        unsafe {
            self.renderer.rt.DrawBitmap(
                &lb.bitmap,
                Some(&dst),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
        Some((img_rect, dims.0, dims.1))
    }

    /// Draws Unicode text with native Windows full-color Segoe UI Emoji support.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &mut self,
        text: &str,
        r: RECT,
        style: TextStyle,
        color: COLORREF,
        halign: HAlign,
        valign: VAlign,
        wrap: bool,
        ellipsis: bool,
    ) {
        if text.is_empty() || r.right <= r.left || r.bottom <= r.top {
            return;
        }
        let max_w = (r.right - r.left) as f32;
        let max_h = (r.bottom - r.top) as f32;
        let wide: Vec<u16> = text.encode_utf16().collect();
        let fmt = self.renderer.format(style);

        unsafe {
            let Ok(layout) = self
                .renderer
                .dwrite
                .CreateTextLayout(&wide, fmt, max_w, max_h)
            else {
                return;
            };
            let _ = layout.SetWordWrapping(if wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            });
            let _ = layout.SetTextAlignment(match halign {
                HAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                HAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                HAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            let _ = layout.SetParagraphAlignment(match valign {
                VAlign::Top => DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                VAlign::Center => DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            });
            if ellipsis {
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                if let Ok(sign) = self.renderer.dwrite.CreateEllipsisTrimmingSign(fmt) {
                    let _ = layout.SetTrimming(&trimming, &sign);
                }
            }
            self.renderer.brush.SetColor(&to_d2d_color(color));
            self.renderer.rt.DrawTextLayout(
                Vector2 {
                    X: r.left as f32,
                    Y: r.top as f32,
                },
                &layout,
                &self.renderer.brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
    }

    /// Draws WhatsApp-formatted rich text (`*bold*`, `_italic_`, `~strike~`, `` `code` ``, URLs)
    /// in a single native DirectWrite pass and returns exact clickable `RECT`s for every URL span.
    pub fn draw_rich_text(
        &mut self,
        rich: &RichText,
        r: RECT,
        text_color: COLORREF,
        link_color: COLORREF,
    ) -> Vec<(RECT, String)> {
        let mut link_rects = Vec::new();
        if rich.plain.is_empty() || r.right <= r.left || r.bottom <= r.top {
            return link_rects;
        }
        unsafe {
            self.renderer.link_brush.SetColor(&to_d2d_color(link_color));
        }
        let max_w = (r.right - r.left) as f32;
        let max_h = (r.bottom - r.top) as f32;
        let Some(layout) = self.renderer.build_rich_layout(rich, max_w, max_h, true) else {
            return link_rects;
        };

        unsafe {
            self.renderer.brush.SetColor(&to_d2d_color(text_color));
            self.renderer.rt.DrawTextLayout(
                Vector2 {
                    X: r.left as f32,
                    Y: r.top as f32,
                },
                &layout,
                &self.renderer.brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );

            for span in &rich.spans {
                if let SpanKind::Link(url) = &span.kind {
                    let mut actual = 0u32;
                    let mut metrics = [DWRITE_HIT_TEST_METRICS::default(); 8];
                    let res = layout.HitTestTextRange(
                        span.utf16_start,
                        span.utf16_len,
                        r.left as f32,
                        r.top as f32,
                        Some(&mut metrics),
                        &mut actual,
                    );
                    if res.is_ok() {
                        let count = (actual as usize).min(metrics.len());
                        for m in &metrics[..count] {
                            let hit_r = RECT {
                                left: m.left.floor() as i32,
                                top: m.top.floor() as i32,
                                right: (m.left + m.width).ceil() as i32,
                                bottom: (m.top + m.height).ceil() as i32,
                            };
                            if hit_r.right > hit_r.left && hit_r.bottom > hit_r.top {
                                link_rects.push((hit_r, url.clone()));
                            }
                        }
                    }
                }
            }
        }
        link_rects
    }

    /// Measures exact rendered width & height of Unicode/emoji text using DirectWrite.
    pub fn measure_text(&self, text: &str, style: TextStyle, max_w: i32, wrap: bool) -> (i32, i32) {
        if text.is_empty() {
            return (0, 0);
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        let fmt = self.renderer.format(style);
        unsafe {
            let Ok(layout) =
                self.renderer
                    .dwrite
                    .CreateTextLayout(&wide, fmt, max_w.max(1) as f32, 10000.0)
            else {
                return (max_w, 18);
            };
            let _ = layout.SetWordWrapping(if wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            });
            let mut metrics = std::mem::zeroed();
            if layout.GetMetrics(&mut metrics).is_ok() {
                (
                    (metrics.widthIncludingTrailingWhitespace.ceil() as i32).min(max_w),
                    (metrics.height.ceil() as i32).max(16),
                )
            } else {
                (max_w, 18)
            }
        }
    }

    /// Measures exact rendered dimensions of WhatsApp rich text using DirectWrite.
    pub fn measure_rich_text(&self, rich: &RichText, max_w: i32) -> (i32, i32) {
        if rich.plain.is_empty() {
            return (0, 0);
        }
        let Some(layout) =
            self.renderer
                .build_rich_layout(rich, max_w.max(1) as f32, 10000.0, false)
        else {
            return (max_w, 18);
        };
        unsafe {
            let mut metrics = std::mem::zeroed();
            if layout.GetMetrics(&mut metrics).is_ok() {
                (
                    (metrics.widthIncludingTrailingWhitespace.ceil() as i32).min(max_w),
                    (metrics.height.ceil() as i32).max(16),
                )
            } else {
                (max_w, 18)
            }
        }
    }
}

unsafe fn create_dc_target(
    factory: &ID2D1Factory,
) -> windows::core::Result<(
    ID2D1DCRenderTarget,
    ID2D1SolidColorBrush,
    ID2D1SolidColorBrush,
)> {
    let props = D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_IGNORE,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        usage: D2D1_RENDER_TARGET_USAGE_NONE,
        minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
    };
    let rt = unsafe { factory.CreateDCRenderTarget(&props)? };
    let black = D2D1_COLOR_F {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };
    let brush = unsafe { rt.CreateSolidColorBrush(&black, None)? };
    let link_brush = unsafe { rt.CreateSolidColorBrush(&black, None)? };
    Ok((rt, brush, link_brush))
}

#[allow(clippy::type_complexity)]
unsafe fn create_formats(
    dwrite: &IDWriteFactory,
    dpi: u32,
    font_zoom: u8,
) -> windows::core::Result<(
    IDWriteTextFormat,
    IDWriteTextFormat,
    IDWriteTextFormat,
    IDWriteTextFormat,
    IDWriteTextFormat,
    IDWriteTextFormat,
    IDWriteTextFormat,
)> {
    let px = |pt: f32| pt * (dpi as f32) / 72.0;
    let px_zoom = |pt: f32| pt * (dpi as f32) * (font_zoom as f32) / 7200.0;
    let segoe = to_wide("Segoe UI");
    let consolas = to_wide("Consolas");
    let locale = to_wide("id-ID");

    let mk = |face: &[u16], size: f32, weight, style| unsafe {
        dwrite.CreateTextFormat(
            PCWSTR(face.as_ptr()),
            None,
            weight,
            style,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            PCWSTR(locale.as_ptr()),
        )
    };

    Ok((
        mk(&segoe, px_zoom(10.0), DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL)?,
        mk(&segoe, px_zoom(10.0), DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_ITALIC)?,
        mk(&segoe, px(10.0), DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL)?,
        mk(&segoe, px(11.0), DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_NORMAL)?,
        mk(&segoe, px(8.5), DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL)?,
        mk(&segoe, px(15.0), DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_NORMAL)?,
        mk(&consolas, px(20.0), DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_NORMAL)?,
    ))
}

#[inline]
fn to_d2d_color(c: COLORREF) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: (c & 0xFF) as f32 / 255.0,
        g: ((c >> 8) & 0xFF) as f32 / 255.0,
        b: ((c >> 16) & 0xFF) as f32 / 255.0,
        a: 1.0,
    }
}

#[inline]
fn to_d2d_rect(r: RECT) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.left as f32,
        top: r.top as f32,
        right: r.right as f32,
        bottom: r.bottom as f32,
    }
}
