//! Windows light/dark theme detection and color palettes (`COLORREF` = `0x00BBGGRR`).

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::COLORREF;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
};

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub is_dark: bool,
    pub bg: COLORREF,
    pub border: COLORREF,
    pub divider: COLORREF,
    pub row_selected: COLORREF,
    pub row_hover: COLORREF,
    pub accent: COLORREF,
    pub text_primary: COLORREF,
    pub text_highlight: COLORREF,
    pub text_secondary: COLORREF,
    pub text_muted: COLORREF,
    pub folder_icon: COLORREF,
    pub file_icon: COLORREF,
    pub scrollbar: COLORREF,
}

impl Palette {
    pub const DARK: Self = Self {
        is_dark: true,
        bg: rgb(32, 32, 32),
        border: rgb(68, 68, 68),
        divider: rgb(52, 52, 52),
        row_selected: rgb(52, 56, 66),
        row_hover: rgb(44, 44, 46),
        accent: rgb(96, 205, 255),
        text_primary: rgb(243, 243, 243),
        text_highlight: rgb(118, 212, 255),
        text_secondary: rgb(166, 166, 166),
        text_muted: rgb(130, 130, 130),
        folder_icon: rgb(244, 198, 84),
        file_icon: rgb(172, 178, 188),
        scrollbar: rgb(96, 96, 96),
    };

    pub const LIGHT: Self = Self {
        is_dark: false,
        bg: rgb(249, 249, 249),
        border: rgb(212, 212, 212),
        divider: rgb(229, 229, 229),
        row_selected: rgb(232, 241, 252),
        row_hover: rgb(240, 240, 242),
        accent: rgb(0, 103, 192),
        text_primary: rgb(26, 26, 26),
        text_highlight: rgb(0, 95, 184),
        text_secondary: rgb(98, 98, 98),
        text_muted: rgb(134, 134, 134),
        folder_icon: rgb(224, 164, 28),
        file_icon: rgb(104, 112, 122),
        scrollbar: rgb(180, 180, 180),
    };
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Reads `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme`.
pub fn current_palette() -> Palette {
    let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value = to_wide("AppsUseLightTheme");
    let mut hkey: HKEY = null_mut();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) == 0 {
            let mut data: u32 = 0;
            let mut size = std::mem::size_of::<u32>() as u32;
            let mut kind: u32 = 0;
            let status = RegQueryValueExW(
                hkey,
                value.as_ptr(),
                null_mut(),
                &mut kind,
                &mut data as *mut u32 as *mut u8,
                &mut size,
            );
            RegCloseKey(hkey);
            if status == 0 && kind == REG_DWORD && data != 0 {
                return Palette::LIGHT;
            }
        }
    }
    Palette::DARK
}
