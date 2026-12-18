//! Pure-Rust IPC v2 client for voidtools Everything 1.4 (`WM_COPYDATA` / `QUERY2W`).
//! Operates directly on UTF-16 code units end-to-end (zero UTF-8 transcoding on the hot path).

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{FILETIME, HWND, LPARAM, SYSTEMTIME, WPARAM};
use windows_sys::Win32::Storage::FileSystem::{FileTimeToLocalFileTime, GetFileAttributesW, INVALID_FILE_ATTRIBUTES};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Time::FileTimeToSystemTime;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsWindow, SendMessageTimeoutW, SMTO_ABORTIFHUNG, SW_HIDE, WM_COPYDATA,
};

// "EVERYTHING_TASKBAR_NOTIFICATION\0" as a static UTF-16 slice (zero heap allocation).
const IPC_WNDCLASS_W: &[u16] = &[
    b'E' as u16, b'V' as u16, b'E' as u16, b'R' as u16, b'Y' as u16, b'T' as u16, b'H' as u16,
    b'I' as u16, b'N' as u16, b'G' as u16, b'_' as u16, b'T' as u16, b'A' as u16, b'S' as u16,
    b'K' as u16, b'B' as u16, b'A' as u16, b'R' as u16, b'_' as u16, b'N' as u16, b'O' as u16,
    b'T' as u16, b'I' as u16, b'F' as u16, b'I' as u16, b'C' as u16, b'A' as u16, b'T' as u16,
    b'I' as u16, b'O' as u16, b'N' as u16, 0,
];

const COPYDATA_QUERY2W: usize = 18;
const IPC_TIMEOUT_MS: u32 = 200;

pub const REQ_NAME: u32 = 0x0000_0001;
pub const REQ_PATH: u32 = 0x0000_0002;
pub const REQ_SIZE: u32 = 0x0000_0010;
pub const REQ_DATE_MODIFIED: u32 = 0x0000_0040;
pub const REQ_HIGHLIGHTED_NAME: u32 = 0x0000_2000;

pub const SORT_NAME_ASCENDING: u32 = 1;
pub const DEFAULT_SORT: u32 = SORT_NAME_ASCENDING;

const ITEM_FLAG_FOLDER: u32 = 0x0000_0001;
const ITEM_FLAG_DRIVE: u32 = 0x0000_0002;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightSpan {
    /// Non-null-terminated UTF-16 slice ready for `DrawTextW`.
    pub text: Vec<u16>,
    pub bold: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// Directory path as UTF-16 (non-null-terminated, ready for `DrawTextW`).
    pub path: Vec<u16>,
    /// Full path as null-terminated UTF-16 (ready for `ShellExecuteW` / clipboard).
    pub full_path_z: Vec<u16>,
    /// Highlighted filename spans ready for `DrawTextW`.
    pub spans: Vec<HighlightSpan>,
    /// Pre-formatted right-side metadata (`"1,4 MB · 14:20"`), ready for `DrawTextW`.
    pub meta: Vec<u16>,
    pub is_folder: bool,
}

impl Hit {
    #[allow(dead_code)]
    pub fn path_string(&self) -> String {
        String::from_utf16_lossy(&self.path)
    }

    #[allow(dead_code)]
    pub fn full_path_string(&self) -> String {
        let slice = self.full_path_z.strip_suffix(&[0]).unwrap_or(&self.full_path_z);
        String::from_utf16_lossy(slice)
    }

