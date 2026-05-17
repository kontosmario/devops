// Tauri spike — BLACK OPS menu-bar overlay
//
// Architecture:
//   one frameless 430x780 Window holds two child webviews:
//     - "chrome"  → local tactical UI (header + tab strip, top 56 px)
//     - "ai"      → external AI service (Claude / Gemini / ChatGPT)
//   Tab clicks in chrome → invoke("switch_service") → Rust navigates `ai`.
//
// macOS hardening (per NSWindow, covers both webviews):
//   - level = NSScreenSaverWindowLevel  → above fullscreen apps
//   - collectionBehavior = CanJoinAllSpaces | FullScreenAuxiliary | Stationary
//   - sharingType = NSWindowSharingNone → invisible to screen capture
//
// Stealth Mode (⌘⇧\): toggles tray icon visibility only. Window untouched.

mod audio;
mod transcript;

use crate::audio::locale::{Locale, LocalePrefs};
use crate::audio::MeetingSession;
use crate::transcript::storage as transcript_storage;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::{
    image::Image,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    utils::config::Color,
    webview::WebviewBuilder,
    window::WindowBuilder,
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, RunEvent, WebviewUrl, Window,
};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

const TRAY_ID: &str = "main-tray";
const WIN_W: f64 = 430.0;
const WIN_H: f64 = 780.0;
const CHROME_H: f64 = 56.0;
// Safari UA matches WKWebView's actual engine — Cloudflare Turnstile stops
// challenging us in an infinite loop because there's no engine/UA mismatch.
// Lying with a Chrome UA over WebKit triggers bot heuristics.
const CHROME_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Safari/605.1.15";

