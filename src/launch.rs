//! File and folder launching via ShellExecuteW / explorer.exe directly from UTF-16 slices.

use std::ptr::{null, null_mut};

use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const VERB_OPEN_W: &[u16] = &[b'o' as u16, b'p' as u16, b'e' as u16, b'n' as u16, 0];
const EXPLORER_W: &[u16] = &[
    b'e' as u16, b'x' as u16, b'p' as u16, b'l' as u16, b'o' as u16, b'r' as u16, b'e' as u16,
    b'r' as u16, b'.' as u16, b'e' as u16, b'x' as u16, b'e' as u16, 0,
];
const SELECT_PREFIX_W: &[u16] = &[
    b'/' as u16, b's' as u16, b'e' as u16, b'l' as u16, b'e' as u16, b'c' as u16, b't' as u16,
    b',' as u16, b'"' as u16,
];

/// Opens a file or folder directly from a null-terminated UTF-16 path (`Enter`).
pub fn open_item_wide(full_path_z: &[u16]) {
    unsafe {
        ShellExecuteW(
            null_mut(),
            VERB_OPEN_W.as_ptr(),
            full_path_z.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Opens File Explorer with the item selected directly from a null-terminated UTF-16 path (`Ctrl+Enter`).
pub fn open_containing_folder_wide(full_path_z: &[u16]) {
    let raw = full_path_z.strip_suffix(&[0]).unwrap_or(full_path_z);
    let mut args = Vec::with_capacity(SELECT_PREFIX_W.len() + raw.len() + 2);
    args.extend_from_slice(SELECT_PREFIX_W);
    args.extend_from_slice(raw);
    args.push(b'"' as u16);
    args.push(0);
    unsafe {
        ShellExecuteW(
            null_mut(),
            VERB_OPEN_W.as_ptr(),
            EXPLORER_W.as_ptr(),
            args.as_ptr(),
            null(),
            SW_SHOWNORMAL,
        );
    }
}