    #[allow(dead_code)]
    pub fn meta_string(&self) -> String {
        String::from_utf16_lossy(&self.meta)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchReply {
    pub total_items: u32,
    pub hits: Vec<Hit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcError {
    NotRunning,
    SendFailed,
    MalformedReply,
}

/// Reusable Everything IPC client: caches `ev_hwnd` and reuses the send buffer (0 allocs/keystroke).
pub struct IpcClient {
    cached_hwnd: HWND,
    payload_buf: Vec<u8>,
}

impl Default for IpcClient {
    fn default() -> Self {
        Self {
            cached_hwnd: null_mut(),
            payload_buf: Vec::with_capacity(256),
        }
    }
}

impl IpcClient {
    #[allow(dead_code)]
    pub fn is_everything_online(&mut self) -> bool {
        self.resolve_everything_hwnd().is_some()
    }

    fn resolve_everything_hwnd(&mut self) -> Option<HWND> {
        unsafe {
            if !self.cached_hwnd.is_null() && IsWindow(self.cached_hwnd) != 0 {
                return Some(self.cached_hwnd);
            }
            let hwnd = FindWindowW(IPC_WNDCLASS_W.as_ptr(), null_mut());
            self.cached_hwnd = hwnd;
            if hwnd.is_null() { None } else { Some(hwnd) }
        }
    }

    /// Sends a Query v2 request directly from a non-null-terminated UTF-16 slice.
    pub fn send_query_wide(
        &mut self,
        reply_hwnd: HWND,
        query_id: u32,
        query_wide: &[u16],
        max_results: u32,
    ) -> Result<(), IpcError> {
        let ev_hwnd = self.resolve_everything_hwnd().ok_or(IpcError::NotRunning)?;

        // EVERYTHING_IPC_QUERY2 header (7 little-endian u32s = 28 bytes), serialized safely.
        const HEADER_SIZE: usize = 28;
        self.payload_buf.clear();
        self.payload_buf.reserve(HEADER_SIZE + (query_wide.len() + 1) * 2);
        for field in [
            reply_hwnd as usize as u32,
            query_id,
            0u32, // search_flags
            0u32, // offset
            max_results,
            REQ_NAME | REQ_PATH | REQ_SIZE | REQ_DATE_MODIFIED | REQ_HIGHLIGHTED_NAME,
            DEFAULT_SORT,
        ] {
            self.payload_buf.extend_from_slice(&field.to_le_bytes());
        }
        for &ch in query_wide {
            self.payload_buf.extend_from_slice(&ch.to_le_bytes());
        }
        self.payload_buf.extend_from_slice(&0u16.to_le_bytes());

        let cds = COPYDATASTRUCT {
            dwData: COPYDATA_QUERY2W,
            cbData: self.payload_buf.len() as u32,
            lpData: self.payload_buf.as_mut_ptr() as *mut _,
        };

        let mut result: usize = 0;
        // SAFETY: `cds` and `self.payload_buf` live for the entire synchronous timeout call.
        let ok = unsafe {
            SendMessageTimeoutW(
                ev_hwnd,
                WM_COPYDATA,
                reply_hwnd as WPARAM,
                &cds as *const COPYDATASTRUCT as LPARAM,
                SMTO_ABORTIFHUNG,
                IPC_TIMEOUT_MS,
                &mut result,
            )
        };
        if ok == 0 {
            self.cached_hwnd = null_mut();
            Err(IpcError::SendFailed)
        } else {
            Ok(())
        }
    }

    #[allow(dead_code)]
    pub fn send_query_str(
        &mut self,
        reply_hwnd: HWND,
        query_id: u32,
        query: &str,
        max_results: u32,
    ) -> Result<(), IpcError> {
        let wide: Vec<u16> = query.encode_utf16().collect();
        self.send_query_wide(reply_hwnd, query_id, &wide, max_results)
    }
}

fn to_wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn file_exists_wide(path_z: &[u16]) -> bool {
    // SAFETY: `path_z` is null-terminated UTF-16.
    unsafe { GetFileAttributesW(path_z.as_ptr()) != INVALID_FILE_ATTRIBUTES }
}

fn find_everything_exe() -> Option<Vec<u16>> {
    // 1. Check standard install paths first.
    for candidate in [
        r"C:\Program Files\Everything\Everything.exe",
        r"C:\Program Files (x86)\Everything\Everything.exe",
    ] {
        let w = to_wide_z(candidate);
        if file_exists_wide(&w) {
            return Some(w);
        }
    }

    // 2. Fallback: check HKLM\SOFTWARE\voidtools\Everything\InstallFolder.
    let subkey = to_wide_z(r"SOFTWARE\voidtools\Everything");
    let val_name = to_wide_z("InstallFolder");
    let mut hkey: HKEY = null_mut();
    // SAFETY: Registry read into a fixed stack buffer.
    let opened = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if opened == 0 {
        let mut buf = [0u16; 260];
        let mut bytes = (buf.len() * 2) as u32;
        let mut kind: u32 = 0;
        let ok = unsafe {
            let status = RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                null_mut(),
                &mut kind,
                buf.as_mut_ptr() as *mut u8,
                &mut bytes,
            );
            RegCloseKey(hkey);
            status == 0 && kind == REG_SZ && bytes >= 2
        };
        if ok {
            let chars = (bytes as usize / 2).min(buf.len());
            let mut path: Vec<u16> = buf[..chars].iter().copied().take_while(|&c| c != 0).collect();
            if !path.is_empty() {
                if *path.last().unwrap() != b'\\' as u16 {
                    path.push(b'\\' as u16);
                }
                path.extend("Everything.exe".encode_utf16());
                path.push(0);
                if file_exists_wide(&path) {
                    return Some(path);
                }
            }
        }
    }
    None
}

/// Attempts to start Everything silently in the background (`Everything.exe -startup`).
#[allow(dead_code)]
pub fn launch_everything_background() -> bool {
    let Some(exe) = find_everything_exe() else {
        return false;
    };
    let verb = to_wide_z("open");
    let args = to_wide_z("-startup");
    // SAFETY: All strings are NUL-terminated UTF-16 and live across the call.
    let res = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            exe.as_ptr(),
            args.as_ptr(),
            null(),
            SW_HIDE,
        )
    };
    (res as isize) > 32
}