// Injected into the AI webview at document_start on every navigation.
// Three subsystems sharing one MutationObserver:
//   1. Cursor lock      — CSS rule forcing default arrow over every element.
//   2. Predictive lock  — strips autocomplete / autocorrect / spellcheck from
//                         every text input, textarea, contenteditable. Walks
//                         shadow roots (Gemini/Claude/ChatGPT use them).
//   3. Link overlay     — tactical scanline overlay shown during page load,
//                         fades out once window.load fires. Gives a coherent
//                         BLACK OPS transition between service switches and
//                         covers the unstyled-content flash on cold start.
const WEBVIEW_LOCK_JS: &str = r#"
(function () {
  const CURSOR_CSS = '*, *::before, *::after { cursor: default !important; }';

  // ── Link overlay ─────────────────────────────────────────────
  const OVERLAY_CSS = `
    #__link_overlay {
      position: fixed; inset: 0; z-index: 2147483647;
      background: #0a0a0a; color: #eaeaea;
      font-family: "JetBrains Mono","IBM Plex Mono","SF Mono",ui-monospace,Menlo,monospace;
      font-size: 11px; letter-spacing: 0.16em; text-transform: uppercase;
      display: flex; flex-direction: column; align-items: center; justify-content: center;
      gap: 14px; pointer-events: none;
      opacity: 0;
      transition: opacity 200ms cubic-bezier(0.23, 1, 0.32, 1);
      will-change: opacity;
    }
    #__link_overlay.in { opacity: 1; }
    #__link_overlay.instant { transition: none; }
    /* Exit is snappier than enter — Emil: "release should always be snappy". */
    #__link_overlay.gone {
      opacity: 0;
      transition: opacity 140ms cubic-bezier(0.23, 1, 0.32, 1);
    }
    #__link_overlay::before {
      content: ''; position: absolute; inset: 0; pointer-events: none;
      background-image: repeating-linear-gradient(0deg,
        transparent 0, transparent 3px,
        rgba(255,42,42,0.07) 3px, rgba(255,42,42,0.07) 4px);
      animation: __scan 0.6s linear infinite;
    }
    #__link_overlay::after {
      content: ''; position: absolute; inset: 0; pointer-events: none;
      background: radial-gradient(ellipse at center, transparent 40%, rgba(0,0,0,0.6) 100%);
    }
    @keyframes __scan { to { background-position: 0 4px; } }
    @keyframes __blink { 0%,100% { opacity: 1 } 50% { opacity: 0.3 } }
    #__link_overlay .__dot {
      width: 8px; height: 8px; background: #ff2a2a;
      animation: __blink 0.5s ease-out infinite;
    }
    #__link_overlay .__status { font-weight: 700; }
    #__link_overlay .__status .__chev { color: #ff2a2a; margin-right: 6px; }
    #__link_overlay .__target {
      color: #ff2a2a; font-weight: 800; letter-spacing: 0.24em; font-size: 10px;
    }
    #__link_overlay .__rev { color: #2a2a2a; font-size: 9px; letter-spacing: 0.2em; }
  `;

  // Exposed globally so the Rust side can pre-warm the overlay on the OLD
  // page (via webview.eval) right when the user clicks a tab — eliminates
  // the gap between click and new-page document_start. Accepts an optional
  // `target` label and an `instant` flag for skip-fade-in (used by the init
  // script on the new page so it picks up exactly where the old overlay
  // left off — no blink during the DOM swap).
  window.__injectLinkOverlay = function (target, instant) {
    if (!document.getElementById('__link_overlay_style')) {
      const style = document.createElement('style');
      style.id = '__link_overlay_style';
      style.textContent = OVERLAY_CSS;
      (document.head || document.documentElement).appendChild(style);
    }
    let root = document.getElementById('__link_overlay');
    if (!root) {
      root = document.createElement('div');
      root.id = '__link_overlay';
      const host = (target || location.hostname || '').toUpperCase();
      root.innerHTML = `
        <div class="__dot"></div>
        <div class="__status"><span class="__chev">▸</span>ESTABLISHING LINK</div>
        <div class="__target">${host || 'TARGET'}</div>
        <div class="__rev">REV 0.1 // SECURE CHANNEL</div>
      `;
      (document.body || document.documentElement).appendChild(root);
    }
    root.classList.remove('gone');
    if (instant) {
      root.classList.add('instant', 'in');
    } else {
      // Force reflow before adding `in` so the fade-in transition runs.
      void root.offsetWidth;
      root.classList.add('in');
    }
  };

  window.__dismissLinkOverlay = function () {
    const el = document.getElementById('__link_overlay');
    if (!el) return;
    el.classList.add('gone');
    setTimeout(() => el.remove(), 200);
  };

  // On first init (cold start or after navigation), show overlay INSTANT to
  // avoid the fade-in gap visible after the old page's DOM is torn down.
  window.__injectLinkOverlay(null, true);
  window.addEventListener('load', () => setTimeout(window.__dismissLinkOverlay, 240), { once: true });
  // Safety net — never leave the overlay stuck if `load` never fires.
  setTimeout(window.__dismissLinkOverlay, 6000);

  // ── Lock subsystems ──────────────────────────────────────────
  function ensureCursorStyle(root) {
    const host = root === document ? document.head : root;
    if (!host) return;
    if (host.querySelector(':scope > style[data-lock="cursor"]')) return;
    const tag = document.createElement('style');
    tag.dataset.lock = 'cursor';
    tag.textContent = CURSOR_CSS;
    host.appendChild(tag);
  }

  function killPredictive(el) {
    if (!el || el.dataset.locked === '1') return;
    el.setAttribute('autocomplete', 'off');
    el.setAttribute('autocorrect', 'off');
    el.setAttribute('autocapitalize', 'off');
    el.setAttribute('spellcheck', 'false');
    el.dataset.locked = '1';
  }

  const SELECTOR = 'input, textarea, [contenteditable=""], [contenteditable="true"]';

  function scan(root) {
    if (!root) return;
    if (root.nodeType === 1 && root.matches && root.matches(SELECTOR)) {
      killPredictive(root);
    }
    const all = root.querySelectorAll ? root.querySelectorAll(SELECTOR) : [];
    for (const el of all) killPredictive(el);
    const hosts = root.querySelectorAll ? root.querySelectorAll('*') : [];
    for (const h of hosts) {
      if (h.shadowRoot) {
        ensureCursorStyle(h.shadowRoot);
        scan(h.shadowRoot);
      }
    }
  }

  function tick() {
    ensureCursorStyle(document);
    scan(document);
  }

  const obs = new MutationObserver(tick);
  const start = () => {
    tick();
    obs.observe(document.documentElement, { childList: true, subtree: true, attributes: false });
  };
  if (document.documentElement) start();
  else document.addEventListener('readystatechange', start, { once: true });
})();
"#;

