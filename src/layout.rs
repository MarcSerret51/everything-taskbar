//! Layout constants in logical pixels (96 DPI). Scaled at runtime by monitor DPI.

pub const OVERLAY_WIDTH: i32 = 680;
pub const SEARCH_BAR_HEIGHT: i32 = 58;
pub const SEARCH_ICON_LEFT: i32 = 18;
pub const SEARCH_EDIT_LEFT: i32 = 54;
pub const SEARCH_EDIT_RIGHT_PAD: i32 = 46;
pub const CLEAR_BTN_SIZE: i32 = 28;

pub const LIST_PAD_Y: i32 = 6;
pub const ROW_HEIGHT: i32 = 52;
pub const ROW_ICON_SIZE: i32 = 24;
pub const ROW_MARGIN_X: i32 = 8;
pub const ROW_RADIUS: i32 = 6;
pub const VISIBLE_ROWS: usize = 10;
pub const FOOTER_HEIGHT: i32 = 30;

pub const MAX_RESULTS: u32 = 50;
pub const TOP_OFFSET_PERCENT: i32 = 22;

pub fn scale(px: i32, dpi: u32) -> i32 {
    (((px as i64 * dpi as i64) + 48) / 96) as i32
}
