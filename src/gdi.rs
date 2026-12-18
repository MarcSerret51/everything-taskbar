//! Safe RAII wrappers (`Drop`) and 32-bit DIB drawing helpers over Win32 GDI handles.
//! Uses a top-down 32-bit BGRA `CreateDIBSection` so Windows 11 Acrylic (`DWMSBT_TRANSIENTWINDOW`)
//! composites cleanly behind GDI text and real 32-bit RGBA Shell icons in both Dark & Light modes.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{COLORREF, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawTextW, FillRect, GdiFlush, GetStockObject, GetTextExtentPoint32W,
    Rectangle, RoundRect, SelectObject, SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS,
    FF_DONTCARE, FW_BOLD, FW_NORMAL, FW_SEMIBOLD, HBITMAP, HBRUSH, HDC, HFONT, HPEN, NULL_BRUSH,
    OUT_DEFAULT_PRECIS, PS_NULL, PS_SOLID, RGBQUAD, SRCCOPY, TRANSPARENT,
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
    pub border_pen: HPEN,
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
                border_pen: CreatePen(PS_SOLID as i32, 1, p.border),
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
            self.border_pen as _,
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
        let len = if self.bits.is_null() {
            0
        } else {
            (self.w as usize).saturating_mul(self.h as usize)
        };
        Canvas {
            dc: self.dc,
            bits: self.bits,
            len,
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
    len: usize,
    _lifetime: std::marker::PhantomData<&'a mut BackBuffer>,
}

impl Canvas<'_> {
    /// Seeds the DIB with the theme background RGB and sentinel alpha `0x01`.
    /// ClearType text drawn afterward blends against the exact theme color while clearing
    /// alpha to `0x00`, letting `finalize_acrylic_alpha` separate untouched Acrylic backdrop
    /// pixels (`0x01 -> transparent`) from painted UI pixels (`0x00 -> opaque`).
    pub fn clear_acrylic(&mut self, theme_bg: COLORREF) {
        if self.bits.is_null() || self.len == 0 {
            return;
        }
        let sentinel = colorref_to_bgra(theme_bg, 0x01);
        // SAFETY: `self.bits` points to `self.len` valid `u32` pixels in the DIBSection.
        let pixels = unsafe { std::slice::from_raw_parts_mut(self.bits, self.len) };
        pixels.fill(sentinel);
    }

    /// Converts sentinel background pixels (`alpha == 0x01`) to fully transparent (`0x00000000`)
    /// so Windows 11 Acrylic shines through, and promotes GDI-painted pixels (`alpha == 0x00`)
    /// to fully opaque (`0xFF`). Call this BEFORE `draw_icon` so 32-bit RGBA icons blend natively.
    pub fn finalize_acrylic_alpha(&mut self) {
        if self.bits.is_null() || self.len == 0 {
            return;
        }
        unsafe { GdiFlush() };
        let pixels = unsafe { std::slice::from_raw_parts_mut(self.bits, self.len) };
        for px in pixels.iter_mut() {
            if (*px >> 24) == 0x01 {
                *px = 0;
            } else {
                *px |= 0xFF00_0000;
            }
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

    pub fn stroke_rect(&self, w: i32, h: i32, pen: HPEN) {
        unsafe {
            let op = SelectObject(self.dc, pen as _);
            let ob = SelectObject(self.dc, GetStockObject(NULL_BRUSH as i32));
            Rectangle(self.dc, 0, 0, w, h);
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
