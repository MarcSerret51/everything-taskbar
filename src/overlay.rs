//! Centered Spotlight/Raycast-style search overlay window with Windows 11 Acrylic backdrop,
//! real Shell file icons, size/date metadata, quick clipboard/properties actions, and Everything auto-start.

use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_TRANSIENTWINDOW, DWMWA_BORDER_COLOR,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, DrawTextW, EndPaint, GetDC, GetMonitorInfoW, InvalidateRect, MonitorFromPoint,
    ReleaseDC, ScreenToClient, SelectObject, SetBkColor, SetBkMode, SetTextColor, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_PATH_ELLIPSIS, DT_RIGHT, DT_SINGLELINE, DT_VCENTER,
    HDC, MONITORINFO, MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT, TRANSPARENT,
};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
use windows_sys::Win32::UI::Controls::{EM_SETSEL, MARGINS, WM_MOUSELEAVE};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_BACK, VK_CONTROL,
    VK_DOWN, VK_ESCAPE, VK_NEXT, VK_PRIOR, VK_RETURN, VK_SHIFT, VK_UP,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, GetClientRect,
    GetCursorPos, GetWindowTextLengthW, GetWindowTextW, IsWindowVisible, KillTimer, LoadCursorW,
    PostMessageW, PostQuitMessage, RegisterClassExW, SendMessageW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow, TrackPopupMenu,
    CS_HREDRAW, CS_VREDRAW, EN_CHANGE, ES_AUTOHSCROLL, ES_LEFT, HWND_MESSAGE, HWND_TOPMOST,
    IDC_ARROW, LWA_ALPHA, MF_SEPARATOR, MF_STRING, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SW_HIDE, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, WA_INACTIVE, WM_ACTIVATE,
    WM_CHAR, WM_COMMAND, WM_CONTEXTMENU, WM_COPYDATA, WM_CREATE, WM_CTLCOLOREDIT, WM_DESTROY,
    WM_DPICHANGED, WM_ERASEBKGND, WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_PAINT, WM_SETFONT, WM_SETTINGCHANGE, WM_SIZE, WM_SYSCHAR, WM_SYSKEYDOWN, WM_TIMER,
    WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP, WS_VISIBLE,
};

use crate::everything::{self, Hit, IpcClient, IpcError};
use crate::gdi::{BackBuffer, Brushes, Fonts, GLASS_ALPHA};
use crate::icons::IconCache;
use crate::launch;
use crate::layout::{
    scale, CLEAR_BTN_SIZE, FOOTER_HEIGHT, LIST_PAD_Y, MAX_RESULTS, OVERLAY_WIDTH, ROW_HEIGHT,
    ROW_ICON_SIZE, ROW_MARGIN_X, ROW_RADIUS, SEARCH_BAR_HEIGHT, SEARCH_EDIT_LEFT,
    SEARCH_EDIT_RIGHT_PAD, SEARCH_ICON_LEFT, TOP_OFFSET_PERCENT, VISIBLE_ROWS,
};
use crate::theme::{self, Palette};

pub const OVERLAY_CLASS: &str = "EverythingTaskbarOverlayWnd";
pub const IPC_CLASS: &str = "EverythingTaskbarIpcWnd";
pub const WM_APP_TOGGLE: u32 = 0x8000 + 1;
pub const HOTKEY_ID: i32 = 1;

const ID_EDIT: usize = 101;
const ID_MENU_OPEN: usize = 201;
const ID_MENU_FOLDER: usize = 202;
const ID_MENU_COPY_PATH: usize = 203;
const ID_MENU_COPY_FILE: usize = 204;
const ID_MENU_PROPS: usize = 205;
const ID_MENU_EXIT: usize = 206;

const TIMER_TOAST: usize = 1;
const TIMER_RETRY_EV: usize = 2;
const MAX_EV_RETRIES: u8 = 24; // 24 * 250ms = 6 seconds

const EM_GETSEL: u32 = 0x00B0;
const EM_REPLACESEL: u32 = 0x00C2;

/// Pre-encoded static UI labels (created once at startup, zero heap allocations in `paint_overlay`).
struct StaticLabels {
    placeholder: Vec<u16>,
    offline: Vec<u16>,
    starting_ev: Vec<u16>,
    hints: Vec<u16>,
    no_results_prefix: Vec<u16>,
    one_result: Vec<u16>,
    many_suffix: Vec<u16>,
    toast_path: Vec<u16>,
    toast_file: Vec<u16>,
}

impl StaticLabels {
    fn new() -> Self {
        let u = |s: &str| s.encode_utf16().collect();
        Self {
            placeholder: u("Cerca fitxers amb Everything..."),
            offline: u("Everything no està en marxa · Prem Enter o fes clic aquí per iniciar-lo"),
            starting_ev: u("Iniciant Everything en segon pla..."),
            hints: u("Enter Obrir · Ctrl+Enter Carpeta · Ctrl+C Ruta · Alt+Enter Prop."),
            no_results_prefix: u("Cap resultat per a \""),
            one_result: u("1 resultat · Everything"),
            many_suffix: u(" resultats · Everything"),
            toast_path: u("Ruta copiada al porta-retalls"),
            toast_file: u("Fitxer copiat al porta-retalls"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToastKind {
    None,
    PathCopied,
    FileCopied,
}

struct OverlayState {
    hwnd: HWND,
    edit_hwnd: HWND,
    ipc_hwnd: HWND,
    dpi: u32,
    win_w: i32,
    win_h: i32,
    edit_rect: RECT,
    last_edit_layout: (i32, u32, bool),
    palette: Palette,
    brushes: Option<Brushes>,
    fonts: Option<Fonts>,
    backbuffer: BackBuffer,
    icons: IconCache,
    labels: Option<StaticLabels>,
    query_w: Vec<u16>,
    footer_w: Vec<u16>,
    query_id: u32,
    total_items: u32,
    hits: Vec<Hit>,
    selected: usize,
    scroll: usize,
    hover: Option<usize>,
    hover_clear: bool,
    tracking_mouse: bool,
    everything_offline: bool,
    starting_everything: bool,
    ev_retries_left: u8,
    toast: ToastKind,
    in_menu: bool,
    suppress_change: bool,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            hwnd: null_mut(),
            edit_hwnd: null_mut(),
            ipc_hwnd: null_mut(),
            dpi: 96,
            win_w: 0,
            win_h: 0,
            edit_rect: RECT { left: 0, top: 0, right: 0, bottom: 0 },
            last_edit_layout: (0, 0, false),
            palette: Palette::DARK,
            brushes: None,
            fonts: None,
            backbuffer: BackBuffer::default(),
            icons: IconCache::default(),
            labels: None,
            query_w: Vec::with_capacity(64),
            footer_w: Vec::with_capacity(64),
            query_id: 0,
            total_items: 0,
            hits: Vec::new(),
            selected: 0,
            scroll: 0,
            hover: None,
            hover_clear: false,
            tracking_mouse: false,
            everything_offline: false,
            starting_everything: false,
            ev_retries_left: 0,
            toast: ToastKind::None,
            in_menu: false,
            suppress_change: false,
        }
    }
}

thread_local! {
    static STATE: RefCell<OverlayState> = RefCell::new(OverlayState::default());
    static IPC_CLIENT: RefCell<IpcClient> = RefCell::new(IpcClient::default());
    static OVERLAY_HWND: Cell<HWND> = const { Cell::new(null_mut()) };
}

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn trim_wide(slice: &[u16]) -> &[u16] {
    let is_ws = |c: u16| matches!(c, 0x20 | 0x09 | 0x0A | 0x0D);
    let mut start = 0;
    let mut end = slice.len();
    while start < end && is_ws(slice[start]) {
        start += 1;
    }
    while end > start && is_ws(slice[end - 1]) {
        end -= 1;
    }
    &slice[start..end]
}

fn zero_rect() -> RECT {
    RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    }
}

fn client_rect(hwnd: HWND) -> RECT {
    let mut rc = zero_rect();
    unsafe { GetClientRect(hwnd, &mut rc) };
    rc
}

fn cursor_pos() -> POINT {
    let mut pt = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut pt) };
    pt
}

