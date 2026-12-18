//! Safe RAII wrappers (`Drop`) and minimal drawing helpers over Win32 GDI handles.
//! Keeps all GDI FFI `unsafe` isolated here so `overlay.rs` stays safe and leak-free.

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{COLORREF, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawTextW, FillRect, GetStockObject, GetTextExtentPoint32W, Rectangle,
    RoundRect, SelectObject, SetBkMode, SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, FW_BOLD, FW_NORMAL, FW_SEMIBOLD, HBITMAP, HBRUSH,
    HDC, HFONT, HPEN, NULL_BRUSH, OUT_DEFAULT_PRECIS, PS_NULL, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{DrawIconEx, DI_NORMAL, HICON};

use crate::layout::scale;
use crate::theme::Palette;

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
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
                // SAFETY: Each handle was created by `CreateFontW` and is owned exclusively by `self`.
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
        // SAFETY: Pure GDI object creation with valid color/style constants.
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
                // SAFETY: Each GDI object was created in `Brushes::create` and is owned by `self`.
                unsafe { DeleteObject(obj) };
            }
        }
    }
}

/// Reusable off-screen GDI surface; automatically freed on `Drop` or `release()`.
pub struct BackBuffer {
    dc: HDC,
    bmp: HBITMAP,
    w: i32,
    h: i32,
}

impl Default for BackBuffer {
    fn default() -> Self {
        Self {
            dc: null_mut(),
            bmp: null_mut(),
            w: 0,
            h: 0,
        }
    }
}

impl BackBuffer {
    pub fn canvas(&mut self, screen_dc: HDC, w: i32, h: i32) -> Canvas {
        // SAFETY: `screen_dc` is a valid device context from `BeginPaint`.
        unsafe {
            if self.dc.is_null() {
                self.dc = CreateCompatibleDC(screen_dc);
            }
            if self.bmp.is_null() || self.w != w || self.h != h {
                if !self.bmp.is_null() {
                    DeleteObject(self.bmp as _);
                }
                self.bmp = CreateCompatibleBitmap(screen_dc, w, h);
                SelectObject(self.dc, self.bmp as _);
                self.w = w;
                self.h = h;
            }
            SetBkMode(self.dc, TRANSPARENT as i32);
        }
        Canvas { dc: self.dc }
    }

    pub fn release(&mut self) {
        // SAFETY: Handles are exclusively owned by `self` and nulled after release.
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
        self.w = 0;
        self.h = 0;
    }
}

impl Drop for BackBuffer {
    fn drop(&mut self) {
        self.release();
    }
}

/// Safe drawing operations targeting a valid `BackBuffer` device context.
pub struct Canvas {
    dc: HDC,
}

impl Canvas {
    pub fn fill_rect(&self, rc: RECT, brush: HBRUSH) {
        // SAFETY: `self.dc` is an active memory DC and `brush` is a valid GDI brush.
        unsafe { FillRect(self.dc, &rc, brush) };
    }

    pub fn fill_round_rect(&self, left: i32, top: i32, right: i32, bottom: i32, radius: i32, brush: HBRUSH, null_pen: HPEN) {
        // SAFETY: Restores previous pen/brush immediately after drawing.
        unsafe {
            let op = SelectObject(self.dc, null_pen as _);
            let ob = SelectObject(self.dc, brush as _);
            RoundRect(self.dc, left, top, right, bottom, radius, radius);
            SelectObject(self.dc, ob);
            SelectObject(self.dc, op);
        }
    }

    pub fn stroke_rect(&self, w: i32, h: i32, pen: HPEN) {
        // SAFETY: Uses stock `NULL_BRUSH` and restores previous GDI selections.
        unsafe {
            let op = SelectObject(self.dc, pen as _);
            let ob = SelectObject(self.dc, GetStockObject(NULL_BRUSH as i32));
            Rectangle(self.dc, 0, 0, w, h);
            SelectObject(self.dc, ob);
            SelectObject(self.dc, op);
        }
    }

    pub fn set_font(&self, font: HFONT) {
        // SAFETY: `font` is a valid GDI font handle owned by `Fonts`.
        unsafe { SelectObject(self.dc, font as _) };
    }

    pub fn set_text_color(&self, color: COLORREF) {
        // SAFETY: `self.dc` is valid.
        unsafe { SetTextColor(self.dc, color) };
    }

    pub fn draw_text(&self, text: &[u16], mut rc: RECT, flags: u32) {
        if text.is_empty() {
            return;
        }
        // SAFETY: Passing explicit length `text.len()`, so no NUL terminator is required.
        unsafe { DrawTextW(self.dc, text.as_ptr(), text.len() as i32, &mut rc, flags) };
    }

    pub fn measure_width(&self, text: &[u16]) -> i32 {
        if text.is_empty() {
            return 0;
        }
        let mut sz = SIZE { cx: 0, cy: 0 };
        // SAFETY: Passing explicit length `text.len()` and valid output `SIZE`.
        unsafe { GetTextExtentPoint32W(self.dc, text.as_ptr(), text.len() as i32, &mut sz) };
        sz.cx
    }

    pub fn draw_icon(&self, icon: HICON, x: i32, y: i32, size: i32) {
        if icon.is_null() || size <= 0 {
            return;
        }
        // SAFETY: `self.dc` is an active memory DC and `icon` is a valid `HICON` from `IconCache`.
        unsafe { DrawIconEx(self.dc, x, y, icon, size, size, 0, null_mut(), DI_NORMAL) };
    }

    pub fn blit_to(&self, dst_dc: HDC, w: i32, h: i32) {
        // SAFETY: `dst_dc` is the window paint DC and `self.dc` holds the `(w, h)` bitmap.
        unsafe { BitBlt(dst_dc, 0, 0, w, h, self.dc, 0, 0, SRCCOPY) };
    }
}
