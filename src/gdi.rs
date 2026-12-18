//! Safe RAII wrappers (`Drop`) and 32-bit DIB drawing helpers over Win32 GDI handles.
//! Uses a top-down 32-bit BGRA `CreateDIBSection` so Windows 11 Acrylic (`DWMSBT_TRANSIENTWINDOW`)
//! composites cleanly behind GDI text and real 32-bit RGBA Shell icons in both Dark & Light modes.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{COLORREF, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawTextW, FillRect, GdiFlush, GetTextExtentPoint32W, RoundRect,
    SelectObject, SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, FF_DONTCARE, FW_BOLD,
    FW_NORMAL, FW_SEMIBOLD, HBITMAP, HBRUSH, HDC, HFONT, HPEN, OUT_DEFAULT_PRECIS, PS_NULL,
    RGBQUAD, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{DrawIconEx, DI_NORMAL, HICON};

use crate::layout::scale;
use crate::theme::Palette;

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Converts a Win32 `COLORREF` (`0x00BBGGRR`) to a 32-bit BGRA pixel (`0xAARRGGBB`).
#[inline]
fn colorref_to_bgra(c: COLORREF, alpha: u8) -> u32 {
    let r = c & 0xFF;
    let g = (c >> 8) & 0xFF;
    let b = (c >> 16) & 0xFF;
    ((alpha as u32) << 24) | (r << 16) | (g << 8) | b
}

/// Owned set of DPI-scaled GDI fonts; automatically freed on `Drop`.
pub struct Fonts {
    pub edit: HFONT,
    pub icon_search: HFONT,
    pub icon_item: HFONT,
    pub icon_clear: HFONT,
    pub name: HFONT,
    pub name_bold: HFONT,
    pub path: HFONT,
    pub footer: HFONT,
}

