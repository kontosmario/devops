//! Force the cursor to always be the arrow inside the overlay HWND tree.
//!
//! CSS (`cursor: default !important` injected into every webview via
//! webview_init.js) is NOT sufficient on Windows for two reasons:
//!
//! 1. WebView2 issues low-level `SetCursor()` calls from native code for
//!    text inputs, links, scrollbars and selection drag handles — those
//!    bypass CSS entirely.
//! 2. WebView2 hosts content inside CHILD HWNDs in our process (the host
//!    control + chrome render widgets). WM_SETCURSOR is delivered directly
//!    to those child HWNDs, not bubbled up to the parent — so subclassing
//!    the parent HWND alone does nothing for cursor-over-webview-content.
//!
//! Bulletproof fix: enumerate the entire child HWND tree recursively and
//! subclass every window. Each subclass intercepts WM_SETCURSOR, forces
//! IDC_ARROW, and returns TRUE so default handlers never reset it.
//! Subclassing is idempotent against (subclass_id, proc) so re-running on
//! every harden pass is safe.

use tauri::{WebviewWindow, Window};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetCursorPos, GetWindowThreadProcessId, LoadCursorW, SetCursor, SetTimer,
    WindowFromPoint, IDC_ARROW, WM_SETCURSOR,
};

const CURSOR_SUBCLASS_ID: usize = 0x44_45_56_4F; // 'DEVO'

// 60 Hz re-assert. Chromium (WebView2) sets the content-area cursor
// asynchronously via a direct `SetCursor()` call once the out-of-process
// renderer reports the cursor type over IPC — that path does NOT go through
// WM_SETCURSOR, so the subclass below can't catch it. A high-frequency timer
// that forces IDC_ARROW whenever the pointer is over any HWND of our process
// wins back the cursor within ~16 ms of Chromium changing it.
const CURSOR_TIMER_INTERVAL_MS: u32 = 16;

/// Starts the global 60 Hz arrow re-assert timer. Idempotent-ish: calling it
/// multiple times just (re)installs a thread timer with the same TIMERPROC,
/// which Windows coalesces. Must be called on the UI thread (the one running
/// the message pump) so the WM_TIMER callback fires there and `SetCursor`
/// affects the right input queue.
pub fn install_cursor_timer() {
    unsafe {
        // hwnd = None → thread timer; the TIMERPROC runs on this thread's pump.
        let _ = SetTimer(None, 0, CURSOR_TIMER_INTERVAL_MS, Some(cursor_timer_proc));
    }
}

unsafe extern "system" fn cursor_timer_proc(_hwnd: HWND, _msg: u32, _id: usize, _time: u32) {
    let mut pt = POINT::default();
    if GetCursorPos(&mut pt).is_err() {
        return;
    }
    let under = WindowFromPoint(pt);
    if under.0.is_null() {
        return;
    }
    // Only override when the pointer is over a window owned by OUR process —
    // otherwise we'd be stomping the cursor for other apps the user alt-tabs
    // to while our overlay is up.
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(under, Some(&mut pid));
    if pid != GetCurrentProcessId() {
        return;
    }
    if let Ok(arrow) = LoadCursorW(None, PCWSTR(IDC_ARROW.0)) {
        let _ = SetCursor(arrow);
    }
}

pub fn install_cursor_lock(window: &Window) {
    if let Ok(tauri_hwnd) = window.hwnd() {
        install_on_hwnd(HWND(tauri_hwnd.0 as *mut _));
    }
}

pub fn install_cursor_lock_webview(window: &WebviewWindow) {
    if let Ok(tauri_hwnd) = window.hwnd() {
        install_on_hwnd(HWND(tauri_hwnd.0 as *mut _));
    }
}

fn install_on_hwnd(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        subclass_window(hwnd);
        // Walk the entire descendant tree. WebView2 spawns multiple child
        // HWNDs in our process (Chrome_WidgetWin_1, Intermediate D3D Window,
        // etc.) — each one needs the same subclass.
        let _ = EnumChildWindows(hwnd, Some(enum_child_subclass), LPARAM(0));
    }
}

unsafe fn subclass_window(hwnd: HWND) {
    // SetWindowSubclass is idempotent for the same (subclass_id, proc) pair —
    // a second call on the same HWND is a no-op (Microsoft docs). Safe to
    // re-run on every harden pass even after re-enumeration finds the same
    // children again.
    let _ = SetWindowSubclass(hwnd, Some(subclass_proc), CURSOR_SUBCLASS_ID, 0);
}

unsafe extern "system" fn enum_child_subclass(hwnd: HWND, _param: LPARAM) -> BOOL {
    subclass_window(hwnd);
    // Recurse into this child's descendants too. WebView2's nested chrome
    // widgets are 3-4 levels deep so a single-level EnumChildWindows would
    // miss the leaf HWNDs that actually receive WM_SETCURSOR for the page
    // content area.
    let _ = EnumChildWindows(hwnd, Some(enum_child_subclass), LPARAM(0));
    BOOL(1) // continue enumeration
}

unsafe extern "system" fn subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _ref_data: usize,
) -> LRESULT {
    if msg == WM_SETCURSOR {
        // Always force the arrow. LoadCursorW(NULL, IDC_ARROW) returns the
        // system arrow cursor — cached by the OS so calling on every event
        // is cheap. Returning 1 (TRUE) tells Windows "handled, don't run
        // DefWindowProc's default" which is what would otherwise restore
        // I-beam / hand / resize.
        if let Ok(arrow) = LoadCursorW(None, PCWSTR(IDC_ARROW.0)) {
            let _ = SetCursor(arrow);
        }
        return LRESULT(1);
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}
