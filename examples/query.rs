//! Live CLI smoke test for Everything IPC v2:
//! `cargo run --example query -- "everything.exe"`

#[path = "../src/everything.rs"]
mod everything;

use std::ptr::{null, null_mut};
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostQuitMessage,
    RegisterClassExW, SetTimer, TranslateMessage, HWND_MESSAGE, MSG, WM_COPYDATA, WM_TIMER,
    WNDCLASSEXW,
};

static RESULT: Mutex<Option<everything::SearchReply>> = Mutex::new(None);
const QUERY_ID: u32 = 42;

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COPYDATA => {
            let cds = &*(lparam as *const COPYDATASTRUCT);
            if cds.dwData == QUERY_ID as usize && !cds.lpData.is_null() {
                let slice =
                    std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                match everything::parse_reply(slice) {
                    Ok(reply) => *RESULT.lock().unwrap() = Some(reply),
                    Err(e) => eprintln!("parse_reply failed: {e:?}"),
                }
                PostQuitMessage(0);
                return 1;
            }
            0
        }
        WM_TIMER => {
            eprintln!("Timed out waiting for Everything reply.");
            PostQuitMessage(1);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn main() {
    let query = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "everything.exe".to_string());
    let start = std::time::Instant::now();

    unsafe {
        let hinst = GetModuleHandleW(null()) as HINSTANCE;
        let cls = to_wide("EverythingQueryExampleWnd");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            lpszClassName: cls.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);

        let hwnd = CreateWindowExW(
            0,
            cls.as_ptr(),
            null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            hinst,
            null_mut(),
        );
        if hwnd.is_null() {
            eprintln!("Failed to create HWND_MESSAGE window");
            std::process::exit(1);
        }

        SetTimer(hwnd, 1, 2000, None);
        let mut client = everything::IpcClient::default();
        if let Err(e) = client.send_query_str(hwnd, QUERY_ID, &query, 15) {
            eprintln!("send_query failed: {e:?}");
            DestroyWindow(hwnd);
            std::process::exit(1);
        }

        if RESULT.lock().unwrap().is_none() {
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        DestroyWindow(hwnd);
    }

    let elapsed = start.elapsed();
    let guard = RESULT.lock().unwrap();
    match &*guard {
        Some(reply) => {
            println!(
                "Query {:?} -> {} total hits (showing {}) in {:.2} ms",
                query,
                reply.total_items,
                reply.hits.len(),
                elapsed.as_secs_f64() * 1000.0
            );
            for (i, hit) in reply.hits.iter().enumerate() {
                let kind = if hit.is_folder { "[DIR]" } else { "     " };
                let hl: String = hit
                    .spans
                    .iter()
                    .map(|s| {
                        let t = String::from_utf16_lossy(&s.text);
                        if s.bold { format!("[{t}]") } else { t }
                    })
                    .collect();
                println!(
                    "  {:2}. {} {}  ({})  [{}]",
                    i + 1,
                    kind,
                    hl,
                    hit.path_string(),
                    hit.meta_string()
                );
            }
        }
        None => {
            eprintln!("No reply received.");
            std::process::exit(1);
        }
    }
}