fn is_key_down(vk: u16) -> bool {
    (unsafe { GetKeyState(vk as i32) } as u16 & 0x8000) != 0
}

fn invalidate(hwnd: HWND) {
    unsafe { InvalidateRect(hwnd, null(), 0) };
}

fn edit_has_selection(edit: HWND) -> bool {
    let mut start: u32 = 0;
    let mut end: u32 = 0;
    unsafe {
        SendMessageW(
            edit,
            EM_GETSEL,
            &mut start as *mut u32 as WPARAM,
            &mut end as *mut u32 as LPARAM,
        );
    }
    start != end
}

fn rebuild_footer_label(s: &mut OverlayState) {
    let Some(ref labels) = s.labels else {
        return;
    };
    s.footer_w.clear();
    if s.hits.is_empty() {
        let trimmed = trim_wide(&s.query_w);
        s.footer_w.extend_from_slice(&labels.no_results_prefix);
        s.footer_w.extend_from_slice(trimmed);
        s.footer_w.push(b'"' as u16);
    } else if s.total_items == 1 {
        s.footer_w.extend_from_slice(&labels.one_result);
    } else {
        let mut digits = [0u16; 16];
        let mut len = 0usize;
        let mut n = s.total_items;
        if n == 0 {
            digits[0] = b'0' as u16;
            len = 1;
        } else {
            while n > 0 {
                digits[len] = b'0' as u16 + (n % 10) as u16;
                n /= 10;
                len += 1;
            }
        }
        for i in (0..len).rev() {
            s.footer_w.push(digits[i]);
            if i > 0 && i % 3 == 0 {
                s.footer_w.push(b'.' as u16);
            }
        }
        s.footer_w.extend_from_slice(&labels.many_suffix);
    }
}

pub fn create_windows(hinst: HINSTANCE) -> Option<(HWND, HWND)> {
    let ipc_cls = to_wide(IPC_CLASS);
    let ipc_wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(ipc_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: null_mut(),
        hCursor: null_mut(),
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: ipc_cls.as_ptr(),
        hIconSm: null_mut(),
    };
    if unsafe { RegisterClassExW(&ipc_wc) } == 0 {
        return None;
    }
    let ipc_hwnd = unsafe {
        CreateWindowExW(
            0,
            ipc_cls.as_ptr(),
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
        )
    };
    if ipc_hwnd.is_null() {
        return None;
    }

    let ov_cls = to_wide(OVERLAY_CLASS);
    let ov_wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(overlay_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: null_mut(),
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: ov_cls.as_ptr(),
        hIconSm: null_mut(),
    };
    if unsafe { RegisterClassExW(&ov_wc) } == 0 {
        return None;
    }

    let palette = theme::current_palette();
    STATE.with(|cell| {
        let mut s = cell.borrow_mut();
        s.ipc_hwnd = ipc_hwnd;
        s.palette = palette;
        s.brushes = Some(Brushes::create(palette));
        s.labels = Some(StaticLabels::new());
    });

    let title = to_wide("Everything Search");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            ov_cls.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_CLIPCHILDREN,
            0,
            0,
            OVERLAY_WIDTH,
            SEARCH_BAR_HEIGHT,
            null_mut(),
            null_mut(),
            hinst,
            null_mut(),
        )
    };
    if hwnd.is_null() {
        return None;
    }

    OVERLAY_HWND.with(|c| c.set(hwnd));
    apply_dwm(hwnd, palette);
    Some((hwnd, ipc_hwnd))
}

fn apply_dwm(hwnd: HWND, palette: Palette) {
    let margins = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };
    let dark: i32 = i32::from(palette.is_dark);
    let corner: u32 = DWMWCP_ROUND as u32;
    let border: COLORREF = palette.border;
    let backdrop: i32 = DWMSBT_TRANSIENTWINDOW; // Windows 11 native Acrylic for floating overlays
    unsafe {
        DwmExtendFrameIntoClientArea(hwnd, &margins);
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &dark as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corner as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            &border as *const COLORREF as *const _,
            std::mem::size_of::<COLORREF>() as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE as u32,
            &backdrop as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
    }
}

fn refresh_theme(hwnd: HWND) {
    let new_pal = theme::current_palette();
    let (changed, edit_hwnd) = STATE.with(|cell| {
        let mut s = cell.borrow_mut();
        if s.palette == new_pal {
            return (false, s.edit_hwnd);
        }
        s.palette = new_pal;
        s.brushes = Some(Brushes::create(new_pal));
        (true, s.edit_hwnd)
    });
    if changed {
        apply_dwm(hwnd, new_pal);
        if !edit_hwnd.is_null() {
            unsafe { InvalidateRect(edit_hwnd, null(), 1) };
        }
        invalidate(hwnd);
    }
}

fn set_dpi(hwnd: HWND, new_dpi: u32) {
    let (edit_hwnd, edit_font) = STATE.with(|cell| {
        let mut s = cell.borrow_mut();
        if s.dpi == new_dpi && s.fonts.is_some() {
            return (null_mut(), null_mut());
        }
        s.dpi = new_dpi;
        let fonts = Fonts::create(new_dpi);
        let ef = fonts.edit;
        s.fonts = Some(fonts);
        (s.edit_hwnd, ef)
    });
    if !edit_hwnd.is_null() && !edit_font.is_null() {
        unsafe { SendMessageW(edit_hwnd, WM_SETFONT, edit_font as WPARAM, 1) };
        layout_edit(hwnd);
    }
}

