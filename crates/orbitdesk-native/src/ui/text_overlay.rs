//! Native Win32 GDI Chinese Font Compositor — ZERO Bundled Font Files!
//!
//! Renders crisp `"Microsoft YaHei UI"` labels and translucent glass pills directly onto
//! `tiny_skia::PixmapMut` (premultiplied RGBA) immediately before `UpdateLayeredWindow`.
//! Crisp at 100%–200%+ PerMonitorV2 DPI with zero external font assets, gamma-calibrated
//! coverage for both `ZenPaper` light theme (zero dark halo) and `DeepSpace` dark theme
//! (zero pale fringe), and strict `0 <= R,G,B <= A <= 255` premultiplied alpha preservation.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use tiny_skia::{Color, FillRule, Paint, PathBuilder, PixmapMut, Stroke, Transform};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
    GetTextExtentPoint32W, SelectObject, SetBkMode, SetTextColor, ANTIALIASED_QUALITY, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS,
    DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_NORMAL,
    FW_SEMIBOLD, HBITMAP, HDC, HFONT, HGDIOBJ, OUT_TT_PRECIS, TRANSPARENT,
};

struct SelectedGdiObj {
    hdc: HDC,
    prev: HGDIOBJ,
}

impl SelectedGdiObj {
    unsafe fn select(hdc: HDC, obj: HGDIOBJ) -> Self {
        let prev = SelectObject(hdc, obj);
        Self { hdc, prev }
    }
}

