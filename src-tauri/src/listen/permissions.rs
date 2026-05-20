// src-tauri/src/listen/permissions.rs
//
// Read TCC status for Microphone, ScreenCapture, and Accessibility,
// and open the corresponding System Settings panel.

#![allow(unexpected_cfgs)]

#[cfg(target_os = "macos")]
use cocoa::base::{id, nil};
#[cfg(target_os = "macos")]
use cocoa::foundation::NSString;
#[cfg(target_os = "macos")]
use objc::{class, msg_send, sel, sel_impl};

#[cfg(target_os = "macos")]
fn av_status_string(value: i64) -> &'static str {
    match value {
        0 => "not-determined",
        1 => "restricted",
        2 => "denied",
        3 => "granted",
        _ => "unsupported",
    }
}

pub fn microphone_status() -> &'static str {
    #[cfg(target_os = "macos")]
    unsafe {
        // AVMediaTypeAudio == "soun" (FourCC). Avoids pulling in AVFoundation
        // headers for a single constant.
        let cls = class!(AVCaptureDevice);
        let media: id = NSString::alloc(nil).init_str("soun");
        let s: i64 = msg_send![cls, authorizationStatusForMediaType: media];
        av_status_string(s)
    }
    #[cfg(target_os = "windows")]
    {
        // Windows desktop apps (non-MSIX) don't get gated at the OS level for
        // WASAPI capture in the same way macOS does. The user-facing "allow
        // apps to access mic" toggle in ms-settings:privacy-microphone is the
        // closest analogue and we don't have a cheap probe for it here.
        // Report "granted" so the onboarding flow doesn't false-block the user.
        "granted"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    { "unsupported" }
}

pub fn screen_capture_status() -> &'static str {
    #[cfg(target_os = "macos")]
    unsafe {
        extern "C" {
            fn CGPreflightScreenCaptureAccess() -> bool;
        }
        if CGPreflightScreenCaptureAccess() { "granted" } else { "denied" }
    }
    #[cfg(target_os = "windows")]
    {
        // Windows has no TCC equivalent for system audio loopback — apps can
        // open WASAPI loopback on the default render endpoint without prompt.
        "granted"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    { "unsupported" }
}

pub fn accessibility_status() -> &'static str {
    #[cfg(target_os = "macos")]
    unsafe {
        extern "C" {
            fn AXIsProcessTrusted() -> bool;
        }
        if AXIsProcessTrusted() { "granted" } else { "denied" }
    }
    #[cfg(target_os = "windows")]
    {
        // Win32 global hotkeys (RegisterHotKey / Tauri global-shortcut) don't
        // require Accessibility permission. Always granted.
        "granted"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    { "unsupported" }
}

pub fn open_settings(which: &str) {
    #[cfg(target_os = "macos")]
    {
        let url = match which {
            "microphone" => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
            }
            "screen" => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
            }
            "accessibility" => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
            }
            _ => return,
        };
        let _ = std::process::Command::new("open").arg(url).status();
    }
    #[cfg(target_os = "windows")]
    {
        let uri = match which {
            "microphone" => "ms-settings:privacy-microphone",
            // No direct screen-recording panel on Windows; closest is the
            // general privacy app permissions page.
            "screen" => "ms-settings:privacy",
            // No exact analogue; ease-of-access is the closest "accessibility"
            // panel users associate with the term.
            "accessibility" => "ms-settings:easeofaccess",
            _ => return,
        };
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", uri])
            .status();
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = which;
    }
}
