//! Pure-Rust IPC v2 client for voidtools Everything 1.4 (`WM_COPYDATA` / `QUERY2W`).
//! Operates directly on UTF-16 code units end-to-end (zero UTF-8 transcoding on the hot path).

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsWindow, SendMessageTimeoutW, SMTO_ABORTIFHUNG, WM_COPYDATA,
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
    /// Full path as null-terminated UTF-16 (ready for `ShellExecuteW` / `explorer /select`).
    pub full_path_z: Vec<u16>,
    /// Highlighted filename spans ready for `DrawTextW`.
    pub spans: Vec<HighlightSpan>,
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
            REQ_NAME | REQ_PATH | REQ_HIGHLIGHTED_NAME,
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

#[inline]
fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, IpcError> {
    let end = offset.checked_add(4).ok_or(IpcError::MalformedReply)?;
    let slice = bytes.get(offset..end).ok_or(IpcError::MalformedReply)?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Reads an Everything Query2 UTF-16LE string directly into `Vec<u16>` (zero UTF-8 conversion).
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

/// Parses Everything's `*highlighted*` UTF-16 markup directly into bold/plain UTF-16 spans.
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
        if request_flags & 0x0000_0010 != 0 {
            skip_bytes(bytes, &mut data_off, 8)?;
        }
        if request_flags & 0x0000_0020 != 0 {
            skip_bytes(bytes, &mut data_off, 8)?;
        }
        if request_flags & 0x0000_0040 != 0 {
            skip_bytes(bytes, &mut data_off, 8)?;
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
        let is_folder = (flags & (ITEM_FLAG_FOLDER | ITEM_FLAG_DRIVE)) != 0;

        hits.push(Hit {
            path,
            full_path_z,
            spans,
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
        items: &[(u32, &str, &str, &str)],
    ) -> Vec<u8> {
        let mut data_section = Vec::new();
        let header_and_index_size = 20 + items.len() * 8;
        let mut offsets = Vec::with_capacity(items.len());

        for &(_, name, path, hl) in items {
            offsets.push((header_and_index_size + data_section.len()) as u32);
            if request_flags & REQ_NAME != 0 {
                push_wstr(&mut data_section, name);
            }
            if request_flags & REQ_PATH != 0 {
                push_wstr(&mut data_section, path);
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

        for (idx, &(flags, _, _, _)) in items.iter().enumerate() {
            buf.extend_from_slice(&flags.to_le_bytes());
            buf.extend_from_slice(&offsets[idx].to_le_bytes());
        }
        buf.extend_from_slice(&data_section);
        buf
    }

    #[test]
    fn parses_valid_list2_with_highlights_and_folders() {
        let raw = build_fake_list2(
            128,
            REQ_NAME | REQ_PATH | REQ_HIGHLIGHTED_NAME,
            &[
                (0, "Everything.exe", r"C:\Program Files\Everything", "*Every*thing.exe"),
                (ITEM_FLAG_FOLDER, "Everything", r"C:\Program Files", "*Every*thing"),
                (ITEM_FLAG_DRIVE, "C:", "", "C:"),
            ],
        );

        let reply = parse_reply(&raw).expect("valid reply");
        assert_eq!(reply.total_items, 128);
        assert_eq!(reply.hits.len(), 3);

        assert_eq!(reply.hits[0].full_path_string(), r"C:\Program Files\Everything\Everything.exe");
        assert!(!reply.hits[0].is_folder);
        assert_eq!(
            reply.hits[0].spans,
            vec![
                HighlightSpan { text: u16s("Every"), bold: true },
                HighlightSpan { text: u16s("thing.exe"), bold: false },
            ]
        );

        assert!(reply.hits[1].is_folder);
        assert_eq!(reply.hits[1].full_path_string(), r"C:\Program Files\Everything");

        assert!(reply.hits[2].is_folder);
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
            REQ_NAME | REQ_PATH | REQ_HIGHLIGHTED_NAME,
            &[(0, "report.pdf", r"C:\Users\marcs", "*rep*ort.pdf")],
        );
        valid.truncate(valid.len() - 5);
        assert_eq!(parse_reply(&valid), Err(IpcError::MalformedReply));
    }
}
