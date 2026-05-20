//! macOS implementation of platform hardening.
//!
//! All Cocoa / Objective-C reflection lives here. `lib.rs` calls the
//! platform-agnostic re-exports from `platform::mod`.

use cocoa::base::{id, nil};
use cocoa::foundation::NSString;
use objc::{class, msg_send, sel, sel_impl};
use std::process::Command;
use tauri::{AppHandle, Webview, Window};

/// Returns true if the host macOS can drive the Deepgram sidecar's
/// audio-capture path. ScreenCaptureKit's `capturesAudio` and
/// `excludesCurrentProcessAudio` properties were both added in macOS 13.
/// On older macOS (Monterey 12.x) the sidecar would dyld-crash on first
/// access, so we gate the UI + start_listen guards on this check.
pub fn listen_supported() -> bool {
    // sw_vers is universally available and faster than initializing
    // NSProcessInfo through objc. macOS 13+ means major version ≥ 13.
    if let Ok(out) = Command::new("sw_vers").arg("-productVersion").output() {
        let v = String::from_utf8_lossy(&out.stdout);
        let major: u32 = v
            .trim()
            .split('.')
            .next()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        return major >= 13;
    }
    // sw_vers failure is rare; assume modern so we don't accidentally
    // disable listen for users on supported macOS.
    true
}

/// Forces the underlying WKWebView to render with a transparent background
/// + dark CALayer until first paint. Tauri's `background_color` on the
/// WebviewBuilder only sets `underPageBackgroundColor` (visible during
/// overscroll), not the white default WKWebView shows during the network
/// round-trip for external URLs. This kills the cold-start "blank seconds"
/// where gemini.com loads.
pub fn paint_webview_dark(webview: &Webview) {
    let _ = webview.with_webview(|wv| unsafe {
        let ns_webview = wv.inner() as id;

        // 1. drawsBackground = NO → WKWebView won't paint its white default
        //    during navigation / pre-first-paint.
        let no_obj: id = msg_send![class!(NSNumber), numberWithBool: 0i8];
        let key: id = NSString::alloc(nil).init_str("drawsBackground");
        let _: () = msg_send![ns_webview, setValue: no_obj forKey: key];

        // 2. NSView layer.backgroundColor = #0a0a0a → the substrate color
        //    shows through the transparent WKWebView.
        let _: () = msg_send![ns_webview, setWantsLayer: 1i8];
        let layer: id = msg_send![ns_webview, layer];
        if !layer.is_null() {
            let color: id = msg_send![
                class!(NSColor),
                colorWithRed: 0.039_f64
                green: 0.039_f64
                blue: 0.039_f64
                alpha: 1.0_f64
            ];
            let cg: id = msg_send![color, CGColor];
            let _: () = msg_send![layer, setBackgroundColor: cg];
        }
    });
}

/// Permanently disables AppKit's "hide cursor when typing" behaviour by
/// method-swizzling `+[NSCursor setHiddenUntilMouseMoves:]` to a no-op for
/// the lifetime of this process. AppKit calls that class method internally
/// on every keyDown routed to a text input — making it a no-op kills the
/// behaviour at the source, with no flicker and no event-loop racing.
///
/// Same approach as iTerm2 / Alacritty. Process-local — does not affect
/// other apps or user preferences. Safe across macOS versions because the
/// public API hasn't changed since 10.0.
pub fn install_cursor_keeper() {
    use objc::runtime::{Class, Imp, Method, Object, Sel};

    extern "C" {
        fn class_getClassMethod(cls: *const Class, sel: Sel) -> *mut Method;
        fn method_setImplementation(method: *mut Method, imp: Imp) -> Imp;
    }

    extern "C" fn noop_set_hidden_until_mouse_moves(_cls: *mut Object, _sel: Sel, _flag: i8) {
        // Intentionally empty.
    }

    unsafe {
        let cls_ptr = class!(NSCursor) as *const Class;
        let method = class_getClassMethod(cls_ptr, sel!(setHiddenUntilMouseMoves:));
        if !method.is_null() {
            let imp: Imp = std::mem::transmute(
                noop_set_hidden_until_mouse_moves as extern "C" fn(*mut Object, Sel, i8),
            );
            method_setImplementation(method, imp);
        }
        // Force the cursor visible at startup in case it was already hidden.
        let _: () = msg_send![class!(NSCursor), unhide];
    }
}

