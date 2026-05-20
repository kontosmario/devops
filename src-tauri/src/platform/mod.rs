//! Cross-platform OS hardening abstraction.
//!
//! Each platform implements the same API surface so `lib.rs` stays clean of
//! `#[cfg]` blocks. New platforms fall back to no-op stubs at the bottom.

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
use tauri::{Webview, Window};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::*;

// Fallback no-op stubs for platforms we don't target (Linux dev hosts).
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn harden_window(_w: &Window) {}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn harden_window_at_level(_w: &Window, _level: i64) {}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn harden_webview_window_at_level(_w: &tauri::WebviewWindow, _level: i64) {}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn paint_webview_dark(_wv: &Webview) {}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn install_cursor_keeper() {}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn set_capslock_disabled(_disabled: bool) {}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn listen_supported() -> bool { false }
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn set_activation_accessory(_app: &tauri::AppHandle) {}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn hyper_label() -> &'static str { "Ctrl+Alt+Shift" }
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn set_webview_window_opacity(_w: &tauri::WebviewWindow, _alpha: f64) {}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn set_window_opacity(_w: &Window, _alpha: f64) {}

// `restore_system_cursors` is Windows-only (system cursor swap). macOS and
// other platforms never replace the system cursor, so no restore is needed —
// but lib.rs only calls it under `#[cfg(target_os = "windows")]`, so no stub
// is required here.