fn layout_edit(hwnd: HWND) {
    let rc = client_rect(hwnd);
    let client_w = rc.right - rc.left;
    if client_w <= 0 {
        return;
    }

    let edit_pos = STATE.with(|cell| {
        let mut s = cell.borrow_mut();
        if s.edit_hwnd.is_null() {
            return None;
        }
        let has_query = !s.query_w.is_empty();
        let key = (client_w, s.dpi, has_query);
        if s.last_edit_layout == key {
            return None;
        }
        s.last_edit_layout = key;
        let left = scale(SEARCH_EDIT_LEFT, s.dpi);
        let right_pad = if has_query {
            scale(SEARCH_EDIT_RIGHT_PAD, s.dpi)
        } else {
            scale(18, s.dpi)
        };
        let right = (client_w - right_pad).max(left + 40);
        let edit_h = scale(32, s.dpi);
        let bar_h = scale(SEARCH_BAR_HEIGHT, s.dpi);
        let top = ((bar_h - edit_h) / 2).max(2);
        s.edit_rect = RECT {
            left,
            top,
            right,
            bottom: top + edit_h,
        };
        Some((s.edit_hwnd, left, top, right - left, edit_h))
    });

    if let Some((edit_hwnd, x, y, w, h)) = edit_pos {
        unsafe { SetWindowPos(edit_hwnd, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
    }
}

fn desired_height_for(s: &OverlayState) -> i32 {
    let dpi = s.dpi;
    let bar_h = scale(SEARCH_BAR_HEIGHT, dpi);
    let has_query = !trim_wide(&s.query_w).is_empty();
    if !has_query && !s.everything_offline {
        return bar_h;
    }
    if s.everything_offline || s.hits.is_empty() {
        return bar_h + 1 + scale(44, dpi);
    }
    let shown = s.hits.len().min(VISIBLE_ROWS) as i32;
    bar_h + 1 + scale(LIST_PAD_Y * 2 + shown * ROW_HEIGHT + FOOTER_HEIGHT, dpi)
}

fn resize_to_content(hwnd: HWND) {
    let maybe_resize = STATE.with(|cell| {
        let mut s = cell.borrow_mut();
        let w = scale(OVERLAY_WIDTH, s.dpi);
        let h = desired_height_for(&s);
        if s.win_w == w && s.win_h == h {
            None
        } else {
            s.win_w = w;
            s.win_h = h;
            Some((w, h))
        }
    });
    if let Some((w, h)) = maybe_resize {
        unsafe {
            SetWindowPos(
                hwnd,
                null_mut(),
                0,
                0,
                w,
                h,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
    invalidate(hwnd);
}

pub fn toggle_overlay(hwnd: HWND) {
    if unsafe { IsWindowVisible(hwnd) } != 0 {
        hide_overlay(hwnd);
    } else {
        show_overlay(hwnd);
    }
}

pub fn show_overlay(hwnd: HWND) {
    refresh_theme(hwnd);

    let pt = cursor_pos();
    let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        rcMonitor: zero_rect(),
        rcWork: zero_rect(),
        dwFlags: 0,
    };
    unsafe { GetMonitorInfoW(hmon, &mut mi) };

    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) } != 0
        || dpi_x == 0
    {
        dpi_x = 96;
    }
    set_dpi(hwnd, dpi_x);

    let (w, h, edit_hwnd, palette) = STATE.with(|cell| {
        let mut s = cell.borrow_mut();
        s.hover = None;
        s.hover_clear = false;
        let w = scale(OVERLAY_WIDTH, s.dpi);
        let h = desired_height_for(&s);
        s.win_w = w;
        s.win_h = h;
        (w, h, s.edit_hwnd, s.palette)
    });

    let work = mi.rcWork;
    let work_w = work.right - work.left;
    let work_h = work.bottom - work.top;
    let max_h = scale(
        SEARCH_BAR_HEIGHT + 1 + LIST_PAD_Y * 2 + (VISIBLE_ROWS as i32) * ROW_HEIGHT + FOOTER_HEIGHT,
        dpi_x,
    );
    let x = work.left + (work_w - w) / 2;
    let y = (work.top + (work_h * TOP_OFFSET_PERCENT) / 100)
        .min((work.bottom - max_h - scale(16, dpi_x)).max(work.top + scale(24, dpi_x)));

    apply_dwm(hwnd, palette);
    unsafe { SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW) };
    layout_edit(hwnd);
    unsafe {
        SetForegroundWindow(hwnd);
        if !edit_hwnd.is_null() {
            SetFocus(edit_hwnd);
            SendMessageW(edit_hwnd, EM_SETSEL, 0, -1);
            InvalidateRect(edit_hwnd, null(), 1);
        }
    }
    invalidate(hwnd);
}

pub fn hide_overlay(hwnd: HWND) {
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
        KillTimer(hwnd, TIMER_TOAST);
    }
    STATE.with(|cell| {
        let mut s = cell.borrow_mut();
        s.toast = ToastKind::None;
        s.backbuffer.release();
    });
    // Trim idle working set pages so background RAM stays < 0.5 MB.
    unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
}

fn show_toast(hwnd: HWND, kind: ToastKind) {
    STATE.with(|cell| cell.borrow_mut().toast = kind);
    unsafe { SetTimer(hwnd, TIMER_TOAST, 1500, None) };
    invalidate(hwnd);
}

fn clear_query(hwnd: HWND) {
    let edit_hwnd = STATE.with(|cell| {
        let mut s = cell.borrow_mut();
        s.query_w.clear();
        s.footer_w.clear();
        s.hits.clear();
        s.total_items = 0;
        s.selected = 0;
        s.scroll = 0;
        s.hover = None;
        s.everything_offline = false;
        s.starting_everything = false;
        s.suppress_change = true;
        s.edit_hwnd
    });
    if !edit_hwnd.is_null() {
        const EMPTY: [u16; 1] = [0];
        unsafe { SetWindowTextW(edit_hwnd, EMPTY.as_ptr()) };
    }
    STATE.with(|cell| {
        cell.borrow_mut().suppress_change = false;
    });
    layout_edit(hwnd);
    resize_to_content(hwnd);
}

fn send_current_query(hwnd: HWND) {
    let (ipc_hwnd, qid, trimmed) = STATE.with(|cell| {
        let mut s = cell.borrow_mut();
        s.query_id = s.query_id.wrapping_add(1);
        let trimmed = trim_wide(&s.query_w);
        if trimmed.is_empty() {
            s.hits.clear();
            s.footer_w.clear();
            s.total_items = 0;
            s.selected = 0;
            s.scroll = 0;
            s.hover = None;
            s.everything_offline = false;
            s.starting_everything = false;
            return (null_mut(), s.query_id, Vec::new());
        }
        (s.ipc_hwnd, s.query_id, trimmed.to_vec())
    });

    layout_edit(hwnd);
    if trimmed.is_empty() {
        resize_to_content(hwnd);
        return;
    }

    let res =
        IPC_CLIENT.with(|c| c.borrow_mut().send_query_wide(ipc_hwnd, qid, &trimmed, MAX_RESULTS));
    if matches!(res, Err(IpcError::NotRunning | IpcError::SendFailed)) {
        STATE.with(|cell| {
            let mut s = cell.borrow_mut();
            if s.query_id == qid {
                s.everything_offline = true;
                s.hits.clear();
                s.total_items = 0;
                s.selected = 0;
                s.scroll = 0;
            }
        });
        resize_to_content(hwnd);
    }
}