/// Main overlay hardening: float over fullscreen apps (level 1000 = NSScreenSaver),
/// follow user across spaces, hide from screen capture (SharingNone).
pub fn harden_window(window: &Window) {
    if let Ok(ptr) = window.ns_window() {
        harden_ns_window_at_level(ptr, 1000);
    }
}

/// Same as `harden_window` but lets callers pin a specific window level.
/// Config window uses 1001 (above main); OAuth popup uses 0 (normal).
pub fn harden_window_at_level(window: &Window, level: i64) {
    if let Ok(ptr) = window.ns_window() {
        harden_ns_window_at_level(ptr, level);
    }
}

/// Convenience for callers that hold a `WebviewWindow` instead of a `Window`
/// (OAuth popups, the API key config window). Same hardening — pulls the
/// underlying NSWindow handle off the webview-window.
pub fn harden_webview_window_at_level(window: &tauri::WebviewWindow, level: i64) {
    if let Ok(ptr) = window.ns_window() {
        harden_ns_window_at_level(ptr, level);
    }
}

/// Raw-pointer variant used by popup.rs which calls `webview_window.ns_window()`
/// directly (the popup webview has its own NSWindow ptr exposed there).
pub fn harden_ns_window_at_level(ns_window_ptr: *mut std::ffi::c_void, level: i64) {
    if ns_window_ptr.is_null() {
        return;
    }
    let ns_window = ns_window_ptr as id;

    // NSWindowCollectionBehaviorCanJoinAllSpaces     = 1 << 0  =   1
    // NSWindowCollectionBehaviorStationary           = 1 << 4  =  16
    // NSWindowCollectionBehaviorFullScreenAuxiliary  = 1 << 8  = 256
    let behavior: u64 = 1 | 16 | 256;
    let sharing_none: u64 = 0; // NSWindowSharingNone

    unsafe {
        let _: () = msg_send![ns_window, setCollectionBehavior: behavior];
        let _: () = msg_send![ns_window, setLevel: level];
        let _: () = msg_send![ns_window, setSharingType: sharing_none];
    }
}

/// Remaps Caps Lock to "no key" system-wide via hidutil. Persists for the
/// current login session. Clears the remap when `disabled=false`. Per-user
/// scope — no sudo needed.
pub fn set_capslock_disabled(disabled: bool) {
    let mapping = if disabled {
        r#"{"UserKeyMapping":[{"HIDKeyboardModifierMappingSrc":0x700000039,"HIDKeyboardModifierMappingDst":0x700000000}]}"#
    } else {
        r#"{"UserKeyMapping":[]}"#
    };
    let _ = Command::new("hidutil")
        .args(["property", "--set", mapping])
        .output();
}

/// Hide app from Dock + Cmd+Tab switcher. Called once at startup.
pub fn set_activation_accessory(app: &AppHandle) {
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
}

/// User-facing label for the Hyper modifier prefix shown in the chrome bar.
pub fn hyper_label() -> &'static str {
    "⌃⌥⌘"
}

/// Sets uniform window opacity (0.0 = fully transparent, 1.0 = fully opaque).
/// Affects the entire NSWindow including all child webviews.
pub fn set_webview_window_opacity(window: &tauri::WebviewWindow, alpha: f64) {
    if let Ok(ptr) = window.ns_window() {
        apply_alpha(ptr, alpha);
    }
}

/// Same as `set_webview_window_opacity` but for the multi-webview parent
/// `Window` (the main overlay uses `Window + add_child(Webview)`, so its
/// NSWindow is not reachable via `WebviewWindow`).
pub fn set_window_opacity(window: &Window, alpha: f64) {
    if let Ok(ptr) = window.ns_window() {
        apply_alpha(ptr, alpha);
    }
}

fn apply_alpha(ns_window_ptr: *mut std::ffi::c_void, alpha: f64) {
    if ns_window_ptr.is_null() {
        return;
    }
    let clamped = alpha.clamp(0.05, 1.0);
    let ns_window = ns_window_ptr as id;
    unsafe {
        let _: () = msg_send![ns_window, setAlphaValue: clamped];
    }
}
