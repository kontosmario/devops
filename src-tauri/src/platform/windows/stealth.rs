//! Window stealth: HWND_TOPMOST + SetWindowDisplayAffinity + WS_EX_TOOLWINDOW.
//!
//! Three pieces:
//! 1. `SetWindowDisplayAffinity` with `WDA_EXCLUDEFROMCAPTURE` (Win10 19041+)
//!    or `WDA_MONITOR` fallback — hides the window from screen capture
//!    (Teams/Meet/Zoom share, OBS Display Capture, Snip, etc).
//! 2. `SetWindowPos(HWND_TOPMOST, ...)` — keeps the overlay above the meeting
//!    UI. Closest Windows analog to macOS `NSScreenSaverWindowLevel`.
//! 3. `WS_EX_TOOLWINDOW` extended style — removes the window from the
//!    Alt+Tab switcher.
//!
//! All errors are swallowed: a partial hardening is still better than a
//! crashed overlay. Per-step failures will manifest as visible-on-share
//! windows, which is acceptable degradation.

use tauri::{WebviewWindow, Window};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    SetWindowDisplayAffinity, SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, WINDOW_DISPLAY_AFFINITY,
};

// Constants from WinUser.h. The `windows` 0.58 crate exposes
// `WDA_EXCLUDEFROMCAPTURE`/`WDA_MONITOR` as `WINDOW_DISPLAY_AFFINITY(u32)`
// newtypes; we spell them out explicitly to be robust against feature-flag
// surface changes.
const WDA_MONITOR: WINDOW_DISPLAY_AFFINITY = WINDOW_DISPLAY_AFFINITY(0x1);
const WDA_EXCLUDEFROMCAPTURE: WINDOW_DISPLAY_AFFINITY = WINDOW_DISPLAY_AFFINITY(0x11);

/// Build number where `WDA_EXCLUDEFROMCAPTURE` was introduced
/// (Win10 2004 / May 2020 Update).
const EXCLUDE_FROM_CAPTURE_MIN_BUILD: u32 = 19041;

pub fn harden(window: &Window) {
    if let Ok(tauri_hwnd) = window.hwnd() {
        // Tauri depends on a different `windows` minor than we do (0.61 vs
        // 0.58). In both, `HWND` is a transparent newtype wrapping
        // `*mut c_void`, so we bridge by re-wrapping the raw pointer.
        apply_hwnd_hardening(HWND(tauri_hwnd.0 as *mut _));
    }
}

pub fn harden_webview_window(window: &WebviewWindow) {
    if let Ok(tauri_hwnd) = window.hwnd() {
        apply_hwnd_hardening(HWND(tauri_hwnd.0 as *mut _));
    }
}

fn apply_hwnd_hardening(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }

    // SAFETY: `hwnd` came from Tauri's window handle and is non-null after the
    // guard above. All Win32 calls are documented thread-safe and tolerate
    // non-foreground windows. We don't touch extended styles — Tauri's
    // `.skip_taskbar(true)` already applies WS_EX_TOOLWINDOW, and stacking
    // our own style change on top of WebView2's window class has been
    // observed to wedge the renderer on Windows 10/11.
    //
    // Affinity fallback: EXCLUDEFROMCAPTURE → MONITOR → give up. Per
    // learn.microsoft.com/.../nf-winuser-setwindowdisplayaffinity there's a
    // subset of Win11 machines that reject both with COMException. All
    // failures are swallowed because failed hardening is non-fatal — the
    // user gets a visible-on-screen-share overlay instead of a crash.
    unsafe {
        let primary = if crate::platform::windows::version::build_number()
            >= EXCLUDE_FROM_CAPTURE_MIN_BUILD
        {
            WDA_EXCLUDEFROMCAPTURE
        } else {
            WDA_MONITOR
        };

        if SetWindowDisplayAffinity(hwnd, primary).is_err()
            && primary == WDA_EXCLUDEFROMCAPTURE
        {
            let _ = SetWindowDisplayAffinity(hwnd, WDA_MONITOR);
        }

        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}