fn trigger_query_from_edit(hwnd: HWND, edit: HWND) {
    let len = unsafe { GetWindowTextLengthW(edit) } as usize;
    let is_empty = STATE.with(|cell| {
        let mut s = cell.borrow_mut();
        s.query_w.resize(len + 1, 0);
        let n = unsafe { GetWindowTextW(edit, s.query_w.as_mut_ptr(), (len + 1) as i32) } as usize;
        s.query_w.truncate(n);
        n == 0
    });
    if is_empty {
        unsafe { InvalidateRect(edit, null(), 1) };
    }
    send_current_query(hwnd);
}

fn try_start_everything(hwnd: HWND) {
    let already_starting = STATE.with(|c| c.borrow().starting_everything);
    if already_starting {
        return;
    }
    if everything::launch_everything_background() {
        STATE.with(|cell| {
            let mut s = cell.borrow_mut();
            s.starting_everything = true;
            s.ev_retries_left = MAX_EV_RETRIES;
        });
        unsafe { SetTimer(hwnd, TIMER_RETRY_EV, 250, None) };
        invalidate(hwnd);
    }
}

fn selected_path_z(idx: usize) -> Option<Vec<u16>> {
    STATE.with(|cell| cell.borrow().hits.get(idx).map(|h| h.full_path_z.clone()))
}

fn launch_index(hwnd: HWND, idx: usize, open_folder: bool) {
    let Some(full_path_z) = selected_path_z(idx) else {
        return;
    };
    clear_query(hwnd);
    hide_overlay(hwnd);
    if open_folder {
        launch::open_containing_folder_wide(&full_path_z);
    } else {
        launch::open_item_wide(&full_path_z);
    }
}

fn copy_item(hwnd: HWND, idx: usize, as_file: bool) {
    let Some(full_path_z) = selected_path_z(idx) else {
        return;
    };
    let ok = if as_file {
        launch::copy_file_to_clipboard(hwnd, &full_path_z)
    } else {
        launch::copy_path_to_clipboard(hwnd, &full_path_z)
    };
    if ok {
        show_toast(
            hwnd,
            if as_file {
                ToastKind::FileCopied
            } else {
                ToastKind::PathCopied
            },
        );
    }
}

fn show_properties_index(hwnd: HWND, idx: usize) {
    let Some(full_path_z) = selected_path_z(idx) else {
        return;
    };
    hide_overlay(hwnd);
    launch::show_properties_wide(&full_path_z);
}

fn move_selection(hwnd: HWND, delta: isize) {
    let changed = STATE.with(|cell| {
        let mut s = cell.borrow_mut();
        let len = s.hits.len();
        if len == 0 {
            return false;
        }
        let next = if delta > 0 {
            let step = delta as usize;
            if s.selected + step >= len {
                if step == 1 { 0 } else { len - 1 }
            } else {
                s.selected + step
            }
        } else {
            let step = (-delta) as usize;
            if s.selected < step {
                if step == 1 { len - 1 } else { 0 }
            } else {
                s.selected - step
            }
        };
        if next == s.selected {
            return false;
        }
        s.selected = next;
        if s.selected < s.scroll {
            s.scroll = s.selected;
        } else if s.selected >= s.scroll + VISIBLE_ROWS {
            s.scroll = s.selected + 1 - VISIBLE_ROWS;
        }
        true
    });
    if changed {
        invalidate(hwnd);
    }
}

fn scroll_list(hwnd: HWND, delta_rows: isize) {
    let changed = STATE.with(|cell| {
        let mut s = cell.borrow_mut();
        let max_scroll = s.hits.len().saturating_sub(VISIBLE_ROWS);
        if max_scroll == 0 {
            return false;
        }
        let next = if delta_rows > 0 {
            (s.scroll + delta_rows as usize).min(max_scroll)
        } else {
            s.scroll.saturating_sub((-delta_rows) as usize)
        };
        if next == s.scroll {
            return false;
        }
        s.scroll = next;
        true
    });
    if changed {
        invalidate(hwnd);
    }
}

fn clear_button_rect(client_w: i32, dpi: u32) -> RECT {
    let bar_h = scale(SEARCH_BAR_HEIGHT, dpi);
    let sz = scale(CLEAR_BTN_SIZE, dpi);
    let right = client_w - scale(14, dpi);
    let top = (bar_h - sz) / 2;
    RECT {
        left: right - sz,
        top,
        right,
        bottom: top + sz,
    }
}

fn hit_test_row(y: i32, dpi: u32, scroll: usize, hits_len: usize) -> Option<usize> {
    if hits_len == 0 {
        return None;
    }
    let list_top = scale(SEARCH_BAR_HEIGHT, dpi) + 1 + scale(LIST_PAD_Y, dpi);
    let row_h = scale(ROW_HEIGHT, dpi);
    if y < list_top || row_h <= 0 {
        return None;
    }
    let vis_idx = ((y - list_top) / row_h) as usize;
    let shown = hits_len.min(VISIBLE_ROWS);
    if vis_idx >= shown {
        return None;
    }
    let idx = scroll + vis_idx;
    if idx < hits_len { Some(idx) } else { None }
}

