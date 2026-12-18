//! Cached real Windows Shell file/folder icons via `SHGetFileInfoW`.
//!
//! - Folders and normal files use `SHGFI_USEFILEATTRIBUTES` keyed by lowercase extension
//!   (0 disk I/O, never wakes sleeping drives).
//! - `.exe` and `.lnk` files on the system drive (`C:\`) load their real embedded/target icon
//!   (cached by path) so apps like Everything, VS Code, Chrome, etc. show their actual icons.
//! - Every `HICON` is wrapped in `OwnedIcon` (`impl Drop` -> `DestroyIcon`), guaranteeing 0 leaks.

use std::collections::HashMap;
use std::ptr::null_mut;

use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows_sys::Win32::UI::Shell::{
    SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON};

const MAX_EXT_CACHE: usize = 128;
const MAX_PATH_CACHE: usize = 64;

/// RAII wrapper over a Win32 `HICON`.
pub struct OwnedIcon(HICON);

impl OwnedIcon {
    pub fn raw(&self) -> HICON {
        self.0
    }
}

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was returned by `SHGetFileInfoW(SHGFI_ICON)` and is owned by `self`.
            unsafe { DestroyIcon(self.0) };
        }
    }
}

#[derive(Default)]
pub struct IconCache {
    folder: Option<OwnedIcon>,
    generic_file: Option<OwnedIcon>,
    by_ext: HashMap<Vec<u16>, OwnedIcon>,
    by_path: HashMap<Vec<u16>, Option<OwnedIcon>>,
}

impl IconCache {
    /// Returns the cached `HICON` for a search hit (or null if Shell returned none).
    pub fn icon_for(&mut self, full_path_z: &[u16], is_folder: bool) -> HICON {
        let raw_path = full_path_z.strip_suffix(&[0]).unwrap_or(full_path_z);

        // Root drive like "C:" or "C:\"
        if is_folder && is_drive_root(raw_path) {
            let mut key = Vec::with_capacity(4);
            key.push(to_ascii_lower(raw_path[0]));
            key.push(b':' as u16);
            key.push(b'\\' as u16);
            key.push(0);
            if let Some(icon) = self.get_or_load_path(&key) {
                return icon;
            }
        }

        if is_folder {
            if self.folder.is_none() {
                const DUMMY_DIR: [u16; 4] = [b'd' as u16, b'i' as u16, b'r' as u16, 0];
                self.folder = load_icon_by_attrs(&DUMMY_DIR, FILE_ATTRIBUTE_DIRECTORY);
            }
            return self.folder.as_ref().map_or(null_mut(), OwnedIcon::raw);
        }

        let Some(ext) = extract_lower_ext(raw_path) else {
            return self.generic_file_icon();
        };

        // For `.exe` and `.lnk` on C:\ (always-awake OS SSD), load the real per-file app icon.
        if is_per_file_icon_ext(&ext) && is_on_system_drive(raw_path) {
            if let Some(icon) = self.get_or_load_path(full_path_z) {
                return icon;
            }
        }

        if let Some(existing) = self.by_ext.get(&ext) {
            return existing.raw();
        }
        if self.by_ext.len() >= MAX_EXT_CACHE {
            self.by_ext.clear();
        }

        // Build null-terminated ".ext\0" for `SHGetFileInfoW(SHGFI_USEFILEATTRIBUTES)`.
        let mut query = Vec::with_capacity(ext.len() + 2);
        query.push(b'.' as u16);
        query.extend_from_slice(&ext);
        query.push(0);

        if let Some(owned) = load_icon_by_attrs(&query, FILE_ATTRIBUTE_NORMAL) {
            let h = owned.raw();
            self.by_ext.insert(ext, owned);
            h
        } else {
            self.generic_file_icon()
        }
    }

    fn generic_file_icon(&mut self) -> HICON {
        if self.generic_file.is_none() {
            const DUMMY_FILE: [u16; 5] = [b'f' as u16, b'i' as u16, b'l' as u16, b'e' as u16, 0];
            self.generic_file = load_icon_by_attrs(&DUMMY_FILE, FILE_ATTRIBUTE_NORMAL);
        }
        self.generic_file.as_ref().map_or(null_mut(), OwnedIcon::raw)
    }

    fn get_or_load_path(&mut self, path_z: &[u16]) -> Option<HICON> {
        if let Some(entry) = self.by_path.get(path_z) {
            return entry.as_ref().map(OwnedIcon::raw);
        }
        if self.by_path.len() >= MAX_PATH_CACHE {
            self.by_path.clear();
        }
        let loaded = load_icon_from_disk(path_z);
        let h = loaded.as_ref().map(OwnedIcon::raw);
        self.by_path.insert(path_z.to_vec(), loaded);
        h
    }
}

