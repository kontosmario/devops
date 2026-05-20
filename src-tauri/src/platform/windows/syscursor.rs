//! Nuclear-option cursor lock: replace the SYSTEM cursor IMAGES so I-beam /
//! hand / etc. all render as the arrow.
//!
//! Why this and not CSS / WM_SETCURSOR / subclassing: WebView2 hosts page
//! content in a CHILD HWND owned by the `msedgewebview2.exe` process. The
//! cursor over that content is set by THAT process via a direct `SetCursor()`
//! call, decided by the (also out-of-process) renderer. From our process we
//! cannot subclass that HWND, cannot hook its SetCursor, and CSS only works
//! when our injected rule wins the cascade in every (possibly closed) shadow
//! root — which is fragile. `SetSystemCursor` sidesteps all of it: it swaps
//! the OS-level cursor bitmap for a given cursor ID, so whatever cursor any
//! process *requests*, the IMAGE shown is the arrow.
//!
//! TRADE-OFF: this is global. While active, every app shows the arrow where
//! it would normally show I-beam/hand. We restore the user's real cursors
//! via SystemParametersInfo(SPI_SETCURSORS) on app exit. A hard crash would
//! leave the arrow-only state until next logon (recoverable, not dangerous).

use windows::Win32::UI::WindowsAndMessaging::{
    CopyIcon, LoadCursorW, SetSystemCursor, SystemParametersInfoW, HCURSOR, HICON, IDC_ARROW,
    OCR_APPSTARTING, OCR_CROSS, OCR_HAND, OCR_IBEAM, OCR_NO, OCR_SIZEALL, OCR_SIZENESW,
    OCR_SIZENS, OCR_SIZENWSE, OCR_SIZEWE, OCR_UP, SPI_SETCURSORS, SYSTEM_CURSOR_ID,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

/// Replace every "shape-changing" system cursor with the arrow bitmap.
/// Idempotent — safe to call more than once.
pub fn force_arrow() {
    // Every cursor a web page / native control might switch to. We leave
    // OCR_NORMAL alone (it's already the arrow) and OCR_WAIT alone (the busy
    // spinner is a useful global signal we don't want to mask).
    const TARGETS: &[u32] = &[
        OCR_IBEAM.0,       // text
        OCR_HAND.0,        // link / clickable
        OCR_APPSTARTING.0, // arrow+spinner
        OCR_CROSS.0,       // crosshair
        OCR_UP.0,          // vertical arrow
        OCR_NO.0,          // not-allowed
        OCR_SIZEALL.0,     // move
        OCR_SIZENESW.0,    // diagonal resize
        OCR_SIZENS.0,      // vertical resize
        OCR_SIZENWSE.0,    // diagonal resize
        OCR_SIZEWE.0,      // horizontal resize
    ];

    unsafe {
        let Ok(arrow) = LoadCursorW(None, IDC_ARROW) else {
            return;
        };
        let arrow_icon = HICON(arrow.0);
        for &id in TARGETS {
            // SetSystemCursor takes ownership of the handle it's given, so we
            // hand it a fresh copy each time (otherwise the second call gets a
            // destroyed handle).
            if let Ok(copy) = CopyIcon(arrow_icon) {
                let _ = SetSystemCursor(HCURSOR(copy.0), SYSTEM_CURSOR_ID(id));
            }
        }
    }
}

/// Restore the user's real system cursors from the registry. Call on exit.
pub fn restore() {
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_SETCURSORS,
            0,
            None,
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
}