struct StealthState(Mutex<bool>);

struct MeetingState(Mutex<Option<MeetingSession>>);

struct LocalePrefsState(Mutex<LocalePrefs>);

/// Forces the underlying WKWebView to render with a transparent background
/// + dark CALayer until first paint. Tauri's `background_color` on the
/// WebviewBuilder only sets `underPageBackgroundColor` (visible during
/// overscroll), not the white default the WKWebView shows during the network
/// round-trip for external URLs. This kills the cold-start "blank seconds"
/// where gemini.com loads.
#[cfg(target_os = "macos")]
fn paint_webview_dark(webview: &tauri::webview::Webview) {
    let _ = webview.with_webview(|wv| unsafe {
        use cocoa::base::{id, nil};
        use cocoa::foundation::NSString;
        use objc::{class, msg_send, sel, sel_impl};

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

#[cfg(not(target_os = "macos"))]
fn paint_webview_dark(_webview: &tauri::webview::Webview) {}

/// Permanently disables AppKit's "hide cursor when typing" behaviour by
/// method-swizzling `+[NSCursor setHiddenUntilMouseMoves:]` to a no-op for the
/// lifetime of this process. AppKit calls that class method internally on
/// every keyDown that's routed to a text input — making it a no-op kills the
/// behaviour at the source, with no flicker and no event-loop racing.
///
/// This is the same approach used by terminal emulators and editors that need
/// a permanently visible cursor (iTerm2, Alacritty). Process-local — does not
/// affect other apps or user preferences. Safe across macOS versions because
/// the public API hasn't changed since 10.0.
#[cfg(target_os = "macos")]
fn install_cursor_keeper() {
    use objc::runtime::{Class, Imp, Method, Object, Sel};
    use objc::{class, msg_send, sel, sel_impl};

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

#[cfg(not(target_os = "macos"))]
fn install_cursor_keeper() {}

#[cfg(target_os = "macos")]
fn harden_macos_window(window: &Window) {
    use cocoa::base::id;
    use objc::{msg_send, sel, sel_impl};

    let Ok(ns_window_ptr) = window.ns_window() else {
        return;
    };
    let ns_window = ns_window_ptr as id;

    // NSWindowCollectionBehaviorCanJoinAllSpaces     = 1 << 0  =   1
    // NSWindowCollectionBehaviorStationary           = 1 << 4  =  16
    // NSWindowCollectionBehaviorFullScreenAuxiliary  = 1 << 8  = 256
    let behavior: u64 = 1 | 16 | 256;
    let level: i64 = 1000; // NSScreenSaverWindowLevel
    let sharing_none: u64 = 0; // NSWindowSharingNone

    unsafe {
        let _: () = msg_send![ns_window, setCollectionBehavior: behavior];
        let _: () = msg_send![ns_window, setLevel: level];
        let _: () = msg_send![ns_window, setSharingType: sharing_none];
    }
}

// BLACK OPS substrate — matches CSS --bg. WKWebView paints this before the
// first byte of HTML arrives, eliminating the macOS white-flash on cold start.
const SUBSTRATE: Color = Color(10, 10, 10, 255);

fn build_main_window(app: &AppHandle) -> tauri::Result<()> {
    let window = WindowBuilder::new(app, "main")
        .title("DevOps Overlay")
        .inner_size(WIN_W, WIN_H)
        .min_inner_size(WIN_W, WIN_H)
        .max_inner_size(WIN_W, WIN_H)
        .resizable(false)
        .decorations(false)
        .visible(false) // shown by `window_ready` after chrome's DOMContentLoaded
        .background_color(SUBSTRATE)
        .build()?;

    let chrome_wv = window.add_child(
        WebviewBuilder::new("chrome", WebviewUrl::App("index.html".into()))
            .background_color(SUBSTRATE),
        LogicalPosition::new(0.0, 0.0),
        LogicalSize::new(WIN_W, CHROME_H),
    )?;

    let gemini_url: url::Url = "https://gemini.google.com".parse().unwrap();
    let ai_wv = window.add_child(
        WebviewBuilder::new("ai", WebviewUrl::External(gemini_url))
            .user_agent(CHROME_UA)
            .initialization_script(WEBVIEW_LOCK_JS)
            .background_color(SUBSTRATE),
        LogicalPosition::new(0.0, CHROME_H),
        LogicalSize::new(WIN_W, WIN_H - CHROME_H),
    )?;

    paint_webview_dark(&chrome_wv);
    paint_webview_dark(&ai_wv);

    #[cfg(target_os = "macos")]
    harden_macos_window(&window);

    Ok(())
}

/// Shows the main window. Called from chrome's main.js once DOMContentLoaded
/// fires, so the window appears with CSS already applied — no white flash.
#[tauri::command]
fn window_ready(app: AppHandle) -> Result<(), String> {
    let win = app
        .windows()
        .get("main")
        .cloned()
        .ok_or_else(|| "main window not found".to_string())?;
    win.show().map_err(|e| e.to_string())?;
    let _ = win.set_focus();
    Ok(())
}

#[tauri::command]
fn start_meeting(
    me_locale: String,
    them_locale: String,
    app: AppHandle,
) -> Result<String, String> {
    let state = app.state::<MeetingState>();
    {
        if state.0.lock().unwrap().is_some() {
            return Err("meeting already in progress".into());
        }
    }
    let me = Locale::from_str(&me_locale)
        .ok_or_else(|| format!("unknown locale: {me_locale}"))?;
    let them = Locale::from_str(&them_locale)
        .ok_or_else(|| format!("unknown locale: {them_locale}"))?;

    transcript_storage::wipe_stale_transcripts();

    let session = MeetingSession::start(LocalePrefs { me, them }, app.clone())?;
    let id = session.session_id.to_string();
    *state.0.lock().unwrap() = Some(session);

    let _ = app.emit_to(
        "chrome",
        "meeting_status",
        serde_json::json!({
            "recording": true,
            "session_id": id,
            "duration_ms": 0,
            "me_locale": me.identifier(),
            "them_locale": them.identifier(),
        }),
    );
    Ok(id)
}

#[tauri::command]
fn stop_meeting(app: AppHandle) -> Result<(), String> {
    let state = app.state::<MeetingState>();
    let session = state.0.lock().unwrap().take();
    drop(session); // cleanup pipelines + storage
    let _ = app.emit_to(
        "chrome",
        "meeting_status",
        serde_json::json!({
            "recording": false,
            "session_id": null,
            "duration_ms": 0,
        }),
    );
    Ok(())
}

#[tauri::command]
fn start_drag(app: AppHandle) -> Result<(), String> {
    let win = app
        .windows()
        .get("main")
        .cloned()
        .ok_or_else(|| "main window not found".to_string())?;
    win.start_dragging().map_err(|e| e.to_string())
}

#[tauri::command]
fn switch_service(service: String, app: AppHandle) -> Result<(), String> {
    let (url, label) = match service.as_str() {
        "claude" => ("https://claude.ai/new", "CLAUDE.AI"),
        "gemini" => ("https://gemini.google.com", "GEMINI.GOOGLE.COM"),
        "gpt" => ("https://chatgpt.com", "CHATGPT.COM"),
        other => return Err(format!("unknown service: {}", other)),
    };
    let webview = app
        .webviews()
        .get("ai")
        .cloned()
        .ok_or_else(|| "ai webview not found".to_string())?;

    // Pre-warm the overlay on the CURRENT page so the user sees the BLACK OPS
    // transition the instant they click, not after DNS/network for the new
    // URL resolves. The new page's init script re-injects on document_start,
    // which is idempotent — no flash between old and new paint.
    let prewarm_js = format!(
        "if(window.__injectLinkOverlay) window.__injectLinkOverlay({});",
        serde_json::to_string(label).unwrap()
    );
    let _ = webview.eval(&prewarm_js);

    let nav_js = format!("window.location.href = {}", serde_json::to_string(url).unwrap());
    webview.eval(&nav_js).map_err(|e| e.to_string())
}

/// Remaps macOS Caps Lock to "no key" system-wide via hidutil. Persists for the
/// current login session. Clears the remap when `disabled=false`. Per-user
/// scope — no sudo needed.
#[cfg(target_os = "macos")]
fn set_capslock_disabled(disabled: bool) {
    let mapping = if disabled {
        r#"{"UserKeyMapping":[{"HIDKeyboardModifierMappingSrc":0x700000039,"HIDKeyboardModifierMappingDst":0x700000000}]}"#
    } else {
        r#"{"UserKeyMapping":[]}"#
    };
    let _ = Command::new("hidutil")
        .args(["property", "--set", mapping])
        .output();
}

#[cfg(not(target_os = "macos"))]
fn set_capslock_disabled(_disabled: bool) {}

fn toggle_stealth(app: &AppHandle) {
    let state = app.state::<StealthState>();
    let stealth_on = {
        let mut active = state.0.lock().unwrap();
        *active = !*active;
        *active
    };
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_visible(!stealth_on);
    }
    set_capslock_disabled(stealth_on);
    let _ = app.emit_to("chrome", "stealth-changed", stealth_on);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(StealthState(Mutex::new(false)))
        .manage(MeetingState(Mutex::new(None)))
        .manage(LocalePrefsState(Mutex::new(LocalePrefs::default())))
        .invoke_handler(tauri::generate_handler![
            switch_service,
            start_drag,
            window_ready,
            start_meeting,
            stop_meeting,
        ])
        .setup(|app| {
            #[cfg(target_os = "macos")]
            {
                app.set_activation_policy(tauri::ActivationPolicy::Accessory);
                install_cursor_keeper();
            }

            build_main_window(app.handle())?;

            let icon_bytes = include_bytes!("../icons/32x32.png");
            let tray_icon = Image::from_bytes(icon_bytes)?;

            let show_item = MenuItem::with_id(app, "show", "Show Overlay", true, None::<&str>)?;
            let hide_item = MenuItem::with_id(app, "hide", "Hide Overlay", true, None::<&str>)?;
            let reload_item =
                MenuItem::with_id(app, "reload", "Reload", true, None::<&str>)?;
            let stealth_item = MenuItem::with_id(
                app,
                "stealth",
                "Toggle Tray (⌘⇧\\)",
                true,
                None::<&str>,
            )?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(
                app,
                &[&show_item, &hide_item, &reload_item, &stealth_item, &quit_item],
            )?;

            let _tray = TrayIconBuilder::with_id(TRAY_ID)
                .icon(tray_icon)
                .tooltip("DevOps Overlay")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => {
                        if let Some(w) = app.windows().get("main").cloned() {
                            let _ = w.show();
                            let _ = w.set_focus();
                            #[cfg(target_os = "macos")]
                            harden_macos_window(&w);
                        }
                    }
                    "hide" => {
                        if let Some(w) = app.windows().get("main").cloned() {
                            let _ = w.hide();
                        }
                    }
                    "reload" => {
                        // Pre-warm the BLACK OPS overlay so the AI reload
                        // reads as an intentional transition, not a flash.
                        if let Some(ai) = app.webviews().get("ai").cloned() {
                            let _ = ai.eval("if(window.__injectLinkOverlay) window.__injectLinkOverlay(null, true); window.location.reload();");
                        }
                        if let Some(chrome) = app.webviews().get("chrome").cloned() {
                            let _ = chrome.eval("window.location.reload()");
                        }
                    }
                    "stealth" => toggle_stealth(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        if let Some(w) = app.windows().get("main").cloned() {
                            if w.is_visible().unwrap_or(false) {
                                let _ = w.hide();
                            } else {
                                let _ = w.show();
                                let _ = w.set_focus();
                                #[cfg(target_os = "macos")]
                                harden_macos_window(&w);
                            }
                        }
                    }
                })
                .build(app)?;

            let stealth_shortcut =
                Shortcut::new(Some(Modifiers::SUPER | Modifiers::SHIFT), Code::Backslash);
            let stealth_handle = app.handle().clone();
            app.global_shortcut().on_shortcut(stealth_shortcut, move |_app, scut, event| {
                if event.state() == ShortcutState::Pressed && scut == &stealth_shortcut {
                    toggle_stealth(&stealth_handle);
                }
            })?;

            // ⌘⇧M — toggle meeting. Stage 1 verification path.
            // Critical: spawn a thread so the SFSpeech auth + AVAudioEngine
            // setup don't block the main AppKit thread (which would freeze
            // the cursor and prevent the TCC permission prompt from showing).
            //
            // Re-entrancy gate: BUSY atomic flag — set on entry, cleared on
            // exit. Repeated ⌘⇧M presses while busy are no-ops, preventing
            // the queue-up issue where 10 concurrent threads all block on
            // auth at once.
            static MEETING_BUSY: AtomicBool = AtomicBool::new(false);
            let meeting_shortcut =
                Shortcut::new(Some(Modifiers::SUPER | Modifiers::SHIFT), Code::KeyM);
            let meeting_handle = app.handle().clone();
            app.global_shortcut().on_shortcut(meeting_shortcut, move |app_handle, scut, event| {
                if event.state() != ShortcutState::Pressed || scut != &meeting_shortcut {
                    return;
                }
                if MEETING_BUSY
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_err()
                {
                    eprintln!("[meeting] busy — ignored press");
                    return;
                }
                let h = meeting_handle.clone();
                let app_inner = app_handle.clone();
                std::thread::Builder::new()
                    .name("meeting-toggle".into())
                    .spawn(move || {
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let state = app_inner.state::<MeetingState>();
                            let in_progress = state.0.lock().unwrap().is_some();
                            if in_progress {
                                eprintln!("[meeting] stopping...");
                                match stop_meeting(h.clone()) {
                                    Ok(()) => eprintln!("[meeting] stopped"),
                                    Err(e) => eprintln!("[meeting] stop error: {e}"),
                                }
                            } else {
                                eprintln!("[meeting] starting (es-AR / en-US)...");
                                match start_meeting("es-AR".into(), "en-US".into(), h.clone()) {
                                    Ok(id) => eprintln!("[meeting] started session {id}"),
                                    Err(e) => eprintln!("[meeting] start error: {e}"),
                                }
                            }
                        }));
                        if let Err(panic) = result {
                            eprintln!("[meeting] panic caught: {:?}", panic);
                        }
                        MEETING_BUSY.store(false, Ordering::SeqCst);
                    })
                    .ok();
            })?;

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, event| {
            // Restore Caps Lock on any path that ends the app — quit menu,
            // ⌘Q, dock kill, etc. Without this, hidutil leaves the remap
            // sticky for the rest of the login session.
            if matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit) {
                set_capslock_disabled(false);
                transcript_storage::wipe_dir();
            }
        });
}
