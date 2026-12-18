#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(unsafe_op_in_unsafe_fn)]

mod everything;
mod gdi;
mod icons;
mod launch;
mod layout;
mod overlay;
mod theme;

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{GetLastError, HINSTANCE, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_NOREPEAT, VK_SPACE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, DestroyWindow, DispatchMessageW, FindWindowW, GetMessageW,
    GetWindowThreadProcessId, PostMessageW, TranslateMessage, ASFW_ANY, MSG,
};

use overlay::{to_wide, HOTKEY_ID, OVERLAY_CLASS, WM_APP_TOGGLE};

const HOTKEY_MODIFIERS: u32 = MOD_ALT | MOD_NOREPEAT;
const HOTKEY_VK: u32 = VK_SPACE as u32;

struct ComGuard(bool);

impl ComGuard {
    fn init() -> Self {
        // SAFETY: Initializes single-threaded COM apartment for Shell icon & ShellExecute APIs.
        let hr = unsafe {
            CoInitializeEx(
                null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            )
        };
        Self(hr >= 0)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Matches successful `CoInitializeEx` on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

fn main() {
    let _com = ComGuard::init();
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };

    let mutex_name = to_wide("Local\\everything-taskbar");
    let mutex = unsafe { CreateMutexW(null(), 0, mutex_name.as_ptr()) };
    if !mutex.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        let cls = to_wide(OVERLAY_CLASS);
        let existing = unsafe { FindWindowW(cls.as_ptr(), null()) };
        if !existing.is_null() {
            let mut pid: u32 = 0;
            unsafe {
                GetWindowThreadProcessId(existing, &mut pid);
                AllowSetForegroundWindow(if pid != 0 { pid } else { ASFW_ANY });
                PostMessageW(existing, WM_APP_TOGGLE, 0, 0);
            }
        }
        return;
    }

    let hinst = unsafe { GetModuleHandleW(null()) } as HINSTANCE;
    let Some((hwnd, ipc_hwnd)) = overlay::create_windows(hinst) else {
        #[cfg(debug_assertions)]
        eprintln!("Failed to create application windows.");
        return;
    };

    let hk_ok = unsafe { RegisterHotKey(hwnd, HOTKEY_ID, HOTKEY_MODIFIERS, HOTKEY_VK) };
    #[cfg(debug_assertions)]
    if hk_ok == 0 {
        eprintln!("Warning: could not register Alt+Space hotkey.");
    }
    #[cfg(not(debug_assertions))]
    let _ = hk_ok;

    let start_hidden = std::env::args().any(|a| a == "--background" || a == "--silent");
    if start_hidden {
        overlay::hide_overlay(hwnd);
    } else {
        overlay::show_overlay(hwnd);
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe {
        UnregisterHotKey(hwnd, HOTKEY_ID);
        DestroyWindow(ipc_hwnd);
    }
}