impl Drop for SelectedGdiObj {
    fn drop(&mut self) {
        if !self.hdc.is_invalid() && !self.prev.is_invalid() {
            unsafe {
                let _ = SelectObject(self.hdc, self.prev);
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PillStyle {
    pub bg_rgba: [u8; 4],
    pub border_rgba: [u8; 4],
    pub text_rgba: [u8; 4],
    pub pad_x: f32,
    pub pad_y: f32,
    pub corner_radius: f32,
    pub bold: bool,
}

impl PillStyle {
    pub fn hover_pill(is_light_theme: bool, scale: f32) -> Self {
        if is_light_theme {
            Self {
                bg_rgba: [250, 248, 242, 232],
                border_rgba: [40, 48, 62, 70],
                text_rgba: [22, 26, 36, 255],
                pad_x: 11.0 * scale,
                pad_y: 5.0 * scale,
                corner_radius: 10.0 * scale,
                bold: true,
            }
        } else {
            Self {
                bg_rgba: [10, 15, 28, 224],
                border_rgba: [155, 200, 255, 92],
                text_rgba: [242, 247, 255, 255],
                pad_x: 11.0 * scale,
                pad_y: 5.0 * scale,
                corner_radius: 10.0 * scale,
                bold: true,
            }
        }
    }

    pub fn blackhole_hud(is_light_theme: bool, scale: f32) -> Self {
        if is_light_theme {
            Self {
                bg_rgba: [255, 248, 235, 238],
                border_rgba: [215, 130, 32, 180],
                text_rgba: [45, 28, 12, 255],
                pad_x: 12.0 * scale,
                pad_y: 5.0 * scale,
                corner_radius: 11.0 * scale,
                bold: true,
            }
        } else {
            Self {
                bg_rgba: [14, 10, 24, 232],
                border_rgba: [255, 186, 92, 190],
                text_rgba: [255, 240, 210, 255],
                pad_x: 12.0 * scale,
                pad_y: 5.0 * scale,
                corner_radius: 11.0 * scale,
                bold: true,
            }
        }
    }
}

/// Reusable Win32 GDI text scratch renderer for zero-overhead crisp Chinese labels.
pub struct TextOverlayRenderer {
    hdc: HDC,
    font_cache: Option<(i32, bool, HFONT)>,
    dib_bitmap: HBITMAP,
    dib_bits: *mut u8,
    dib_w: i32,
    dib_h: i32,
}

impl TextOverlayRenderer {
    pub fn new() -> Self {
        let hdc = unsafe { CreateCompatibleDC(None) };
        Self {
            hdc,
            font_cache: None,
            dib_bitmap: HBITMAP::default(),
            dib_bits: std::ptr::null_mut(),
            dib_w: 0,
            dib_h: 0,
        }
    }

    /// Release scratch GDI bitmap and font cache during deep sleep to minimize Private Bytes.
    pub fn release_scratch_buffers(&mut self) {
        unsafe {
            if let Some((_, _, hfont)) = self.font_cache.take() {
                if !hfont.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(hfont.0));
                }
            }
            if !self.dib_bitmap.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.dib_bitmap.0));
                self.dib_bitmap = HBITMAP::default();
                self.dib_bits = std::ptr::null_mut();
                self.dib_w = 0;
                self.dib_h = 0;
            }
        }
    }

    fn ensure_font(&mut self, font_px: i32, bold: bool) -> HFONT {
        let clamped_px = font_px.clamp(10, 72);
        if let Some((cached_px, cached_bold, hfont)) = self.font_cache {
            if cached_px == clamped_px && cached_bold == bold && !hfont.is_invalid() {
                return hfont;
            }
            unsafe {
                if !hfont.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(hfont.0));
                }
            }
            self.font_cache = None;
        }

        let face: Vec<u16> = OsStr::new("Microsoft YaHei UI")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let weight = if bold { FW_SEMIBOLD.0 } else { FW_NORMAL.0 } as i32;
        let hfont = unsafe {
            CreateFontW(
                -clamped_px,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET.0 as u32,
                OUT_TT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32,
                ANTIALIASED_QUALITY.0 as u32,
                (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
                PCWSTR(face.as_ptr()),
            )
        };
        self.font_cache = Some((clamped_px, bold, hfont));
        hfont
    }

    fn ensure_dib(&mut self, width: i32, height: i32) -> bool {
        let w = width.clamp(1, 2048);
        let h = height.clamp(1, 512);
        if !self.dib_bitmap.is_invalid() && self.dib_w >= w && self.dib_h >= h {
            return true;
        }
        unsafe {
            if !self.dib_bitmap.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.dib_bitmap.0));
                self.dib_bitmap = HBITMAP::default();
                self.dib_bits = std::ptr::null_mut();
            }
            let alloc_w = w.max(self.dib_w).max(256);
            let alloc_h = h.max(self.dib_h).max(64);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: alloc_w,
                    biHeight: -alloc_h, // Top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            match CreateDIBSection(self.hdc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bmp) if !bmp.is_invalid() && !bits.is_null() => {
                    self.dib_bitmap = bmp;
                    self.dib_bits = bits as *mut u8;
                    self.dib_w = alloc_w;
                    self.dib_h = alloc_h;
                    true
                }
                _ => false,
            }
        }
    }

    /// Measure UTF-8 string width and height in physical pixels using `"Microsoft YaHei UI"`.
    pub fn measure_text(&mut self, text: &str, font_px: f32, bold: bool) -> (i32, i32) {
        if self.hdc.is_invalid() || text.is_empty() {
            return (0, 0);
        }
        let hfont = self.ensure_font(font_px.round() as i32, bold);
        let wide: Vec<u16> = OsStr::new(text).encode_wide().collect();
        unsafe {
            let _font_guard = SelectedGdiObj::select(self.hdc, HGDIOBJ(hfont.0));
            let mut sz = SIZE::default();
            let ok = GetTextExtentPoint32W(self.hdc, &wide, &mut sz).as_bool();
            if ok {
                (sz.cx.max(1), sz.cy.max(1))
            } else {
                ((text.chars().count() as i32) * (font_px as i32), font_px as i32)
            }
        }
    }

    /// Draw a translucent rounded glass pill + crisp centered Chinese text onto `pixmap`.
    /// Coordinates `(center_x, center_y)` are in physical pixels; pill is clamped inside `pixmap`.
    pub fn draw_glass_pill_label(
        &mut self,
        pixmap: &mut PixmapMut<'_>,
        text: &str,
        center_x: f32,
        center_y: f32,
        font_px: f32,
        style: PillStyle,
    ) {
        if text.is_empty() {
            return;
        }
        let (tw, th) = self.measure_text(text, font_px, style.bold);
        if tw <= 0 || th <= 0 {
            return;
        }

        let pill_w = (tw as f32 + style.pad_x * 2.0).min((pixmap.width() as f32 - 8.0).max(20.0));
        let pill_h = (th as f32 + style.pad_y * 2.0).min((pixmap.height() as f32 - 8.0).max(16.0));
        let margin = 6.0_f32;
        let max_x = (pixmap.width() as f32 - pill_w - margin).max(margin);
        let max_y = (pixmap.height() as f32 - pill_h - margin).max(margin);
        let x = (center_x - pill_w * 0.5).clamp(margin, max_x);
        let y = (center_y - pill_h * 0.5).clamp(margin, max_y);

        draw_rounded_pill_bg(
            pixmap,
            x,
            y,
            pill_w,
            pill_h,
            style.corner_radius.min(pill_h * 0.5),
            style.bg_rgba,
            style.border_rgba,
        );

        let text_pad = (style.pad_x * 0.45).min(pill_w * 0.15);
        self.draw_centered_text_in_rect(
            pixmap,
            text,
            x + text_pad,
            y,
            (pill_w - text_pad * 2.0).max(4.0),
            pill_h,
            font_px,
            style.bold,
            style.text_rgba,
        );
    }

    /// Draw crisp antialiased Chinese text centered inside `(x, y, w, h)` onto `pixmap`
    /// with gamma-calibrated alpha reconstruction and strict `0 <= R,G,B <= A <= 255` invariant.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_centered_text_in_rect(
        &mut self,
        pixmap: &mut PixmapMut<'_>,
        text: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        font_px: f32,
        bold: bool,
        text_rgba: [u8; 4],
    ) {
        if self.hdc.is_invalid() || text.is_empty() || w < 2.0 || h < 2.0 {
            return;
        }
        let bw = (w.ceil() as i32).clamp(2, 2048);
        let bh = (h.ceil() as i32).clamp(2, 512);
        if !self.ensure_dib(bw, bh) {
            return;
        }

        let hfont = self.ensure_font(font_px.round() as i32, bold);
        let mut wide: Vec<u16> = OsStr::new(text).encode_wide().collect();

        // Precompute 256-entry gamma-calibrated coverage LUT so dark text on ZenPaper light pills
        // has ZERO dark halo, and light text on DeepSpace dark pills has ZERO pale fringe!
        let text_luma = (text_rgba[0] as u32 * 77
            + text_rgba[1] as u32 * 150
            + text_rgba[2] as u32 * 29)
            >> 8;
        let gamma = if text_luma < 128 { 1.24_f32 } else { 0.94_f32 };
        let mut cov_lut = [0u8; 256];
        for (i, slot) in cov_lut.iter_mut().enumerate() {
            let norm = (i as f32) / 255.0;
            *slot = (norm.powf(gamma) * 255.0).round().clamp(0.0, 255.0) as u8;
        }

        unsafe {
            // Clear only the active region of the scratch DIB to black (0x00000000)
            let stride = (self.dib_w as usize) * 4;
            let row_bytes = (bw as usize) * 4;
            for row in 0..(bh as usize) {
                std::ptr::write_bytes(self.dib_bits.add(row * stride), 0, row_bytes);
            }

            {
                let _bmp_guard = SelectedGdiObj::select(self.hdc, HGDIOBJ(self.dib_bitmap.0));
                let _font_guard = SelectedGdiObj::select(self.hdc, HGDIOBJ(hfont.0));
                SetBkMode(self.hdc, TRANSPARENT);
                SetTextColor(self.hdc, COLORREF(0x00FF_FFFF)); // Pure white over black => exact AA mask

                let mut rc = RECT {
                    left: 0,
                    top: 0,
                    right: bw,
                    bottom: bh,
                };
                let _ = DrawTextW(
                    self.hdc,
                    &mut wide,
                    &mut rc,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
            }

            // Composite grayscale coverage mask onto tiny_skia premultiplied RGBA pixmap
            let dst_w = pixmap.width() as i32;
            let dst_h = pixmap.height() as i32;
            let dst = pixmap.data_mut();
            let dst_x0 = x.round() as i32;
            let dst_y0 = y.round() as i32;

            let tr = text_rgba[0] as u32;
            let tg = text_rgba[1] as u32;
            let tb = text_rgba[2] as u32;
            let ta = text_rgba[3] as u32;

            for sy in 0..bh {
                let dy = dst_y0 + sy;
                if dy < 0 || dy >= dst_h {
                    continue;
                }
                let src_row = self.dib_bits.add((sy as usize) * stride);
                let dst_row_offset = (dy as usize) * (dst_w as usize) * 4;

                for sx in 0..bw {
                    let dx = dst_x0 + sx;
                    if dx < 0 || dx >= dst_w {
                        continue;
                    }
                    let px = src_row.add((sx as usize) * 4);
                    let sb = *px as u32;
                    let sg = *px.add(1) as u32;
                    let sr = *px.add(2) as u32;
                    let raw_cov = ((sr * 77 + sg * 150 + sb * 29) >> 8).min(255) as usize;
                    if raw_cov == 0 {
                        continue;
                    }
                    let cov = cov_lut[raw_cov] as u32;
                    let alpha = (cov * ta + 127) / 255;
                    if alpha == 0 {
                        continue;
                    }

                    let inv = 255 - alpha;
                    let idx = dst_row_offset + (dx as usize) * 4;

                    // Premultiplied source-over onto premultiplied RGBA destination
                    let p_sr = (tr * alpha + 127) / 255;
                    let p_sg = (tg * alpha + 127) / 255;
                    let p_sb = (tb * alpha + 127) / 255;

                    let dr = dst[idx] as u32;
                    let dg = dst[idx + 1] as u32;
                    let db = dst[idx + 2] as u32;
                    let da = dst[idx + 3] as u32;

                    let out_a = (alpha + ((da * inv + 127) / 255)).min(255);
                    let out_r = (p_sr + ((dr * inv + 127) / 255)).min(out_a);
                    let out_g = (p_sg + ((dg * inv + 127) / 255)).min(out_a);
                    let out_b = (p_sb + ((db * inv + 127) / 255)).min(out_a);

                    dst[idx] = out_r as u8;
                    dst[idx + 1] = out_g as u8;
                    dst[idx + 2] = out_b as u8;
                    dst[idx + 3] = out_a as u8;
                }
            }
        }
    }

    /// Convenience helper for Black Hole drop HUD (`"释放以吸入回收站 · N 项"`).
    #[allow(dead_code)]
    pub fn draw_blackhole_drop_hud(
        &mut self,
        pixmap: &mut PixmapMut<'_>,
        drag_count: usize,
        scale: f32,
        is_light_theme: bool,
    ) {
        let label = if drag_count > 0 {
            format!("释放以吸入回收站 · {drag_count} 项")
        } else {
            "释放以吸入回收站".to_string()
        };
        let cx = pixmap.width() as f32 * 0.5;
        let cy = (pixmap.height() as f32 - 22.0 * scale).max(20.0);
        let style = PillStyle::blackhole_hud(is_light_theme, scale);
        self.draw_glass_pill_label(pixmap, &label, cx, cy, 13.0 * scale, style);
    }
}

