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
    #[cfg(not(target_os = "macos"))]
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
    #[cfg(not(target_os = "macos"))]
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
    #[cfg(not(target_os = "macos"))]
    { "unsupported" }
}

pub fn open_settings(which: &str) {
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
