//! Uniform window opacity via WS_EX_LAYERED + SetLayeredWindowAttributes.
//!
//! WebView2 + LWA_ALPHA is supported (unlike LWA_COLORKEY which can blank
//! the webview surface).
//!
//! Critical regression we hit: leaving WS_EX_LAYERED *always* on (even at
//! alpha=1.0) interacts badly with `WDA_EXCLUDEFROMCAPTURE` — modern Windows
//! capture pipelines (WGC used by Teams/Zoom/Meet) render a BLACK RECTANGLE
//! where the layered window sits instead of skipping it. The window is
//! "captured" but its layered surface composes to black. So we treat the
//! layered style as a *temporary* mode: turn it on only when the user wants
//! < 100% opacity, and turn it OFF (remove the bit + reset) when returning
//! to 100%. This way, in the common case (full opacity), the window stays
//! non-layered and WDA_EXCLUDEFROMCAPTURE behaves correctly (truly hidden).

use tauri::{WebviewWindow, Window};
use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongPtrW, SetLayeredWindowAttributes, SetWindowLongPtrW,
    GWL_EXSTYLE, LWA_ALPHA, WS_EX_LAYERED,
};

pub fn set_webview_window_opacity(window: &WebviewWindow, alpha: f64) {
    let Ok(tauri_hwnd) = window.hwnd() else {
        return;
    };
    let hwnd = HWND(tauri_hwnd.0 as *mut _);
    apply_opacity(hwnd, alpha);
}

pub fn set_window_opacity(window: &Window, alpha: f64) {
    let Ok(tauri_hwnd) = window.hwnd() else {
        return;
    };
    let hwnd = HWND(tauri_hwnd.0 as *mut _);
    apply_opacity(hwnd, alpha);
}

fn apply_opacity(hwnd: HWND, alpha: f64) {
    let clamped = alpha.clamp(0.05, 1.0);
    let alpha_byte = (clamped * 255.0).round() as u8;
    let layered_bit = WS_EX_LAYERED.0 as isize;

    unsafe {
        let cur = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let is_layered = cur & layered_bit != 0;

        // Full opacity → strip WS_EX_LAYERED so the screen-capture pipeline
        // sees a normal window (and WDA_EXCLUDEFROMCAPTURE truly hides it,
        // instead of composing it as a black rect).
        if (alpha_byte as i32) >= 255 {
            if is_layered {
                let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, cur & !layered_bit);
            }
            return;
        }

        // Partial opacity → ensure WS_EX_LAYERED is set, then set the alpha.
        if !is_layered {
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, cur | layered_bit);
        }
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha_byte, LWA_ALPHA);
    }
}