fn pt_in_rect(x: i32, y: i32, r: RECT) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn show_context_menu(hwnd: HWND, hit_idx: Option<usize>) {
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return;
    }
    let open_lbl = to_wide("Obrir\tEnter");
    let folder_lbl = to_wide("Obrir la carpeta contenidora\tCtrl+Enter");
    let copy_path_lbl = to_wide("Copiar ruta\tCtrl+C");
    let copy_file_lbl = to_wide("Copiar fitxer\tCtrl+Shift+C");
    let props_lbl = to_wide("Propietats\tAlt+Enter");
    let exit_lbl = to_wide("Sortir d'Everything Search");
    unsafe {
        if hit_idx.is_some() {
            AppendMenuW(menu, MF_STRING, ID_MENU_OPEN, open_lbl.as_ptr());
            AppendMenuW(menu, MF_STRING, ID_MENU_FOLDER, folder_lbl.as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, ID_MENU_COPY_PATH, copy_path_lbl.as_ptr());
            AppendMenuW(menu, MF_STRING, ID_MENU_COPY_FILE, copy_file_lbl.as_ptr());
            AppendMenuW(menu, MF_STRING, ID_MENU_PROPS, props_lbl.as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
        }
        AppendMenuW(menu, MF_STRING, ID_MENU_EXIT, exit_lbl.as_ptr());
    }

    let pt = cursor_pos();
    STATE.with(|cell| cell.borrow_mut().in_menu = true);
    let cmd = unsafe {
        TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        )
    } as usize;
    STATE.with(|cell| cell.borrow_mut().in_menu = false);
    unsafe { DestroyMenu(menu) };

    match cmd {
        ID_MENU_OPEN => {
            if let Some(idx) = hit_idx {
                launch_index(hwnd, idx, false);
            }
        }
        ID_MENU_FOLDER => {
            if let Some(idx) = hit_idx {
                launch_index(hwnd, idx, true);
            }
        }
        ID_MENU_COPY_PATH => {
            if let Some(idx) = hit_idx {
                copy_item(hwnd, idx, false);
            }
        }
        ID_MENU_COPY_FILE => {
            if let Some(idx) = hit_idx {
                copy_item(hwnd, idx, true);
            }
        }
        ID_MENU_PROPS => {
            if let Some(idx) = hit_idx {
                show_properties_index(hwnd, idx);
            }
        }
        ID_MENU_EXIT => unsafe { PostQuitMessage(0) },
        _ => {}
    }
}

fn delete_prev_word(edit: HWND) {
    let len = unsafe { GetWindowTextLengthW(edit) } as usize;
    if len == 0 {
        return;
    }
    let mut sel_start: u32 = 0;
    let mut sel_end: u32 = 0;
    let mut buf = vec![0u16; len + 1];
    let n = unsafe {
        SendMessageW(
            edit,
            EM_GETSEL,
            &mut sel_start as *mut u32 as WPARAM,
            &mut sel_end as *mut u32 as LPARAM,
        );
        GetWindowTextW(edit, buf.as_mut_ptr(), buf.len() as i32)
    } as usize;
    buf.truncate(n);

    let end = (sel_end as usize).min(n);
    let mut start = (sel_start as usize).min(end);
    if start == end && start > 0 {
        while start > 0 && buf[start - 1] == b' ' as u16 {
            start -= 1;
        }
        while start > 0 && buf[start - 1] != b' ' as u16 {
            start -= 1;
        }
    }
    if start < end {
        const EMPTY: [u16; 1] = [0];
        unsafe {
            SendMessageW(edit, EM_SETSEL, start, end as LPARAM);
            SendMessageW(edit, EM_REPLACESEL, 1, EMPTY.as_ptr() as LPARAM);
        }
    }
}

fn handle_edit_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    let overlay = OVERLAY_HWND.with(|c| c.get());
    match msg {
        WM_SYSKEYDOWN => {
            // Alt+Enter -> Windows Properties dialog for the selected item.
            let alt = (lparam & (1 << 29)) != 0;
            if alt && (wparam as u16) == VK_RETURN {
                let sel = STATE.with(|c| c.borrow().selected);
                show_properties_index(overlay, sel);
                return Some(0);
            }
            None
        }
        WM_SYSCHAR if wparam == 0x0D => Some(0),
        WM_KEYDOWN => {
            let ctrl = is_key_down(VK_CONTROL);
            let shift = is_key_down(VK_SHIFT);
            let vk = wparam as u16;
            match vk {
                v if v == VK_DOWN => {
                    move_selection(overlay, 1);
                    Some(0)
                }
                v if v == VK_UP => {
                    move_selection(overlay, -1);
                    Some(0)
                }
                v if v == VK_NEXT => {
                    move_selection(overlay, VISIBLE_ROWS as isize);
                    Some(0)
                }
                v if v == VK_PRIOR => {
                    move_selection(overlay, -(VISIBLE_ROWS as isize));
                    Some(0)
                }
                v if v == VK_RETURN => {
                    let (offline, sel) = STATE.with(|c| {
                        let s = c.borrow();
                        (s.everything_offline, s.selected)
                    });
                    if offline {
                        try_start_everything(overlay);
                    } else {
                        launch_index(overlay, sel, ctrl);
                    }
                    Some(0)
                }
                v if v == VK_ESCAPE => {
                    hide_overlay(overlay);
                    Some(0)
                }
                v if v == b'C' as u16 && ctrl => {
                    // Ctrl+Shift+C always copies the selected file (CF_HDROP).
                    // Ctrl+C copies the selected item's path only when no query text is selected.
                    let (has_hits, sel) = STATE.with(|c| {
                        let s = c.borrow();
                        (!s.hits.is_empty(), s.selected)
                    });
                    if has_hits && (shift || !edit_has_selection(hwnd)) {
                        copy_item(overlay, sel, shift);
                        Some(0)
                    } else {
                        None
                    }
                }
                v if v == b'A' as u16 && ctrl => {
                    unsafe { SendMessageW(hwnd, EM_SETSEL, 0, -1) };
                    Some(0)
                }
                v if v == b'Q' as u16 && ctrl => {
                    unsafe { PostQuitMessage(0) };
                    Some(0)
                }
                v if v == VK_BACK && ctrl => {
                    delete_prev_word(hwnd);
                    Some(0)
                }
                _ => None,
            }
        }
        WM_CHAR if matches!(wparam, 0x0D | 0x0A | 0x1B | 0x01 | 0x11 | 0x7F) => Some(0),
        WM_MOUSEWHEEL => {
            unsafe { PostMessageW(overlay, WM_MOUSEWHEEL, wparam, lparam) };
            Some(0)
        }
        _ => None,
    }
}

unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _uid_subclass: usize,
    _ref_data: usize,
) -> LRESULT {
    if msg == WM_PAINT {
        let res = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
        if unsafe { GetWindowTextLengthW(hwnd) } == 0 {
            draw_edit_placeholder(hwnd);
        }
        return res;
    }
    if let Some(res) = handle_edit_message(hwnd, msg, wparam, lparam) {
        return res;
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

fn draw_edit_placeholder(edit: HWND) {
    let hdc = unsafe { GetDC(edit) };
    if hdc.is_null() {
        return;
    }
    let mut rc = client_rect(edit);
    STATE.with(|cell| {
        let s = cell.borrow();
        let (Some(ref fonts), Some(ref labels)) = (&s.fonts, &s.labels) else {
            return;
        };
        rc.left += scale(4, s.dpi);
        unsafe {
            let old = SelectObject(hdc, fonts.edit as _);
            SetBkMode(hdc, TRANSPARENT as i32);
            SetTextColor(hdc, s.palette.text_muted);
            DrawTextW(
                hdc,
                labels.placeholder.as_ptr(),
                labels.placeholder.len() as i32,
                &mut rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(hdc, old);
        }
    });
    unsafe { ReleaseDC(edit, hdc) };
}

fn handle_ipc_reply(query_id: u32, bytes: &[u8]) {
    if let Ok(reply) = everything::parse_reply(bytes) {
        let overlay = STATE.with(|cell| {
            let mut s = cell.borrow_mut();
            if s.query_id != query_id {
                return null_mut();
            }
            s.everything_offline = false;
            s.starting_everything = false;
            s.total_items = reply.total_items;
            s.hits = reply.hits;
            s.selected = 0;
            s.scroll = 0;
            s.hover = None;
            rebuild_footer_label(&mut s);
            s.hwnd
        });
        if !overlay.is_null() {
            unsafe { KillTimer(overlay, TIMER_RETRY_EV) };
            resize_to_content(overlay);
        }
    }
}

unsafe extern "system" fn ipc_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_COPYDATA && lparam != 0 {
        let (qid, slice) = unsafe {
            let cds = &*(lparam as *const COPYDATASTRUCT);
            let slice = if !cds.lpData.is_null() && cds.cbData > 0 {
                Some(std::slice::from_raw_parts(
                    cds.lpData as *const u8,
                    cds.cbData as usize,
                ))
            } else {
                None
            };
            (cds.dwData as u32, slice)
        };
        if let Some(bytes) = slice {
            handle_ipc_reply(qid, bytes);
        }
        return 1;
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn paint_overlay(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    let rc = client_rect(hwnd);
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;

    if w > 0 && h > 0 {
        STATE.with(|cell| {
            let mut s = cell.borrow_mut();
            let s = &mut *s;
            let dpi = s.dpi;
            let pal = s.palette;
            if s.fonts.is_none() || s.brushes.is_none() || s.labels.is_none() {
                return;
            }
            // Resolve real Shell icons for visible rows before borrowing immutable paint resources.
            let mut row_icons = [null_mut(); VISIBLE_ROWS];
            let shown = s.hits.len().min(VISIBLE_ROWS);
            for (slot, hit) in row_icons
                .iter_mut()
                .zip(s.hits.iter().skip(s.scroll))
                .take(shown)
            {
                *slot = s.icons.icon_for(&hit.full_path_z, hit.is_folder);
            }

            let mut canvas = s.backbuffer.canvas(hdc, w, h);
            let fonts = s.fonts.as_ref().unwrap();
            let br = s.brushes.as_ref().unwrap();
            let labels = s.labels.as_ref().unwrap();

            // 1. Fill DIB with exact theme RGB so ClearType anti-aliasing blends cleanly.
            canvas.clear_solid(pal.bg);

            // 2. Search icon (magnifying glass U+E721)
            let bar_h = scale(SEARCH_BAR_HEIGHT, dpi);
            canvas.set_font(fonts.icon_search);
            canvas.set_text_color(pal.accent);
            canvas.draw_text(
                &[0xE721],
                RECT {
                    left: scale(SEARCH_ICON_LEFT, dpi),
                    top: 0,
                    right: scale(SEARCH_EDIT_LEFT - 6, dpi),
                    bottom: bar_h,
                },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );

            // 3. Clear button (×) when query is non-empty
            if !s.query_w.is_empty() {
                let cr = clear_button_rect(w, dpi);
                if s.hover_clear {
                    canvas.fill_round_rect(
                        cr.left,
                        cr.top,
                        cr.right,
                        cr.bottom,
                        scale(14, dpi),
                        br.row_hover,
                        br.null_pen,
                    );
                }
                canvas.set_font(fonts.icon_clear);
                canvas.set_text_color(if s.hover_clear {
                    pal.text_primary
                } else {
                    pal.text_muted
                });
                canvas.draw_text(&[0xE711], cr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }

            // Track icon positions so we draw 32-bit RGBA Shell icons AFTER `finalize_acrylic_alpha`.
            let list_top = bar_h + 1 + scale(LIST_PAD_Y, dpi);
            let row_h = scale(ROW_HEIGHT, dpi);
            let margin_x = scale(ROW_MARGIN_X, dpi);
            let icon_sz = scale(ROW_ICON_SIZE, dpi);
            let mut draw_shell_icons = false;

            // 4. Expanded area (divider + status or results + footer)
            if h > bar_h {
                canvas.fill_rect(
                    RECT {
                        left: scale(12, dpi),
                        top: bar_h,
                        right: w - scale(12, dpi),
                        bottom: bar_h + 1,
                    },
                    br.divider,
                );

                if s.everything_offline {
                    canvas.set_font(fonts.name);
                    canvas.set_text_color(if s.starting_everything {
                        pal.accent
                    } else {
                        pal.folder_icon
                    });
                    let msg: &[u16] = if s.starting_everything {
                        &labels.starting_ev
                    } else {
                        &labels.offline
                    };
                    canvas.draw_text(
                        msg,
                        RECT {
                            left: scale(20, dpi),
                            top: bar_h + 1,
                            right: w - scale(20, dpi),
                            bottom: h,
                        },
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                } else if s.hits.is_empty() {
                    canvas.set_font(fonts.name);
                    canvas.set_text_color(pal.text_muted);
                    canvas.draw_text(
                        &s.footer_w,
                        RECT {
                            left: scale(20, dpi),
                            top: bar_h + 1,
                            right: w - scale(20, dpi),
                            bottom: h,
                        },
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                } else {
                    draw_shell_icons = true;
                    let rad = scale(ROW_RADIUS, dpi) * 2;
                    let has_scroll = s.hits.len() > VISIBLE_ROWS;
                    let right_edge = w - margin_x - if has_scroll { scale(8, dpi) } else { 0 };

                    for i in 0..shown {
                        let idx = s.scroll + i;
                        let Some(hit) = s.hits.get(idx) else {
                            break;
                        };
                        let top = list_top + (i as i32) * row_h;
                        let bottom = top + row_h;

                        let is_sel = idx == s.selected;
                        let is_hov = s.hover == Some(idx);
                        if is_sel || is_hov {
                            canvas.fill_round_rect(
                                margin_x,
                                top + 1,
                                right_edge,
                                bottom - 1,
                                rad,
                                if is_sel { br.row_selected } else { br.row_hover },
                                br.null_pen,
                            );
                            if is_sel {
                                let pill_w = scale(3, dpi).max(2);
                                let pill_pad = scale(11, dpi);
                                canvas.fill_round_rect(
                                    margin_x + scale(2, dpi),
                                    top + pill_pad,
                                    margin_x + scale(2, dpi) + pill_w,
                                    bottom - pill_pad,
                                    pill_w,
                                    br.accent,
                                    br.null_pen,
                                );
                            }
                        }

                        // Fallback glyph only if Shell icon was null.
                        if row_icons[i].is_null() {
                            canvas.set_font(fonts.icon_item);
                            canvas.set_text_color(if hit.is_folder {
                                pal.folder_icon
                            } else {
                                pal.file_icon
                            });
                            canvas.draw_text(
                                &[if hit.is_folder { 0xE8B7 } else { 0xE8A5 }],
                                RECT {
                                    left: margin_x + scale(12, dpi),
                                    top,
                                    right: margin_x + scale(40, dpi),
                                    bottom,
                                },
                                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                            );
                        }

                        // Right-aligned size & date metadata (`1,4 MB · 14:20`)
                        let meta_right = right_edge - scale(14, dpi);
                        let meta_reserve = if !hit.meta.is_empty() {
                            canvas.set_font(fonts.path);
                            let mw = canvas.measure_width(&hit.meta);
                            canvas.set_text_color(pal.text_muted);
                            canvas.draw_text(
                                &hit.meta,
                                RECT {
                                    left: meta_right - mw - scale(4, dpi),
                                    top,
                                    right: meta_right,
                                    bottom,
                                },
                                DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                            );
                            mw + scale(16, dpi)
                        } else {
                            0
                        };

                        // Filename (multi-span with bold match highlights)
                        let text_left = margin_x + scale(46, dpi);
                        let text_right = (meta_right - meta_reserve).max(text_left + scale(80, dpi));
                        let name_top = top + scale(6, dpi);
                        let name_bottom = top + scale(29, dpi);
                        let mut cur_x = text_left;

                        for span in &hit.spans {
                            if cur_x >= text_right || span.text.is_empty() {
                                continue;
                            }
                            canvas.set_font(if span.bold { fonts.name_bold } else { fonts.name });
                            canvas.set_text_color(if span.bold {
                                pal.text_highlight
                            } else {
                                pal.text_primary
                            });
                            let span_w = canvas.measure_width(&span.text);
                            canvas.draw_text(
                                &span.text,
                                RECT {
                                    left: cur_x,
                                    top: name_top,
                                    right: text_right,
                                    bottom: name_bottom,
                                },
                                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                            );
                            cur_x += span_w;
                        }

                        // Directory path
                        canvas.set_font(fonts.path);
                        canvas.set_text_color(pal.text_secondary);
                        let path_slice: &[u16] = if hit.path.is_empty() {
                            hit.full_path_z.strip_suffix(&[0]).unwrap_or(&hit.full_path_z)
                        } else {
                            &hit.path
                        };
                        canvas.draw_text(
                            path_slice,
                            RECT {
                                left: text_left,
                                top: top + scale(29, dpi),
                                right: text_right,
                                bottom: bottom - scale(4, dpi),
                            },
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_PATH_ELLIPSIS | DT_NOPREFIX,
                        );
                    }

                    // Thin scrollbar thumb
                    if has_scroll {
                        let track_top = list_top + scale(4, dpi);
                        let track_h = (shown as i32) * row_h - scale(8, dpi);
                        let total = s.hits.len() as i32;
                        let thumb_h = ((track_h as i64 * shown as i64) / total as i64)
                            .max(scale(24, dpi) as i64) as i32;
                        let max_scroll = (s.hits.len() - VISIBLE_ROWS) as i64;
                        let thumb_top = track_top
                            + (((track_h - thumb_h) as i64 * s.scroll as i64) / max_scroll.max(1))
                                as i32;
                        let sb_w = scale(4, dpi).max(3);
                        let sb_right = w - scale(4, dpi);
                        canvas.fill_round_rect(
                            sb_right - sb_w,
                            thumb_top,
                            sb_right,
                            thumb_top + thumb_h,
                            sb_w,
                            br.scrollbar,
                            br.null_pen,
                        );
                    }

                    // Footer divider + footer bar (with optional clipboard toast)
                    let footer_top = h - scale(FOOTER_HEIGHT, dpi);
                    canvas.fill_rect(
                        RECT {
                            left: scale(12, dpi),
                            top: footer_top,
                            right: w - scale(12, dpi),
                            bottom: footer_top + 1,
                        },
                        br.divider,
                    );
                    canvas.set_font(fonts.footer);
                    let (left_text, left_color): (&[u16], COLORREF) = match s.toast {
                        ToastKind::PathCopied => (&labels.toast_path, pal.accent),
                        ToastKind::FileCopied => (&labels.toast_file, pal.accent),
                        ToastKind::None => (&s.footer_w, pal.text_muted),
                    };
                    canvas.set_text_color(left_color);
                    canvas.draw_text(
                        left_text,
                        RECT {
                            left: scale(18, dpi),
                            top: footer_top + 1,
                            right: w / 2,
                            bottom: h,
                        },
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                    canvas.set_text_color(pal.text_muted);
                    canvas.draw_text(
                        &labels.hints,
                        RECT {
                            left: w / 3,
                            top: footer_top + 1,
                            right: w - scale(18, dpi),
                            bottom: h,
                        },
                        DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                }
            }

            // 5. Convert DIB to smooth frosted-glass premultiplied BGRA (no ClearType halos!)
            //    and cut out the exact EDIT rect so EDIT (LWA_ALPHA = GLASS_ALPHA) composites
            //    once instead of twice — 100% seamless glass across the entire search bar.
            canvas.finalize_glass_alpha(pal.bg);
            canvas.clear_transparent_rect(s.edit_rect);

            // 6. Draw 32-bit RGBA Shell icons AFTER alpha finalization so they blend smoothly.
            if draw_shell_icons {
                let icon_x = margin_x + scale(14, dpi);
                for (i, &hicon) in row_icons.iter().take(shown).enumerate() {
                    if !hicon.is_null() {
                        let top = list_top + (i as i32) * row_h;
                        let icon_y = top + (row_h - icon_sz) / 2;
                        canvas.draw_icon(hicon, icon_x, icon_y, icon_sz);
                    }
                }
            }

            canvas.blit_to(hdc, w, h);
        });
    }

    unsafe { EndPaint(hwnd, &mut ps) };
}

fn handle_overlay_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    match msg {
        WM_CREATE => {
            let edit_cls = to_wide("EDIT");
            let empty = to_wide("");
            let edit = unsafe {
                let hinst = GetModuleHandleW(null()) as HINSTANCE;
                let edit = CreateWindowExW(
                    WS_EX_LAYERED,
                    edit_cls.as_ptr(),
                    empty.as_ptr(),
                    WS_CHILD | WS_VISIBLE | ES_LEFT as u32 | ES_AUTOHSCROLL as u32,
                    SEARCH_EDIT_LEFT,
                    13,
                    OVERLAY_WIDTH - SEARCH_EDIT_LEFT - 18,
                    32,
                    hwnd,
                    ID_EDIT as _,
                    hinst,
                    null_mut(),
                );
                // Uniform glass opacity matching `finalize_glass_alpha` (zero seam, crisp ClearType!).
                if !edit.is_null() {
                    SetLayeredWindowAttributes(edit, 0, GLASS_ALPHA, LWA_ALPHA);
                    SetWindowSubclass(edit, Some(edit_subclass_proc), 1, 0);
                }
                edit
            };

            STATE.with(|cell| {
                let mut s = cell.borrow_mut();
                s.hwnd = hwnd;
                s.edit_hwnd = edit;
            });
            set_dpi(hwnd, 96);
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        WM_PAINT => {
            paint_overlay(hwnd);
            Some(0)
        }
        WM_SIZE => {
            layout_edit(hwnd);
            Some(0)
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam & 0xFFFF) as u32;
            if new_dpi > 0 {
                set_dpi(hwnd, new_dpi);
                resize_to_content(hwnd);
            }
            Some(0)
        }
        WM_SETTINGCHANGE => {
            refresh_theme(hwnd);
            Some(0)
        }
        WM_HOTKEY => {
            if wparam as i32 == HOTKEY_ID {
                toggle_overlay(hwnd);
            }
            Some(0)
        }
        WM_APP_TOGGLE => {
            toggle_overlay(hwnd);
            Some(0)
        }
        WM_TIMER => {
            if wparam == TIMER_TOAST {
                unsafe { KillTimer(hwnd, TIMER_TOAST) };
                STATE.with(|c| c.borrow_mut().toast = ToastKind::None);
                invalidate(hwnd);
            } else if wparam == TIMER_RETRY_EV {
                let online = IPC_CLIENT.with(|c| c.borrow_mut().is_everything_online());
                if online {
                    unsafe { KillTimer(hwnd, TIMER_RETRY_EV) };
                    STATE.with(|c| {
                        let mut s = c.borrow_mut();
                        s.starting_everything = false;
                        s.everything_offline = false;
                    });
                    send_current_query(hwnd);
                } else {
                    let done = STATE.with(|c| {
                        let mut s = c.borrow_mut();
                        s.ev_retries_left = s.ev_retries_left.saturating_sub(1);
                        if s.ev_retries_left == 0 {
                            s.starting_everything = false;
                            true
                        } else {
                            false
                        }
                    });
                    if done {
                        unsafe { KillTimer(hwnd, TIMER_RETRY_EV) };
                        invalidate(hwnd);
                    }
                }
            }
            Some(0)
        }
        WM_ACTIVATE => {
            let active = (wparam & 0xFFFF) as u32;
            if active == WA_INACTIVE && !STATE.with(|c| c.borrow().in_menu) {
                hide_overlay(hwnd);
            }
            Some(0)
        }
        WM_CTLCOLOREDIT => {
            let hdc = wparam as HDC;
            let (fg, bg, brush) = STATE.with(|cell| {
                let s = cell.borrow();
                let b = s.brushes.as_ref().map(|b| b.bg as LRESULT).unwrap_or(0);
                (s.palette.text_primary, s.palette.bg, b)
            });
            unsafe {
                SetTextColor(hdc, fg);
                SetBkColor(hdc, bg);
            }
            Some(brush)
        }
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as usize;
            let code = ((wparam >> 16) & 0xFFFF) as u32;
            if id == ID_EDIT && code == EN_CHANGE {
                let (suppress, edit) = STATE.with(|c| {
                    let s = c.borrow();
                    (s.suppress_change, s.edit_hwnd)
                });
                if !suppress && !edit.is_null() {
                    trigger_query_from_edit(hwnd, edit);
                }
            }
            Some(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let rc = client_rect(hwnd);
            let w = rc.right - rc.left;

            let (need_track, changed) = STATE.with(|cell| {
                let mut s = cell.borrow_mut();
                let need_track = !s.tracking_mouse;
                s.tracking_mouse = true;

                let new_hover_clear =
                    !s.query_w.is_empty() && pt_in_rect(x, y, clear_button_rect(w, s.dpi));
                let new_hover = hit_test_row(y, s.dpi, s.scroll, s.hits.len());

                let changed = new_hover != s.hover || new_hover_clear != s.hover_clear;
                s.hover = new_hover;
                s.hover_clear = new_hover_clear;
                (need_track, changed)
            });

            if need_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe { TrackMouseEvent(&mut tme) };
            }
            if changed {
                invalidate(hwnd);
            }
            Some(0)
        }
        WM_MOUSELEAVE => {
            let changed = STATE.with(|cell| {
                let mut s = cell.borrow_mut();
                s.tracking_mouse = false;
                let changed = s.hover.is_some() || s.hover_clear;
                s.hover = None;
                s.hover_clear = false;
                changed
            });
            if changed {
                invalidate(hwnd);
            }
            Some(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let rc = client_rect(hwnd);
            let w = rc.right - rc.left;

            let (clicked_clear, clicked_offline, clicked_row, edit_hwnd) = STATE.with(|cell| {
                let s = cell.borrow();
                let clear = !s.query_w.is_empty() && pt_in_rect(x, y, clear_button_rect(w, s.dpi));
                let bar_h = scale(SEARCH_BAR_HEIGHT, s.dpi);
                let offline_hit = s.everything_offline && y > bar_h;
                let row = hit_test_row(y, s.dpi, s.scroll, s.hits.len());
                (clear, offline_hit, row, s.edit_hwnd)
            });

            if clicked_clear {
                clear_query(hwnd);
                if !edit_hwnd.is_null() {
                    unsafe { SetFocus(edit_hwnd) };
                }
            } else if clicked_offline {
                try_start_everything(hwnd);
                if !edit_hwnd.is_null() {
                    unsafe { SetFocus(edit_hwnd) };
                }
            } else if let Some(idx) = clicked_row {
                launch_index(hwnd, idx, is_key_down(VK_CONTROL));
            } else if !edit_hwnd.is_null() {
                unsafe { SetFocus(edit_hwnd) };
            }
            Some(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) & 0xFFFF) as i16 as i32;
            if delta != 0 {
                scroll_list(hwnd, if delta > 0 { -3 } else { 3 });
            }
            Some(0)
        }
        WM_CONTEXTMENU => {
            let mut pt = POINT {
                x: (lparam & 0xFFFF) as i16 as i32,
                y: ((lparam >> 16) & 0xFFFF) as i16 as i32,
            };
            unsafe { ScreenToClient(hwnd, &mut pt) };
            let row = STATE.with(|cell| {
                let s = cell.borrow();
                hit_test_row(pt.y, s.dpi, s.scroll, s.hits.len())
            });
            show_context_menu(hwnd, row);
            Some(0)
        }
        WM_DESTROY => {
            unsafe {
                KillTimer(hwnd, TIMER_TOAST);
                KillTimer(hwnd, TIMER_RETRY_EV);
            }
            STATE.with(|cell| {
                let mut s = cell.borrow_mut();
                s.backbuffer.release();
                s.icons = IconCache::default();
                s.fonts = None;
                s.brushes = None;
            });
            unsafe { PostQuitMessage(0) };
            Some(0)
        }
        _ => None,
    }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if let Some(res) = handle_overlay_message(hwnd, msg, wparam, lparam) {
        return res;
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