#[inline]
fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, IpcError> {
    let end = offset.checked_add(4).ok_or(IpcError::MalformedReply)?;
    let slice = bytes.get(offset..end).ok_or(IpcError::MalformedReply)?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[inline]
fn read_u64(bytes: &[u8], offset: &mut usize) -> Result<u64, IpcError> {
    let end = offset.checked_add(8).ok_or(IpcError::MalformedReply)?;
    let slice = bytes.get(*offset..end).ok_or(IpcError::MalformedReply)?;
    *offset = end;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn read_ipc_wstr(bytes: &[u8], offset: &mut usize) -> Result<Vec<u16>, IpcError> {
    let char_len = read_u32(bytes, *offset)? as usize;
    let start = offset.checked_add(4).ok_or(IpcError::MalformedReply)?;
    let byte_len = char_len.checked_mul(2).ok_or(IpcError::MalformedReply)?;
    let end = start.checked_add(byte_len).ok_or(IpcError::MalformedReply)?;
    let next = end.checked_add(2).ok_or(IpcError::MalformedReply)?;
    let raw = bytes.get(start..end).ok_or(IpcError::MalformedReply)?;
    if next > bytes.len() {
        return Err(IpcError::MalformedReply);
    }

    let mut units = Vec::with_capacity(char_len);
    for chunk in raw.chunks_exact(2) {
        units.push(u16::from_le_bytes([chunk[0], chunk[1]]));
    }
    *offset = next;
    Ok(units)
}

fn skip_ipc_wstr(bytes: &[u8], offset: &mut usize) -> Result<(), IpcError> {
    let char_len = read_u32(bytes, *offset)? as usize;
    let byte_len = char_len.checked_mul(2).ok_or(IpcError::MalformedReply)?;
    let next = offset
        .checked_add(4)
        .and_then(|v| v.checked_add(byte_len))
        .and_then(|v| v.checked_add(2))
        .ok_or(IpcError::MalformedReply)?;
    if next > bytes.len() {
        return Err(IpcError::MalformedReply);
    }
    *offset = next;
    Ok(())
}

fn skip_bytes(bytes: &[u8], offset: &mut usize, n: usize) -> Result<(), IpcError> {
    let next = offset.checked_add(n).ok_or(IpcError::MalformedReply)?;
    if next > bytes.len() {
        return Err(IpcError::MalformedReply);
    }
    *offset = next;
    Ok(())
}

pub fn parse_highlight_spans_u16(highlighted: &[u16]) -> Vec<HighlightSpan> {
    const STAR: u16 = b'*' as u16;
    let mut spans = Vec::with_capacity(3);
    let mut current = Vec::with_capacity(highlighted.len());
    let mut bold = false;
    let mut i = 0;

    while i < highlighted.len() {
        let c = highlighted[i];
        if c == STAR {
            if i + 1 < highlighted.len() && highlighted[i + 1] == STAR {
                current.push(STAR);
                i += 2;
            } else {
                if !current.is_empty() {
                    spans.push(HighlightSpan {
                        text: std::mem::take(&mut current),
                        bold,
                    });
                }
                bold = !bold;
                i += 1;
            }
        } else {
            current.push(c);
            i += 1;
        }
    }
    if !current.is_empty() {
        spans.push(HighlightSpan {
            text: current,
            bold,
        });
    }
    spans
}

fn join_full_path_z(path: &[u16], name: &[u16]) -> Vec<u16> {
    const BACKSLASH: u16 = b'\\' as u16;
    let need_sep = !path.is_empty() && *path.last().unwrap() != BACKSLASH;
    let mut out = Vec::with_capacity(path.len() + name.len() + need_sep as usize + 1);
    out.extend_from_slice(path);
    if need_sep {
        out.push(BACKSLASH);
    }
    out.extend_from_slice(name);
    out.push(0);
    out
}

fn push_u32_u16(out: &mut Vec<u16>, mut n: u32) {
    let mut digits = [0u16; 10];
    let mut len = 0;
    if n == 0 {
        out.push(b'0' as u16);
        return;
    }
    while n > 0 {
        digits[len] = b'0' as u16 + (n % 10) as u16;
        n /= 10;
        len += 1;
    }
    for i in (0..len).rev() {
        out.push(digits[i]);
    }
}

fn push_2digits_u16(out: &mut Vec<u16>, n: u16) {
    out.push(b'0' as u16 + (n / 10) % 10);
    out.push(b'0' as u16 + (n % 10));
}

fn push_ascii(out: &mut Vec<u16>, s: &[u8]) {
    for &b in s {
        out.push(b as u16);
    }
}

/// Formats byte count compactly in UTF-16 (`"420 B"`, `"14 KB"`, `"1,4 MB"`, `"2,3 GB"`).
pub fn push_size_u16(out: &mut Vec<u16>, bytes: u64) {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;

    let (unit_div, unit_lbl): (u64, &[u8]) = if bytes >= GB {
        (GB, b" GB")
    } else if bytes >= MB {
        (MB, b" MB")
    } else if bytes >= KB {
        (KB, b" KB")
    } else {
        push_u32_u16(out, bytes as u32);
        push_ascii(out, b" B");
        return;
    };

    let whole = bytes / unit_div;
    if whole < 10 {
        let tenths = ((bytes % unit_div) * 10) / unit_div;
        push_u32_u16(out, whole as u32);
        if tenths > 0 {
            out.push(b',' as u16);
            out.push(b'0' as u16 + tenths as u16);
        }
    } else {
        push_u32_u16(out, whole.min(u32::MAX as u64) as u32);
    }
    push_ascii(out, unit_lbl);
}

fn push_filetime_u16(out: &mut Vec<u16>, ft_u64: u64, today: &SYSTEMTIME) {
    let ft = FILETIME {
        dwLowDateTime: ft_u64 as u32,
        dwHighDateTime: (ft_u64 >> 32) as u32,
    };
    let mut local_ft = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: Standard Win32 FILETIME -> local SYSTEMTIME conversion.
    let ok = unsafe {
        FileTimeToLocalFileTime(&ft, &mut local_ft) != 0
            && FileTimeToSystemTime(&local_ft, &mut st) != 0
    };
    if !ok || st.wYear < 1970 {
        return;
    }

    if st.wYear == today.wYear && st.wMonth == today.wMonth && st.wDay == today.wDay {
        push_2digits_u16(out, st.wHour);
        out.push(b':' as u16);
        push_2digits_u16(out, st.wMinute);
    } else if st.wYear == today.wYear {
        push_2digits_u16(out, st.wDay);
        out.push(b'/' as u16);
        push_2digits_u16(out, st.wMonth);
    } else {
        push_2digits_u16(out, st.wDay);
        out.push(b'/' as u16);
        push_2digits_u16(out, st.wMonth);
        out.push(b'/' as u16);
        push_u32_u16(out, st.wYear as u32);
    }
}

fn format_meta_u16(size: Option<u64>, date_mod: Option<u64>, today: &SYSTEMTIME) -> Vec<u16> {
    let mut out = Vec::with_capacity(24);
    if let Some(sz) = size {
        push_size_u16(&mut out, sz);
    }
    if let Some(dm) = date_mod {
        let before = out.len();
        if before > 0 {
            out.push(b' ' as u16);
            out.push(0x00B7); // '·'
            out.push(b' ' as u16);
        }
        let start = out.len();
        push_filetime_u16(&mut out, dm, today);
        if out.len() == start {
            // Date wasn't valid; roll back separator.
            out.truncate(before);
        }
    }
    out
}

/// Safely parses an `EVERYTHING_IPC_LIST2` reply buffer into UTF-16 ready `Hit`s.
pub fn parse_reply(bytes: &[u8]) -> Result<SearchReply, IpcError> {
    const HEADER_SIZE: usize = 20;
    const ITEM_SIZE: usize = 8;

    if bytes.len() < HEADER_SIZE {
        return Err(IpcError::MalformedReply);
    }

    let totitems = read_u32(bytes, 0)?;
    let numitems = read_u32(bytes, 4)? as usize;
    let _offset = read_u32(bytes, 8)?;
    let request_flags = read_u32(bytes, 12)?;
    let _sort_type = read_u32(bytes, 16)?;

    let items_bytes = numitems
        .checked_mul(ITEM_SIZE)
        .ok_or(IpcError::MalformedReply)?;
    let items_end = HEADER_SIZE
        .checked_add(items_bytes)
        .ok_or(IpcError::MalformedReply)?;
    if items_end > bytes.len() {
        return Err(IpcError::MalformedReply);
    }

    let mut today: SYSTEMTIME = unsafe { std::mem::zeroed() };
    if request_flags & REQ_DATE_MODIFIED != 0 {
        // SAFETY: Populates local calendar date once per reply batch.
        unsafe { GetLocalTime(&mut today) };
    }

    let mut hits = Vec::with_capacity(numitems);

    for i in 0..numitems {
        let entry_off = HEADER_SIZE + i * ITEM_SIZE;
        let flags = read_u32(bytes, entry_off)?;
        let mut data_off = read_u32(bytes, entry_off + 4)? as usize;
        if data_off > bytes.len() {
            return Err(IpcError::MalformedReply);
        }

        let mut name = Vec::new();
        let mut path = Vec::new();
        let mut full_path_override = None;
        let mut size_opt: Option<u64> = None;
        let mut date_mod_opt: Option<u64> = None;
        let mut highlighted_name = None;

        if request_flags & REQ_NAME != 0 {
            name = read_ipc_wstr(bytes, &mut data_off)?;
        }
        if request_flags & REQ_PATH != 0 {
            path = read_ipc_wstr(bytes, &mut data_off)?;
        }
        if request_flags & 0x0000_0004 != 0 {
            full_path_override = Some(read_ipc_wstr(bytes, &mut data_off)?);
        }
        if request_flags & 0x0000_0008 != 0 {
            skip_ipc_wstr(bytes, &mut data_off)?;
        }
        if request_flags & REQ_SIZE != 0 {
            let raw = read_u64(bytes, &mut data_off)? as i64;
            if raw >= 0 {
                size_opt = Some(raw as u64);
            }
        }
        if request_flags & 0x0000_0020 != 0 {
            skip_bytes(bytes, &mut data_off, 8)?;
        }
        if request_flags & REQ_DATE_MODIFIED != 0 {
            let raw = read_u64(bytes, &mut data_off)?;
            if raw != 0 && raw != u64::MAX {
                date_mod_opt = Some(raw);
            }
        }
        if request_flags & 0x0000_0080 != 0 {
            skip_bytes(bytes, &mut data_off, 8)?;
        }
        if request_flags & 0x0000_0100 != 0 {
            skip_bytes(bytes, &mut data_off, 4)?;
        }
        if request_flags & 0x0000_0200 != 0 {
            skip_ipc_wstr(bytes, &mut data_off)?;
        }
        if request_flags & 0x0000_0400 != 0 {
            skip_bytes(bytes, &mut data_off, 4)?;
        }
        if request_flags & 0x0000_0800 != 0 {
            skip_bytes(bytes, &mut data_off, 8)?;
        }
        if request_flags & 0x0000_1000 != 0 {
            skip_bytes(bytes, &mut data_off, 8)?;
        }
        if request_flags & REQ_HIGHLIGHTED_NAME != 0 {
            highlighted_name = Some(read_ipc_wstr(bytes, &mut data_off)?);
        }

        let is_folder = (flags & (ITEM_FLAG_FOLDER | ITEM_FLAG_DRIVE)) != 0;
        let full_path_z = match full_path_override {
            Some(mut fp) => {
                fp.push(0);
                fp
            }
            None => join_full_path_z(&path, &name),
        };
        let spans = match highlighted_name {
            Some(ref hl) if !hl.is_empty() => parse_highlight_spans_u16(hl),
            _ => vec![HighlightSpan {
                text: name,
                bold: false,
            }],
        };
        let meta = format_meta_u16(if is_folder { None } else { size_opt }, date_mod_opt, &today);

        hits.push(Hit {
            path,
            full_path_z,
            spans,
            meta,
            is_folder,
        });
    }

    Ok(SearchReply {
        total_items: totitems,
        hits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u16s(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn push_wstr(buf: &mut Vec<u8>, s: &str) {
        let units = u16s(s);
        buf.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            buf.extend_from_slice(&u.to_le_bytes());
        }
        buf.extend_from_slice(&0u16.to_le_bytes());
    }

    fn build_fake_list2(
        totitems: u32,
        request_flags: u32,
        items: &[(u32, &str, &str, i64, u64, &str)],
    ) -> Vec<u8> {
        let mut data_section = Vec::new();
        let header_and_index_size = 20 + items.len() * 8;
        let mut offsets = Vec::with_capacity(items.len());

        for &(_, name, path, size, date_mod, hl) in items {
            offsets.push((header_and_index_size + data_section.len()) as u32);
            if request_flags & REQ_NAME != 0 {
                push_wstr(&mut data_section, name);
            }
            if request_flags & REQ_PATH != 0 {
                push_wstr(&mut data_section, path);
            }
            if request_flags & REQ_SIZE != 0 {
                data_section.extend_from_slice(&size.to_le_bytes());
            }
            if request_flags & REQ_DATE_MODIFIED != 0 {
                data_section.extend_from_slice(&date_mod.to_le_bytes());
            }
            if request_flags & REQ_HIGHLIGHTED_NAME != 0 {
                push_wstr(&mut data_section, hl);
            }
        }

        let mut buf = Vec::new();
        buf.extend_from_slice(&totitems.to_le_bytes());
        buf.extend_from_slice(&(items.len() as u32).to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&request_flags.to_le_bytes());
        buf.extend_from_slice(&SORT_NAME_ASCENDING.to_le_bytes());

        for (idx, &(flags, _, _, _, _, _)) in items.iter().enumerate() {
            buf.extend_from_slice(&flags.to_le_bytes());
            buf.extend_from_slice(&offsets[idx].to_le_bytes());
        }
        buf.extend_from_slice(&data_section);
        buf
    }

    #[test]
    fn formats_sizes_compactly() {
        let fmt = |b: u64| {
            let mut out = Vec::new();
            push_size_u16(&mut out, b);
            String::from_utf16_lossy(&out)
        };
        assert_eq!(fmt(0), "0 B");
        assert_eq!(fmt(512), "512 B");
        assert_eq!(fmt(1536), "1,5 KB");
        assert_eq!(fmt(14 * 1024), "14 KB");
        assert_eq!(fmt(2_500_000), "2,3 MB");
        assert_eq!(fmt(3 * 1024 * 1024 * 1024), "3 GB");
    }

    #[test]
    fn parses_valid_list2_with_size_date_and_highlights() {
        let raw = build_fake_list2(
            128,
            REQ_NAME | REQ_PATH | REQ_SIZE | REQ_DATE_MODIFIED | REQ_HIGHLIGHTED_NAME,
            &[
                (
                    0,
                    "Everything.exe",
                    r"C:\Program Files\Everything",
                    2_400_000,
                    133_500_000_000_000_000, // 2024
                    "*Every*thing.exe",
                ),
                (
                    ITEM_FLAG_FOLDER,
                    "Everything",
                    r"C:\Program Files",
                    -1,
                    0,
                    "*Every*thing",
                ),
                (ITEM_FLAG_DRIVE, "C:", "", -1, 0, "C:"),
            ],
        );

        let reply = parse_reply(&raw).expect("valid reply");
        assert_eq!(reply.total_items, 128);
        assert_eq!(reply.hits.len(), 3);

        assert_eq!(
            reply.hits[0].full_path_string(),
            r"C:\Program Files\Everything\Everything.exe"
        );
        assert!(!reply.hits[0].is_folder);
        assert!(reply.hits[0].meta_string().starts_with("2,2 MB"));
        assert!(reply.hits[0].meta_string().contains("2024"));
        assert_eq!(
            reply.hits[0].spans,
            vec![
                HighlightSpan { text: u16s("Every"), bold: true },
                HighlightSpan { text: u16s("thing.exe"), bold: false },
            ]
        );

        assert!(reply.hits[1].is_folder);
        assert!(reply.hits[1].meta.is_empty());
        assert_eq!(reply.hits[2].full_path_string(), "C:");
    }

    #[test]
    fn parses_escaped_stars_in_highlight() {
        let spans = parse_highlight_spans_u16(&u16s("foo**bar*baz*"));
        assert_eq!(
            spans,
            vec![
                HighlightSpan { text: u16s("foo*bar"), bold: false },
                HighlightSpan { text: u16s("baz"), bold: true },
            ]
        );
    }

    #[test]
    fn rejects_truncated_and_malicious_buffers() {
        assert_eq!(parse_reply(&[]), Err(IpcError::MalformedReply));
        assert_eq!(parse_reply(&[0u8; 19]), Err(IpcError::MalformedReply));

        let mut fake = vec![0u8; 20];
        fake[4..8].copy_from_slice(&999u32.to_le_bytes());
        assert_eq!(parse_reply(&fake), Err(IpcError::MalformedReply));

        let mut bad_off = vec![0u8; 28];
        bad_off[4..8].copy_from_slice(&1u32.to_le_bytes());
        bad_off[12..16].copy_from_slice(&REQ_NAME.to_le_bytes());
        bad_off[24..28].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        assert_eq!(parse_reply(&bad_off), Err(IpcError::MalformedReply));

        let mut valid = build_fake_list2(
            1,
            REQ_NAME | REQ_PATH | REQ_SIZE | REQ_HIGHLIGHTED_NAME,
            &[(0, "report.pdf", r"C:\Users\marcs", 1234, 0, "*rep*ort.pdf")],
        );
        valid.truncate(valid.len() - 5);
        assert_eq!(parse_reply(&valid), Err(IpcError::MalformedReply));
    }
}