impl Fonts {
    pub fn create(dpi: u32) -> Self {
        let make = |face: &str, px: i32, weight: u32| -> HFONT {
            let face_w = to_wide(face);
            // SAFETY: `face_w` is null-terminated UTF-16 and lives across the call.
            unsafe {
                CreateFontW(
                    -scale(px, dpi),
                    0,
                    0,
                    0,
                    weight as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    OUT_DEFAULT_PRECIS as u32,
                    CLIP_DEFAULT_PRECIS as u32,
                    CLEARTYPE_QUALITY as u32,
                    (DEFAULT_PITCH | FF_DONTCARE) as u32,
                    face_w.as_ptr(),
                )
            }
        };
        Self {
            edit: make("Segoe UI Variable Text", 20, FW_NORMAL),
            icon_search: make("Segoe Fluent Icons", 18, FW_NORMAL),
            icon_item: make("Segoe Fluent Icons", 18, FW_NORMAL),
            icon_clear: make("Segoe Fluent Icons", 12, FW_NORMAL),
            name: make("Segoe UI Variable Text", 15, FW_NORMAL),
            name_bold: make("Segoe UI Variable Text", 15, FW_BOLD),
            path: make("Segoe UI Variable Small", 12, FW_NORMAL),
            footer: make("Segoe UI Variable Small", 12, FW_SEMIBOLD),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for f in [
            self.edit,
            self.icon_search,
            self.icon_item,
            self.icon_clear,
            self.name,
            self.name_bold,
            self.path,
            self.footer,
        ] {
            if !f.is_null() {
                unsafe { DeleteObject(f as _) };
            }
        }
    }
}

/// Owned set of theme GDI brushes/pens; automatically freed on `Drop`.
pub struct Brushes {
    pub bg: HBRUSH,
    pub divider: HBRUSH,
    pub row_selected: HBRUSH,
    pub row_hover: HBRUSH,
    pub accent: HBRUSH,
    pub scrollbar: HBRUSH,
    pub null_pen: HPEN,
}

impl Brushes {
    pub fn create(p: Palette) -> Self {
        unsafe {
            Self {
                bg: CreateSolidBrush(p.bg),
                divider: CreateSolidBrush(p.divider),
                row_selected: CreateSolidBrush(p.row_selected),
                row_hover: CreateSolidBrush(p.row_hover),
                accent: CreateSolidBrush(p.accent),
                scrollbar: CreateSolidBrush(p.scrollbar),
                null_pen: CreatePen(PS_NULL as i32, 0, 0),
            }
        }
    }
}

impl Drop for Brushes {
    fn drop(&mut self) {
        for obj in [
            self.bg as *mut core::ffi::c_void,
            self.divider as _,
            self.row_selected as _,
            self.row_hover as _,
            self.accent as _,
            self.scrollbar as _,
            self.null_pen as _,
        ] {
            if !obj.is_null() {
                unsafe { DeleteObject(obj) };
            }
        }
    }
}

/// Reusable 32-bit BGRA DIB backbuffer; freed immediately when the overlay hides.
pub struct BackBuffer {
    dc: HDC,
    bmp: HBITMAP,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Default for BackBuffer {
    fn default() -> Self {
        Self {
            dc: null_mut(),
            bmp: null_mut(),
            bits: null_mut(),
            w: 0,
            h: 0,
        }
    }
}

impl BackBuffer {
    pub fn canvas(&mut self, screen_dc: HDC, w: i32, h: i32) -> Canvas<'_> {
        // SAFETY: `screen_dc` is a valid paint DC; `CreateDIBSection` allocates `w * h` BGRA pixels
        // whose lifetime is tied to `self.bmp` (never outlives `&mut self`).
        unsafe {
            if self.dc.is_null() {
                self.dc = CreateCompatibleDC(screen_dc);
            }
            if self.bmp.is_null() || self.w != w || self.h != h {
                if !self.bmp.is_null() {
                    DeleteObject(self.bmp as _);
                    self.bmp = null_mut();
                    self.bits = null_mut();
                }
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w,
                        biHeight: -h, // top-down DIB
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB,
                        biSizeImage: 0,
                        biXPelsPerMeter: 0,
                        biYPelsPerMeter: 0,
                        biClrUsed: 0,
                        biClrImportant: 0,
                    },
                    bmiColors: [RGBQUAD {
                        rgbBlue: 0,
                        rgbGreen: 0,
                        rgbRed: 0,
                        rgbReserved: 0,
                    }],
                };
                let mut raw_bits: *mut core::ffi::c_void = null_mut();
                self.bmp = CreateDIBSection(
                    self.dc,
                    &bmi,
                    DIB_RGB_COLORS,
                    &mut raw_bits,
                    null_mut(),
                    0,
                );
                self.bits = raw_bits as *mut u32;
                SelectObject(self.dc, self.bmp as _);
                self.w = w;
                self.h = h;
            }
            SetBkMode(self.dc, TRANSPARENT as i32);
        }
        Canvas {
            dc: self.dc,
            bits: self.bits,
            w: self.w,
            h: self.h,
            _lifetime: std::marker::PhantomData,
        }
    }

    pub fn release(&mut self) {
        unsafe {
            if !self.bmp.is_null() {
                DeleteObject(self.bmp as _);
                self.bmp = null_mut();
            }
            if !self.dc.is_null() {
                DeleteDC(self.dc);
                self.dc = null_mut();
            }
        }
        self.bits = null_mut();
        self.w = 0;
        self.h = 0;
    }
}

impl Drop for BackBuffer {
    fn drop(&mut self) {
        self.release();
    }
}

/// Safe drawing operations targeting an active `BackBuffer`.
pub struct Canvas<'a> {
    dc: HDC,
    bits: *mut u32,
    w: i32,
    h: i32,
    _lifetime: std::marker::PhantomData<&'a mut BackBuffer>,
}

/// Frosted glass base opacity (0..255). Shared by both the DIB background and the layered EDIT
/// child so their Acrylic compositing matches identically with zero visible seam.
pub const GLASS_ALPHA: u8 = 228;

