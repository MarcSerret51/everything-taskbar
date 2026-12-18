# everything-taskbar

Tiny native Windows 11 quick-search launcher written in Rust (~172 KiB single binary, < 0.5 MB idle RAM) powered by the running [voidtools Everything](https://www.voidtools.com/) 1.4 instance over its official `WM_COPYDATA` IPC v2 protocol — no custom indexer, no external DLLs, no runtime dependencies.

## Features

- **Instant Everything search:** zero-debounce UTF-16 IPC v2 (`EVERYTHING_IPC_COPYDATA_QUERY2W`) with bold match highlights, file size & modified date metadata, and real Windows Shell file/folder/app icons.
- **Spotlight / Raycast-style centered overlay:** Windows 11 Acrylic translucent backdrop (`DWMSBT_TRANSIENTWINDOW`), Per-Monitor v2 DPI scaling, native rounded corners, and automatic light/dark theme detection.
- **Auto-start Everything:** if Everything isn't running, press `Enter` (or click the status banner) to launch `Everything.exe -startup` silently in the background and auto-resume your query.
- **Trigger anywhere:** global **`Alt+Space`** hotkey and/or single-click toggle when pinned to the Windows taskbar (single-instance mutex).
- **Minimal footprint:** ~172 KiB release binary, zero allocations per paint frame, ~0.2 MB working set when idle.
- **Keyboard-first:**
  - `Alt+Space` — toggle search overlay
  - `↑` / `↓` / `PgUp` / `PgDn` / mouse wheel — navigate results
  - `Enter` (or click) — open file or folder
  - `Ctrl+Enter` (or `Ctrl+click`) — reveal in File Explorer (`/select`)
  - `Ctrl+C` — copy full path (when no search text is selected)
  - `Ctrl+Shift+C` — copy file to clipboard (`CF_HDROP`, paste directly anywhere)
  - `Alt+Enter` — open Windows Properties dialog
  - `Ctrl+A` / `Ctrl+Backspace` — select all / delete previous word
  - `Esc` or click outside — hide
  - `Ctrl+Q` or right-click → *Sortir* — quit

## Requirements

- Windows 11 (or Windows 10)
- [Everything 1.4](https://www.voidtools.com/) running in the background with IPC enabled (default)
- Rust (`stable-x86_64-pc-windows-msvc`) + Visual Studio Build Tools to build from source

## Build & Run

```powershell
# Run unit tests
cargo test

# Live IPC smoke test against running Everything
cargo run --example query -- "everything.exe"

# Optimized release binary (~155 KiB)
cargo build --release
.\target\release\everything-taskbar.exe

# Start silently in the background (for Windows startup)
.\target\release\everything-taskbar.exe --background
```

## Project Layout

- `src/everything.rs` — Pure-Rust Everything 1.4 IPC v2 (`QUERY2W` / `LIST2`) client & bounds-checked parser
- `src/overlay.rs` — Centered Win32 overlay window, keyboard/mouse handling, DWM styling
- `src/gdi.rs` — Safe RAII (`Drop`) wrappers for GDI fonts, brushes, backbuffer, and drawing canvas
- `src/icons.rs` — Cached real Windows Shell file/folder/app icons (`SHGetFileInfoW` + `OwnedIcon` RAII)
- `src/theme.rs` — Windows light/dark theme detection (`AppsUseLightTheme`) and palettes
- `src/launch.rs` — `ShellExecuteW` file open & Explorer `/select`
- `src/layout.rs` — Logical 96-DPI layout constants
- `build.rs` — Procedural multi-size `.ico` icon generator + Per-Monitor v2 DPI / Common Controls v6 manifest