fn load_icon_by_attrs(path_z: &[u16], attrs: u32) -> Option<OwnedIcon> {
    let mut info: SHFILEINFOW = unsafe { std::mem::zeroed() };
    let flags = SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES;
    // SAFETY: `path_z` is NUL-terminated UTF-16; `SHGFI_USEFILEATTRIBUTES` avoids disk I/O.
    let ok = unsafe {
        SHGetFileInfoW(
            path_z.as_ptr(),
            attrs,
            &mut info,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        )
    };
    if ok != 0 && !info.hIcon.is_null() {
        Some(OwnedIcon(info.hIcon))
    } else {
        None
    }
}

fn load_icon_from_disk(path_z: &[u16]) -> Option<OwnedIcon> {
    let mut info: SHFILEINFOW = unsafe { std::mem::zeroed() };
    let flags = SHGFI_ICON | SHGFI_LARGEICON;
    // SAFETY: `path_z` is NUL-terminated UTF-16 and valid across the call.
    let ok = unsafe {
        SHGetFileInfoW(
            path_z.as_ptr(),
            0,
            &mut info,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        )
    };
    if ok != 0 && !info.hIcon.is_null() {
        Some(OwnedIcon(info.hIcon))
    } else {
        None
    }
}

#[inline]
fn to_ascii_lower(c: u16) -> u16 {
    if (b'A' as u16..=b'Z' as u16).contains(&c) {
        c + 32
    } else {
        c
    }
}

fn is_drive_root(raw: &[u16]) -> bool {
    (raw.len() == 2 && raw[1] == b':' as u16)
        || (raw.len() == 3 && raw[1] == b':' as u16 && raw[2] == b'\\' as u16)
}

fn is_on_system_drive(raw: &[u16]) -> bool {
    raw.len() >= 3
        && to_ascii_lower(raw[0]) == b'c' as u16
        && raw[1] == b':' as u16
        && raw[2] == b'\\' as u16
}

fn is_per_file_icon_ext(ext: &[u16]) -> bool {
    const EXE: [u16; 3] = [b'e' as u16, b'x' as u16, b'e' as u16];
    const LNK: [u16; 3] = [b'l' as u16, b'n' as u16, b'k' as u16];
    const ICO: [u16; 3] = [b'i' as u16, b'c' as u16, b'o' as u16];
    ext == EXE || ext == LNK || ext == ICO
}

/// Extracts lowercase extension (without leading dot) from a UTF-16 path.
fn extract_lower_ext(raw_path: &[u16]) -> Option<Vec<u16>> {
    const DOT: u16 = b'.' as u16;
    const SLASH: u16 = b'\\' as u16;

    let name_start = raw_path
        .iter()
        .rposition(|&c| c == SLASH)
        .map_or(0, |i| i + 1);
    let name = &raw_path[name_start..];
    let dot_pos = name.iter().rposition(|&c| c == DOT)?;
    if dot_pos == 0 || dot_pos + 1 >= name.len() {
        return None;
    }
    let ext = &name[dot_pos + 1..];
    if ext.len() > 16 {
        return None;
    }
    Some(ext.iter().map(|&c| to_ascii_lower(c)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u16s(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn extracts_lowercase_extensions() {
        assert_eq!(extract_lower_ext(&u16s(r"C:\Dir\Report.PDF")), Some(u16s("pdf")));
        assert_eq!(extract_lower_ext(&u16s(r"C:\Dir\archive.tar.GZ")), Some(u16s("gz")));
        assert_eq!(extract_lower_ext(&u16s(r"C:\Dir\.gitignore")), None);
        assert_eq!(extract_lower_ext(&u16s(r"C:\Dir\Makefile")), None);
        assert_eq!(extract_lower_ext(&u16s(r"C:\Dir.v1\README")), None);
    }

    #[test]
    fn detects_system_drive_and_per_file_ext() {
        assert!(is_on_system_drive(&u16s(r"C:\Program Files\Everything\Everything.exe")));
        assert!(is_on_system_drive(&u16s(r"c:\Windows\notepad.exe")));
        assert!(!is_on_system_drive(&u16s(r"D:\Games\game.exe")));
        assert!(is_per_file_icon_ext(&u16s("exe")));
        assert!(is_per_file_icon_ext(&u16s("lnk")));
        assert!(!is_per_file_icon_ext(&u16s("pdf")));
    }
}