impl Canvas<'_> {
    /// Fills the DIB with the solid theme background RGB so ClearType anti-aliasing blends
    /// smoothly against the exact theme color in both Dark & Light modes.
    pub fn clear_solid(&mut self, theme_bg: COLORREF) {
        if self.bits.is_null() || self.w <= 0 || self.h <= 0 {
            return;
        }
        let len = (self.w as usize).saturating_mul(self.h as usize);
        let bg = colorref_to_bgra(theme_bg, 0);
        let pixels = unsafe { std::slice::from_raw_parts_mut(self.bits, len) };
        pixels.fill(bg);
    }

    /// Converts GDI-rendered pixels into smooth premultiplied BGRA frosted glass:
    /// - Background pixels receive `GLASS_ALPHA` (letting Windows 11 Acrylic shine smoothly through)
    /// - Anti-aliased text/shapes ramp smoothly from `GLASS_ALPHA` up to `255` (zero halos/fringes!)
    /// Call BEFORE `clear_transparent_rect` and `draw_icon`.
    pub fn finalize_glass_alpha(&mut self, theme_bg: COLORREF) {
        if self.bits.is_null() || self.w <= 0 || self.h <= 0 {
            return;
        }
        unsafe { GdiFlush() };
        let len = (self.w as usize).saturating_mul(self.h as usize);
        let bg_r = (theme_bg & 0xFF) as i32;
        let bg_g = ((theme_bg >> 8) & 0xFF) as i32;
        let bg_b = ((theme_bg >> 16) & 0xFF) as i32;
        let base_a = GLASS_ALPHA as u32;
        let range_a = 255u32 - base_a;

        let pixels = unsafe { std::slice::from_raw_parts_mut(self.bits, len) };
        for px in pixels.iter_mut() {
            let p = *px;
            let r = ((p >> 16) & 0xFF) as i32;
            let g = ((p >> 8) & 0xFF) as i32;
            let b = (p & 0xFF) as i32;

            let diff = (r - bg_r).abs().max((g - bg_g).abs()).max((b - bg_b).abs()) as u32;
            let a = base_a + (range_a * diff) / 255;

            let pr = ((r as u32) * a + 127) / 255;
            let pg = ((g as u32) * a + 127) / 255;
            let pb = ((b as u32) * a + 127) / 255;
            *px = (a << 24) | (pr << 16) | (pg << 8) | pb;
        }
    }

    /// Clears a sub-rectangle to fully transparent (`0x00000000`) so a layered child window
    /// (`EDIT` with `LWA_ALPHA = GLASS_ALPHA`) composites cleanly once instead of twice.
    pub fn clear_transparent_rect(&mut self, rc: RECT) {
        if self.bits.is_null() || self.w <= 0 || self.h <= 0 {
            return;
        }
        let x0 = rc.left.clamp(0, self.w) as usize;
        let x1 = rc.right.clamp(0, self.w) as usize;
        let y0 = rc.top.clamp(0, self.h) as usize;
        let y1 = rc.bottom.clamp(0, self.h) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let stride = self.w as usize;
        let pixels = unsafe { std::slice::from_raw_parts_mut(self.bits, stride * self.h as usize) };
        for y in y0..y1 {
            let row = y * stride;
            pixels[row + x0..row + x1].fill(0);
        }
    }

    pub fn fill_rect(&self, rc: RECT, brush: HBRUSH) {
        unsafe { FillRect(self.dc, &rc, brush) };
    }

    pub fn fill_round_rect(
        &self,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        radius: i32,
        brush: HBRUSH,
        null_pen: HPEN,
    ) {
        unsafe {
            let op = SelectObject(self.dc, null_pen as _);
            let ob = SelectObject(self.dc, brush as _);
            RoundRect(self.dc, left, top, right, bottom, radius, radius);
            SelectObject(self.dc, ob);
            SelectObject(self.dc, op);
        }
    }

    pub fn set_font(&self, font: HFONT) {
        unsafe { SelectObject(self.dc, font as _) };
    }

    pub fn set_text_color(&self, color: COLORREF) {
        unsafe { SetTextColor(self.dc, color) };
    }

    pub fn draw_text(&self, text: &[u16], mut rc: RECT, flags: u32) {
        if text.is_empty() {
            return;
        }
        unsafe { DrawTextW(self.dc, text.as_ptr(), text.len() as i32, &mut rc, flags) };
    }

    pub fn measure_width(&self, text: &[u16]) -> i32 {
        if text.is_empty() {
            return 0;
        }
        let mut sz = SIZE { cx: 0, cy: 0 };
        unsafe { GetTextExtentPoint32W(self.dc, text.as_ptr(), text.len() as i32, &mut sz) };
        sz.cx
    }

    pub fn draw_icon(&self, icon: HICON, x: i32, y: i32, size: i32) {
        if icon.is_null() || size <= 0 {
            return;
        }
        unsafe { DrawIconEx(self.dc, x, y, icon, size, size, 0, null_mut(), DI_NORMAL) };
    }

    pub fn blit_to(&self, dst_dc: HDC, w: i32, h: i32) {
        let _ = null::<u8>();
        unsafe { BitBlt(dst_dc, 0, 0, w, h, self.dc, 0, 0, SRCCOPY) };
    }
}