impl Default for TextOverlayRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TextOverlayRenderer {
    fn drop(&mut self) {
        self.release_scratch_buffers();
        unsafe {
            if !self.hdc.is_invalid() {
                let _ = DeleteDC(self.hdc);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_rounded_pill_bg(
    pixmap: &mut PixmapMut<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    bg_rgba: [u8; 4],
    border_rgba: [u8; 4],
) {
    let Some(path) = build_rounded_rect_path(x, y, w, h, r) else {
        return;
    };

    let mut fill_paint = Paint::default();
    fill_paint.anti_alias = true;
    fill_paint.set_color(Color::from_rgba8(
        bg_rgba[0], bg_rgba[1], bg_rgba[2], bg_rgba[3],
    ));
    pixmap.fill_path(&path, &fill_paint, FillRule::Winding, Transform::identity(), None);

    if border_rgba[3] > 0 {
        let mut stroke_paint = Paint::default();
        stroke_paint.anti_alias = true;
        stroke_paint.set_color(Color::from_rgba8(
            border_rgba[0],
            border_rgba[1],
            border_rgba[2],
            border_rgba[3],
        ));
        let stroke = Stroke {
            width: 1.25,
            ..Default::default()
        };
        pixmap.stroke_path(&path, &stroke_paint, &stroke, Transform::identity(), None);
    }
}

fn build_rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.clamp(0.0, (w * 0.5).min(h * 0.5));
    let k = r * 0.552_284_8;
    let x1 = x + w;
    let y1 = y + h;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x1 - r, y);
    pb.cubic_to(x1 - r + k, y, x1, y + r - k, x1, y + r);
    pb.line_to(x1, y1 - r);
    pb.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    pb.line_to(x + r, y1);
    pb.cubic_to(x + r - k, y1, x, y1 - r + k, x, y1 - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}
