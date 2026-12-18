//! File/folder launching, Properties dialog, and Windows clipboard actions directly from UTF-16.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{GlobalFree, HWND, POINT};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::UI::Shell::{
    ShellExecuteExW, ShellExecuteW, DROPFILES, SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;

const VERB_OPEN_W: &[u16] = &[b'o' as u16, b'p' as u16, b'e' as u16, b'n' as u16, 0];
const VERB_PROPS_W: &[u16] = &[
    b'p' as u16, b'r' as u16, b'o' as u16, b'p' as u16, b'e' as u16, b'r' as u16, b't' as u16,
    b'i' as u16, b'e' as u16, b's' as u16, 0,
];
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

/// Opens File Explorer with the item selected (`Ctrl+Enter`).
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

/// Opens the native Windows Properties dialog for the file or folder (`Alt+Enter`).
pub fn show_properties_wide(full_path_z: &[u16]) {
    let mut sei: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    sei.fMask = SEE_MASK_INVOKEIDLIST;
    sei.lpVerb = VERB_PROPS_W.as_ptr();
    sei.lpFile = full_path_z.as_ptr();
    sei.nShow = SW_SHOWNORMAL;
    // SAFETY: `sei` and both UTF-16 slices live for the duration of the call.
    unsafe { ShellExecuteExW(&mut sei) };
}

fn set_clipboard_bytes(hwnd: HWND, format: u32, data: &[u8]) -> bool {
    if data.is_empty() {
        return false;
    }
    // SAFETY: Standard Win32 clipboard ownership protocol — free `hmem` only if `SetClipboardData` fails.
    unsafe {
        if OpenClipboard(hwnd) == 0 {
            return false;
        }
        EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, data.len());
        if hmem.is_null() {
            CloseClipboard();
            return false;
        }
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            GlobalFree(hmem);
            CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
        GlobalUnlock(hmem);
        let ok = !SetClipboardData(format, hmem).is_null();
        if !ok {
            GlobalFree(hmem);
        }
        CloseClipboard();
        ok
    }
}

/// Copies the full file path text to the clipboard (`Ctrl+C`).
pub fn copy_path_to_clipboard(hwnd: HWND, full_path_z: &[u16]) -> bool {
    let mut bytes = Vec::with_capacity(full_path_z.len() * 2);
    for &u in full_path_z {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    if !full_path_z.ends_with(&[0]) {
        bytes.extend_from_slice(&0u16.to_le_bytes());
    }
    set_clipboard_bytes(hwnd, CF_UNICODETEXT, &bytes)
}

/// Copies the actual file/folder to the clipboard as `CF_HDROP` (`Ctrl+Shift+C`) so it can be pasted anywhere.
pub fn copy_file_to_clipboard(hwnd: HWND, full_path_z: &[u16]) -> bool {
    let raw = full_path_z.strip_suffix(&[0]).unwrap_or(full_path_z);
    let header_size = std::mem::size_of::<DROPFILES>();
    let df = DROPFILES {
        pFiles: header_size as u32,
        pt: POINT { x: 0, y: 0 },
        fNC: 0,
        fWide: 1,
    };

    // DROPFILES header + path + double NUL terminator (required by CF_HDROP).
    let mut bytes = Vec::with_capacity(header_size + (raw.len() + 2) * 2);
    bytes.extend_from_slice(&df.pFiles.to_le_bytes());
    bytes.extend_from_slice(&df.pt.x.to_le_bytes());
    bytes.extend_from_slice(&df.pt.y.to_le_bytes());
    bytes.extend_from_slice(&df.fNC.to_le_bytes());
    bytes.extend_from_slice(&df.fWide.to_le_bytes());
    for &u in raw {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());

    set_clipboard_bytes(hwnd, CF_HDROP, &bytes)
}
