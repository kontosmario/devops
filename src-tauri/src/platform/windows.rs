//! Windows implementation of platform hardening.
//!
//! Real implementations filled in across Phases 3-5. This file provides
//! the API surface so `lib.rs` compiles on Windows from Phase 2 onward.

use tauri::{AppHandle, Webview, Window};

mod stealth;
mod shortcuts;
mod capslock;
mod version;
mod opacity;
mod cursor;
mod syscursor;

pub use shortcuts::hyper_label;

/// Returns true if Listen Mode can run. Gated on Win10 build 19041+
/// because that's where `WDA_EXCLUDEFROMCAPTURE` (stealth) landed — without
/// stealth, Listen Mode would reveal the overlay during the meeting it's
/// transcribing.
pub fn listen_supported() -> bool {
    version::build_number() >= 19041
}

/// Main overlay hardening: TOPMOST + hide from capture (`WDA_EXCLUDEFROMCAPTURE`)
/// + hide from Alt+Tab (`WS_EX_TOOLWINDOW`) + cursor lock to arrow.
pub fn harden_window(window: &Window) {
    stealth::harden(window);
    cursor::install_cursor_lock(window);
}

/// Same surface as macOS; the `level` parameter is ignored on Windows
/// (no per-window level hierarchy — just topmost-or-not). Kept for API
/// parity even when `lib.rs` doesn't currently call it on this platform.
#[allow(dead_code)]
pub fn harden_window_at_level(window: &Window, _level: i64) {
    stealth::harden(window);
}

/// WebviewWindow variant for popups and the config window. Pulls the HWND
/// off the webview-window and applies the same stealth + cursor treatment.
pub fn harden_webview_window_at_level(window: &tauri::WebviewWindow, _level: i64) {
    stealth::harden_webview_window(window);
    cursor::install_cursor_lock_webview(window);
}

/// WebView2 (Chromium) doesn't have WKWebView's white-flash problem.
/// The CSS body background paints before navigation completes.
pub fn paint_webview_dark(_wv: &Webview) {}

/// Force the cursor to never change shape. Combines:
///  - the 60 Hz arrow re-assert timer (catches in-process windows)
///  - SYSTEM cursor replacement (the only thing that beats WebView2's
///    out-of-process content cursor — swaps the OS cursor bitmaps so I-beam
///    / hand / resize all render as the arrow). Restored on exit via
///    `restore_system_cursors`.
pub fn install_cursor_keeper() {
    cursor::install_cursor_timer();
    syscursor::force_arrow();
}

/// Restore the user's real system cursors. Call on app exit.
pub fn restore_system_cursors() {
    syscursor::restore();
}

/// Low-level keyboard hook that swallows Caps Lock when stealth is on.
pub fn set_capslock_disabled(disabled: bool) {
    capslock::set_disabled(disabled);
}

/// Windows has no Dock. `skip_taskbar` on each WindowBuilder handles
/// taskbar hiding; this is just a no-op for API parity.
pub fn set_activation_accessory(_app: &AppHandle) {}

/// Sets uniform window opacity via WS_EX_LAYERED + SetLayeredWindowAttributes.
/// Affects the entire HWND including all child webviews.
pub fn set_webview_window_opacity(window: &tauri::WebviewWindow, alpha: f64) {
    opacity::set_webview_window_opacity(window, alpha);
}

/// Same surface as `set_webview_window_opacity` but for plain `Window` —
/// needed because the main overlay is built as `Window + add_child(Webview)`
/// and `app.webview_windows()` doesn't enumerate it.
pub fn set_window_opacity(window: &Window, alpha: f64) {
    opacity::set_window_opacity(window, alpha);
}
