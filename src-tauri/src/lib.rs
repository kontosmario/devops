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

#[cfg(target_os = "macos")]
mod audio;
mod listen;
mod platform;
mod popup;
#[cfg(target_os = "macos")]
mod transcript;

#[cfg(target_os = "macos")]
use crate::audio::locale::{Locale, LocalePrefs};
#[cfg(target_os = "macos")]
use crate::audio::MeetingSession;
#[cfg(target_os = "macos")]
use crate::transcript::storage as transcript_storage;
use listen::{
    ListenState, get_listen_state, get_permissions_status, open_permission_settings,
    set_listen_language, start_listen, stop_listen,
};
use popup::{PopupState, open_popup, popup_close, popup_post_message};
#[cfg(target_os = "macos")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::{
    image::Image,
    menu::{Menu, MenuItem, Submenu},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    utils::config::Color,
    webview::WebviewBuilder,
    window::WindowBuilder,
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, RunEvent, WebviewUrl,
};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

const TRAY_ID: &str = "main-tray";
const WIN_W: f64 = 430.0;
const WIN_W_LISTEN: f64 = 620.0;
const WIN_H: f64 = 780.0;
const CHROME_H: f64 = 56.0;
const RAIL_W: f64 = WIN_W_LISTEN - WIN_W; // 190px teleprompter rail
// UA must match the actual rendering engine, or Cloudflare Turnstile +
// Google reCAPTCHA + Auth0 detect the mismatch and challenge-loop. On
// macOS WKWebView IS Safari, so we ship the Safari UA. On Windows
// WebView2 IS Chromium/Edge — sending a Safari UA from a Chromium engine
// is exactly the kind of fingerprint mismatch the bot heuristics look for.
// We return `None` on Windows so Tauri keeps the WebView2 default UA.
#[cfg(target_os = "macos")]
pub const CHROME_UA: Option<&str> = Some(
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Safari/605.1.15"
);
#[cfg(not(target_os = "macos"))]
pub const CHROME_UA: Option<&str> = None;

// Source lives in src/webview_init.js — kept in its own file so the JS
// stays editable without escape soup. Injected into the AI webview and
// every OAuth popup at document_start, on every navigation.
pub const WEBVIEW_LOCK_JS: &str = include_str!("webview_init.js");

/// Returns true if the host OS can drive the Deepgram sidecar's audio-capture
/// path. macOS gates on 13+ (ScreenCaptureKit APIs); Windows gates on 19041+
/// (WDA_EXCLUDEFROMCAPTURE — without stealth, Listen would reveal the overlay
/// during the meeting it's transcribing).
pub(crate) fn listen_supported() -> bool {
    platform::listen_supported()
}

/// Exposed to chrome so JS can branch its onboarding flow without polling.
#[tauri::command]
fn is_listen_supported() -> bool {
    platform::listen_supported()
}

/// User-facing label for the Hyper modifier prefix — `⌃⌥⌘` on macOS,
/// `Ctrl+Alt+Shift` on Windows. Read by chrome's main.js at boot to render
/// the prefix legend in the chrome bar with one source of truth.
#[tauri::command]
fn get_hyper_label() -> &'static str {
    platform::hyper_label()
}

/// Applies uniform opacity to ALL app windows (main + teleprompter + config).
/// Affects everything visible — overlay chrome AND embedded AI tabs (Claude /
/// Gemini / GPT) — by design. Clamped to [0.05, 1.0] in the platform layer
/// so users can't accidentally make the window fully invisible.
#[tauri::command]
fn set_app_opacity(opacity: f64, app: AppHandle) -> Result<(), String> {
    // Iterate `windows()` rather than `webview_windows()` — the main overlay
    // is built via `WindowBuilder + add_child(Webview)`, so it doesn't show
    // up in `webview_windows()` (which only enumerates `WebviewWindowBuilder`
    // creations: settings, api-key-config, auth popups, teleprompter).
    for (_, window) in app.windows() {
        platform::set_window_opacity(&window, opacity);
    }
    Ok(())
}

struct StealthState(Mutex<bool>);

#[cfg(target_os = "macos")]
struct MeetingState(Mutex<Option<MeetingSession>>);

#[cfg(target_os = "macos")]
struct LocalePrefsState(Mutex<LocalePrefs>);

/// Inject mode: `false` = replace (default), `true` = append/concatenate.
/// When append is on, every `inject_into_ai` call keeps existing input
/// content and tacks new text onto the end — useful when Deepgram cuts a
/// question mid-thought and the user wants to give the AI the full context.
struct InjectMode(Mutex<bool>);

// Window stealth, cursor keeper, and dark-paint live in `platform::{macos,windows}`.
// `lib.rs` calls into them through the re-exports above.

// BLACK OPS substrate — matches CSS --bg. WKWebView paints this before the
// first byte of HTML arrives, eliminating the macOS white-flash on cold start.
const SUBSTRATE: Color = Color(10, 10, 10, 255);

fn build_main_window(app: &AppHandle) -> tauri::Result<()> {
    let window = WindowBuilder::new(app, "main")
        .title("DevOps Overlay")
        .inner_size(WIN_W, WIN_H)
        .min_inner_size(WIN_W, WIN_H)
        .max_inner_size(WIN_W_LISTEN, WIN_H)
        .resizable(false)
        .decorations(false)
        // Windows: keep the overlay out of the taskbar so the meeting tile
        // never shows a "DevOps Spike" thumbnail next to itself.
        .skip_taskbar(true)
        .visible(false) // shown by `window_ready` after chrome's DOMContentLoaded
        .background_color(SUBSTRATE)
        .build()?;

    let chrome_wv = window.add_child(
        WebviewBuilder::new("chrome", WebviewUrl::App("index.html".into()))
            .background_color(SUBSTRATE),
        LogicalPosition::new(0.0, 0.0),
        LogicalSize::new(WIN_W, CHROME_H),
    )?;

    let initial_service = read_last_service(app);
    let (initial_url, _, _) = service_info(&initial_service).unwrap_or_else(
        || service_info("gemini").unwrap(),
    );
    let initial_url: url::Url = initial_url.parse().unwrap();
    let mut ai_builder = WebviewBuilder::new("ai", WebviewUrl::External(initial_url))
        .initialization_script(WEBVIEW_LOCK_JS)
        .background_color(SUBSTRATE)
        // Tell wry / WebView2 we will handle `window.open` ourselves at the
        // JS layer (init-script monkey-patches `window.open` to invoke
        // `open_popup` and create a real Tauri WebviewWindow for the IdP
        // page). Returning `Deny` here means: "the new-window request is
        // resolved, don't auto-spawn a native popup." Without this, on
        // Windows/WebView2 wry's default plumbing intercepts the
        // NewWindowRequested event at the C++ level and the JS override
        // never gets a chance — manifests as "OAuth popup just doesn't
        // open" on Claude/Gemini/GPT sign-in.
        //
        // On macOS WKWebView the JS override fires synchronously before the
        // UI delegate path even runs, so `Deny` here is a redundant safety
        // net rather than a behavior change.
        .on_new_window(|_url, _features| tauri::webview::NewWindowResponse::Deny);
    if let Some(ua) = CHROME_UA {
        ai_builder = ai_builder.user_agent(ua);
    }
    let ai_wv = window.add_child(
        ai_builder,
        LogicalPosition::new(0.0, CHROME_H),
        LogicalSize::new(WIN_W, WIN_H - CHROME_H),
    )?;

    platform::paint_webview_dark(&chrome_wv);
    platform::paint_webview_dark(&ai_wv);

    platform::harden_window(&window);

    Ok(())
}

/// Resize the main window + chrome webview for Listen Mode (on=true → 620px,
/// off=false → 430px). Width is the only axis that changes; height stays fixed.
///
/// Order matters on Windows: wry applies min/max via `SetWindowPos` which
/// clamps `set_size` against the *current* min/max. When shrinking back to
/// `WIN_W`, calling `set_min_size(WIN_W)` first leaves `max_size` at the
/// old 620 → the shrink is fine. When growing to `WIN_W_LISTEN`, calling
/// `set_min_size(620)` against a window with `max_size=430` errors silently
/// on Win11. Setting `max_size` FIRST in both directions is always safe.
fn set_listen_layout(app: &AppHandle, on: bool) -> tauri::Result<()> {
    let win = app
        .windows()
        .get("main")
        .cloned()
        .ok_or_else(|| tauri::Error::WebviewNotFound)?;
    let target_w = if on { WIN_W_LISTEN } else { WIN_W };

    let target_size = LogicalSize::new(target_w, WIN_H);
    // Max first — guarantees the new size is within bounds before we tighten min.
    win.set_max_size(Some::<tauri::Size>(target_size.into()))?;
    win.set_min_size(Some::<tauri::Size>(target_size.into()))?;
    win.set_size(target_size)?;

    if let Some(chrome) = app.webviews().get("chrome").cloned() {
        chrome.set_size(LogicalSize::new(target_w, CHROME_H))?;
    }
    Ok(())
}

/// Add (on=true) or remove (on=false) the teleprompter child webview that
/// occupies the right rail when Listen Mode is active. Idempotent.
///
/// MUST be `async fn`. Creating a Webview from a synchronous Tauri command
/// deadlocks WebView2 on Windows — the runtime documents this on
/// `WebviewWindowBuilder`, and the same constraint applies to `add_child`
/// (which spins up a child WebView2 controller). The `async` signature
/// hops off the WM-pump thread; the renderer is free to dispatch window-
/// creation messages and the child webview attaches cleanly.
#[tauri::command]
async fn toggle_teleprompter(on: bool, app: AppHandle) -> Result<(), String> {
    if on {
        set_listen_layout(&app, true).map_err(|e| e.to_string())?;
        if app.webviews().get("teleprompter").is_some() {
            return Ok(());
        }
        let win = app
            .windows()
            .get("main")
            .cloned()
            .ok_or_else(|| "main window gone".to_string())?;
        let tp = win
            .add_child(
                WebviewBuilder::new(
                    "teleprompter",
                    WebviewUrl::App("teleprompter.html".into()),
                )
                .background_color(SUBSTRATE),
                LogicalPosition::new(WIN_W, CHROME_H),
                LogicalSize::new(RAIL_W, WIN_H - CHROME_H),
            )
            .map_err(|e| e.to_string())?;
        platform::paint_webview_dark(&tp);
        Ok(())
    } else {
        if let Some(tp) = app.webviews().get("teleprompter").cloned() {
            let _ = tp.close();
        }
        set_listen_layout(&app, false).map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// Show (on=true) or hide (on=false) the RECALL webview, which occupies the
/// same area as the `ai` webview. Created lazily on first show and kept alive
/// in the background (offscreen when hidden) so its matcher keeps processing
/// `listen:event` even while an AI tab is active. MUST be `async` for the same
/// WebView2 reason documented on `toggle_teleprompter`.
///
/// recall and `ai` share the exact same rect, so z-order alone is not reliable
/// across platforms — we explicitly move whichever one is inactive offscreen.
/// Showing recall parks `ai` offscreen; hiding recall restores `ai`.
#[tauri::command]
async fn set_recall_visible(on: bool, app: AppHandle) -> Result<(), String> {
    let on_pos = LogicalPosition::new(0.0, CHROME_H);
    let on_size = LogicalSize::new(WIN_W, WIN_H - CHROME_H);
    let off_pos = LogicalPosition::new(-100000.0, 0.0);

    // Park / restore the `ai` webview so recall isn't hidden behind it.
    if let Some(ai) = app.webviews().get("ai").cloned() {
        if on {
            ai.set_position(off_pos).map_err(|e| e.to_string())?;
        } else {
            ai.set_position(on_pos).map_err(|e| e.to_string())?;
        }
    }

    if let Some(rc) = app.webviews().get("recall").cloned() {
        if on {
            rc.set_position(on_pos).map_err(|e| e.to_string())?;
            rc.set_size(on_size).map_err(|e| e.to_string())?;
        } else {
            rc.set_position(off_pos).map_err(|e| e.to_string())?;
        }
        return Ok(());
    }

    if !on {
        return Ok(()); // nothing to hide
    }
    let win = app.windows().get("main").cloned()
        .ok_or_else(|| "main window gone".to_string())?;
    let rc = win
        .add_child(
            WebviewBuilder::new("recall", WebviewUrl::App("recall.html".into()))
                .background_color(SUBSTRATE),
            on_pos,
            on_size,
        )
        .map_err(|e| e.to_string())?;
    platform::paint_webview_dark(&rc);
    Ok(())
}

/// Export a RECALL bank's Markdown to a `.md` file in the user's Downloads
/// (falling back to Desktop/Home). Returns the written path. No dialog plugin
/// is installed, so we write to a well-known dir rather than prompting.
#[tauri::command]
fn export_recall_bank(title: String, md: String, app: AppHandle) -> Result<String, String> {
    let dir = app
        .path()
        .download_dir()
        .or_else(|_| app.path().desktop_dir())
        .or_else(|_| app.path().home_dir())
        .map_err(|e| format!("no export directory available: {e}"))?;
    let mut name: String = title
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '_' })
        .collect();
    name = name.trim().to_string();
    if name.is_empty() {
        name = "banco".to_string();
    }
    let path = dir.join(format!("{name}.md"));
    std::fs::write(&path, md).map_err(|e| format!("write failed: {e}"))?;
    Ok(path.to_string_lossy().to_string())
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

#[cfg(target_os = "macos")]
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

#[cfg(target_os = "macos")]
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

// `start_drag` is macOS-only: AppKit's drag path works correctly from any
// webview without process-boundary mouse-capture issues. On Windows the
// equivalent `start_dragging` posts WM_NCLBUTTONDOWN and depends on a
// `ReleaseCapture` that can't reach WebView2's renderer process — left
// reachable as a Tauri command it would deadlock the WM-pump thread.
// Windows uses the manual `drag_window_by` flow instead (pointer events +
// set_position).
#[cfg(target_os = "macos")]
#[tauri::command]
fn start_drag(window: tauri::WebviewWindow) -> Result<(), String> {
    window.start_dragging().map_err(|e| e.to_string())
}

/// Move the main window by a physical pixel delta. Frontend uses this to
/// implement manual drag — the only reliable drag path on Windows when the
/// host has a `Window` + `add_child(Webview)` architecture (Tauri's native
/// `start_dragging` depends on `ReleaseCapture` which is per-process and
/// can't release the capture WebView2's renderer process holds).
#[tauri::command]
fn drag_window_by(dx: i32, dy: i32, app: AppHandle) -> Result<(), String> {
    let win = app
        .windows()
        .get("main")
        .cloned()
        .ok_or_else(|| "main window not found".to_string())?;
    let pos = win.outer_position().map_err(|e| e.to_string())?;
    let new_pos = tauri::PhysicalPosition::new(pos.x + dx, pos.y + dy);
    win.set_position(tauri::Position::Physical(new_pos))
        .map_err(|e| e.to_string())
}

/// (url, label, service-id) for a service name. Returns None on unknown input.
fn service_info(service: &str) -> Option<(&'static str, &'static str, &'static str)> {
    match service {
        "claude" => Some(("https://claude.ai/new", "CLAUDE.AI", "claude")),
        "gemini" => Some(("https://gemini.google.com", "GEMINI.GOOGLE.COM", "gemini")),
        "gpt" => Some(("https://chatgpt.com", "CHATGPT.COM", "gpt")),
        _ => None,
    }
}

/// Path used to persist the last active service across restarts.
/// Dev rebuilds restart the binary; this keeps the AI tab where the user
/// left it instead of always reverting to the hardcoded Gemini default.
fn last_service_file(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_local_data_dir().ok().map(|p| p.join("last_service.txt"))
}

fn read_last_service(app: &AppHandle) -> String {
    if let Some(p) = last_service_file(app) {
        if let Ok(s) = std::fs::read_to_string(&p) {
            let trimmed = s.trim();
            if service_info(trimmed).is_some() {
                return trimmed.to_string();
            }
        }
    }
    "gemini".to_string()
}

fn write_last_service(app: &AppHandle, service: &str) {
    if let Some(p) = last_service_file(app) {
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(p, service);
    }
}

/// Returned to chrome's main.js on boot so the active tab matches what the
/// AI webview is actually rendering after a restart.
#[tauri::command]
fn get_initial_service(app: AppHandle) -> String {
    read_last_service(&app)
}

// ─── Deepgram API key persistence ──────────────────────────────────
// Plain text file in the app's local data dir, chmod 0600. Not as secure
// as Keychain but good enough for a local-only spike — and trivially
// portable. Falls back to the DEEPGRAM_API_KEY env var so dev workflows
// that source .env keep working untouched. UI-configured key wins.

fn api_key_file(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_local_data_dir().ok().map(|p| p.join("deepgram_api_key.txt"))
}

fn read_stored_api_key(app: &AppHandle) -> Option<String> {
    let p = api_key_file(app)?;
    let s = std::fs::read_to_string(&p).ok()?;
    let trimmed = s.trim().to_string();
    if trimmed.is_empty() { None } else { Some(trimmed) }
}

fn write_stored_api_key(app: &AppHandle, key: &str) -> Result<(), String> {
    let p = api_key_file(app).ok_or_else(|| "no app data dir".to_string())?;
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&p, key).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(&p) {
            let mut perms = meta.permissions();
            perms.set_mode(0o600);
            let _ = std::fs::set_permissions(&p, perms);
        }
    }
    Ok(())
}

fn clear_stored_api_key(app: &AppHandle) -> Result<(), String> {
    if let Some(p) = api_key_file(app) {
        if p.exists() {
            std::fs::remove_file(&p).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Resolution order: UI-configured key → DEEPGRAM_API_KEY env. Exposed
/// to the listen module so spawn_sidecar can inject it.
pub fn resolve_deepgram_api_key(app: &AppHandle) -> Option<String> {
    read_stored_api_key(app)
        .or_else(|| std::env::var("DEEPGRAM_API_KEY").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Returned to config.html on load. Reveals only enough metadata to
/// confirm a key is set (length + last 4 chars), never the full secret.
#[tauri::command]
fn get_api_key_status(app: AppHandle) -> serde_json::Value {
    let stored = read_stored_api_key(&app);
    let env_key = std::env::var("DEEPGRAM_API_KEY").ok().filter(|s| !s.trim().is_empty());
    let effective = stored.clone().or_else(|| env_key.clone());

    let (configured, masked, source) = match (&stored, &env_key) {
        (Some(k), _) => (true, mask_key(k), "stored"),
        (None, Some(k)) => (true, mask_key(k), "env"),
        (None, None) => (false, String::new(), "none"),
    };

    serde_json::json!({
        "configured": configured,
        "masked": masked,
        "source": source,
        "length": effective.as_ref().map(|s| s.len()).unwrap_or(0),
    })
}

fn mask_key(key: &str) -> String {
    let k = key.trim();
    if k.len() <= 4 { return "*".repeat(k.len()); }
    let last = &k[k.len() - 4..];
    format!("{}{}", "•".repeat(8), last)
}

#[tauri::command]
fn set_api_key(key: String, app: AppHandle) -> Result<(), String> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err("key is empty".into());
    }
    // Deepgram keys are 40 hex chars in practice; allow 32-128 to be
    // permissive against future formats. Reject obvious garbage.
    if trimmed.len() < 32 || trimmed.len() > 128 {
        return Err(format!("key length {} outside expected 32..=128", trimmed.len()));
    }
    if !trimmed.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("key contains unexpected characters".into());
    }
    write_stored_api_key(&app, trimmed)?;
    // Hot-reload the sidecar so the new key takes effect immediately if
    // Listen Mode is currently running.
    let state = app.state::<ListenState>();
    let active = *state.active.lock().unwrap();
    if active {
        let lang = state.language.lock().unwrap().clone();
        drop(state); // release the State borrow before re-acquiring inside the helper
        listen::restart_sidecar_silently(&app, &lang)?;
    }
    // Broadcast so chrome can drop the `no-key` class and unhide LSTN/MULTI
    // without polling. Payload mirrors get_api_key_status so the receiver
    // only needs one event shape.
    let _ = app.emit("api-key-changed", get_api_key_status(app.clone()));
    Ok(())
}

#[tauri::command]
fn clear_api_key(app: AppHandle) -> Result<(), String> {
    clear_stored_api_key(&app)?;
    // If LSTN was running with the stored key, kill it — env-var fallback
    // may not exist and we don't want the sidecar to silently fail.
    let state = app.state::<ListenState>();
    let active = *state.active.lock().unwrap();
    if active {
        let _ = listen::stop_listen(app.clone(), state);
    }
    // Notify chrome so LSTN/MULTI hide again if there's no env-var fallback.
    let _ = app.emit("api-key-changed", get_api_key_status(app.clone()));
    Ok(())
}

#[tauri::command]
async fn open_api_key_config(app: AppHandle) -> Result<(), String> {
    let label = "api-key-config";
    if let Some(win) = app.get_webview_window(label) {
        let _ = win.show();
        let _ = win.set_focus();
        return Ok(());
    }
    // CRITICAL on Windows: this command MUST be `async fn`. A synchronous
    // command that calls `WebviewWindowBuilder::build()` while WebView2's
    // message pump is busy with the parent overlay deadlocks the renderer
    // (docs.rs/tauri WebviewWindowBuilder note + github.com/tauri-apps/
    // tauri/issues/12982). The async wrapper hops off the WM-pump thread
    // and Tauri schedules the build on a runtime that's free to dispatch
    // window-creation messages.
    //
    // Also: build `.visible(true)`. The wry hidden-window initialization
    // bug (github.com/tauri-apps/wry/issues/1639, fixed in wry 0.54 which
    // Tauri 2.11.1 doesn't yet ship) means visible(false)+WebView2 leaves
    // the controller in a half-attached state, so any subsequent win32
    // call against the HWND (SetWindowDisplayAffinity, SetWindowPos) is
    // a coin-flip between no-op and renderer crash. The trade-off is a
    // brief snap when JS resizes to fit content — acceptable vs. crash.
    let win = tauri::webview::WebviewWindowBuilder::new(
        &app,
        label,
        WebviewUrl::App("config.html".into()),
    )
    .title("DEEPGRAM // API KEY")
    .inner_size(380.0, 380.0)
    .resizable(false)
    .center()
    .focused(true)
    .always_on_top(true)
    .decorations(false)
    .skip_taskbar(true)
    .visible(true)
    .background_color(SUBSTRATE)
    .build()
    .map_err(|e| e.to_string())?;

    // Defer the win32 hardening so the CoreWebView2Controller has time to
    // finish attaching. Calling `SetWindowDisplayAffinity` against a half-
    // attached controller throws COMException "group or resource not in the
    // correct state" (github.com/MicrosoftEdge/WebView2Feedback/issues/841).
    // 150ms is empirical — long enough for WebView2 to settle on a cold
    // launch, short enough to be invisible to the user reaching for the key
    // input.
    let win_for_harden = win.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        let w = win_for_harden.clone();
        let _ = win_for_harden.run_on_main_thread(move || {
            platform::harden_webview_window_at_level(&w, 1001);
        });
    });

    Ok(())
}

#[tauri::command]
fn close_api_key_config(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("api-key-config") {
        let _ = win.close();
    }
    Ok(())
}

/// Called from the config webview once its content has been laid out so the
/// window can shrink/grow to fit. Width is fixed (380 px); height is clamped
/// to a sane range to defend against measurement glitches. Also reveals the
/// window on first call — the builder spawns it hidden to mask the resize.
#[tauri::command]
fn resize_api_key_config(height: f64, app: AppHandle) -> Result<(), String> {
    let Some(win) = app.get_webview_window("api-key-config") else {
        return Ok(());
    };
    let h = height.clamp(180.0, 560.0).round() as u32;
    win.set_size(tauri::Size::Logical(tauri::LogicalSize {
        width: 380.0,
        height: h as f64,
    }))
    .map_err(|e| e.to_string())?;
    // Re-center after resize so the window stays visually anchored.
    let _ = win.center();
    let _ = win.show();
    let _ = win.set_focus();
    Ok(())
}

#[tauri::command]
async fn open_settings(app: AppHandle) -> Result<(), String> {
    let label = "settings";
    if let Some(win) = app.get_webview_window(label) {
        let _ = win.show();
        let _ = win.set_focus();
        return Ok(());
    }
    // Same Windows WebView2 caveats as `open_api_key_config`: must be `async fn`
    // to avoid the WM-pump deadlock, and built `.visible(true)` so wry's hidden-
    // window init bug (wry#1639 / WebView2 issue 841) doesn't half-attach the
    // CoreWebView2Controller. The 150ms harden defer matches.
    let win = tauri::webview::WebviewWindowBuilder::new(
        &app,
        label,
        WebviewUrl::App("settings.html".into()),
    )
    .title("DEVOPS // SETTINGS")
    .inner_size(360.0, 240.0)
    .resizable(false)
    .center()
    .focused(true)
    .always_on_top(true)
    .decorations(false)
    .skip_taskbar(true)
    .visible(true)
    .background_color(SUBSTRATE)
    .build()
    .map_err(|e| e.to_string())?;

    let win_for_harden = win.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        let w = win_for_harden.clone();
        let _ = win_for_harden.run_on_main_thread(move || {
            platform::harden_webview_window_at_level(&w, 1001);
        });
    });

    Ok(())
}

#[tauri::command]
fn close_settings(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.close();
    }
    Ok(())
}

#[tauri::command]
fn resize_settings(height: f64, app: AppHandle) -> Result<(), String> {
    let Some(win) = app.get_webview_window("settings") else {
        return Ok(());
    };
    let h = height.clamp(160.0, 480.0).round() as u32;
    win.set_size(tauri::Size::Logical(tauri::LogicalSize {
        width: 360.0,
        height: h as f64,
    }))
    .map_err(|e| e.to_string())?;
    let _ = win.center();
    let _ = win.show();
    let _ = win.set_focus();
    Ok(())
}

#[tauri::command]
fn switch_service(service: String, app: AppHandle) -> Result<(), String> {
    let (url, label, id) = service_info(&service)
        .ok_or_else(|| format!("unknown service: {}", service))?;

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
    webview.eval(&nav_js).map_err(|e| e.to_string())?;

    // Only persist the new service AFTER the navigation eval succeeded.
    // If we wrote earlier and the eval failed, a restart would land on a
    // service the user never actually reached.
    write_last_service(&app, id);
    Ok(())
}

/// Inject text into the AI service's chat input. Service-specific selectors
/// first (Gemini's Quill, GPT/Claude's ProseMirror); generic largest-visible
/// fallback if none match. Uses a scoped Range (not document-wide selectAll)
/// so we don't accidentally select the page. Fires InputEvent w/ inputType so
/// Quill and ProseMirror update their internal models. Never presses Enter.
#[tauri::command]
fn inject_into_ai(
    text: String,
    app: AppHandle,
    state: tauri::State<InjectMode>,
) -> Result<(), String> {
    let ai = app
        .webviews()
        .get("ai")
        .cloned()
        .ok_or_else(|| "ai webview not found".to_string())?;
    let append = *state.0.lock().unwrap();
    let payload = serde_json::to_string(&text).map_err(|e| e.to_string())?;
    let append_js = if append { "true" } else { "false" };
    let script = format!(
        r#"(() => {{
            const text = {payload};
            const append = {append_js};

            // 1) Service-specific selectors (tried in order).
            //    Gemini: rich-textarea > .ql-editor (Quill)
            //    GPT:    #prompt-textarea  (ProseMirror)
            //    Claude: div.ProseMirror[contenteditable="true"]
            const specific =
                document.querySelector('rich-textarea .ql-editor') ||
                document.querySelector('rich-textarea [contenteditable="true"]') ||
                document.querySelector('#prompt-textarea') ||
                document.querySelector('div.ProseMirror[contenteditable="true"]');

            let el = specific;

            // 2) Fallback: largest visible editable on-screen.
            if (!el) {{
                const candidates = Array.from(document.querySelectorAll(
                  'textarea, [contenteditable=""], [contenteditable="true"], input[type="text"]'
                )).filter(c => {{
                  const r = c.getBoundingClientRect();
                  return r.width > 100 && r.height > 20
                      && r.top >= 0 && r.bottom <= innerHeight;
                }});
                if (candidates.length === 0) return false;
                candidates.sort((a, b) => {{
                  const ra = a.getBoundingClientRect(), rb = b.getBoundingClientRect();
                  return (rb.width * rb.height) - (ra.width * ra.height);
                }});
                el = candidates[0];
            }}
            if (!el) return false;

            // Re-focus `el` AND park caret at the end. Critical for the
            // user's flow: after inject they often press SEND or keep
            // typing — both require the editor to own DOM focus. But
            // React/ProseMirror/Quill commonly re-render right after
            // `insertText`, kicking focus to <body>. We recover it on the
            // next animation frame, then once more, to outlast any two-
            // pass re-render some editors do (Claude in particular).
            const stickFocus = (target) => {{
                const reattach = () => {{
                    try {{
                        if (document.activeElement !== target) target.focus();
                        if (target.isContentEditable) {{
                            const s = window.getSelection();
                            const r = document.createRange();
                            r.selectNodeContents(target);
                            r.collapse(false);
                            s.removeAllRanges();
                            s.addRange(r);
                        }} else if (typeof target.setSelectionRange === 'function') {{
                            const end = (target.value || '').length;
                            target.setSelectionRange(end, end);
                        }}
                    }} catch (_) {{}}
                }};
                reattach();
                requestAnimationFrame(() => {{
                    reattach();
                    requestAnimationFrame(reattach);
                }});
            }};

            // Plain textarea / input — direct value set.
            if (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT') {{
                el.focus();
                if (append && el.value) {{
                    // Use a space separator when prior content doesn't already
                    // end with whitespace. Avoids "wordword" mashup for the
                    // common case of stitching back-to-back question fragments.
                    const sep = /\s$/.test(el.value) ? '' : ' ';
                    el.value = el.value + sep + text;
                }} else {{
                    el.value = text;
                }}
                el.dispatchEvent(new InputEvent('input', {{
                  bubbles: true, data: text, inputType: 'insertText',
                }}));
                stickFocus(el);
                return true;
            }}

            // Contenteditable path (Quill / ProseMirror / generic).
            el.focus();

            // Scope selection to THIS element only — never document-wide.
            // Append mode: collapse-to-END so insertText appends. Replace
            // mode: keep full-content selection so insertText overwrites.
            const sel = window.getSelection();
            const range = document.createRange();
            range.selectNodeContents(el);
            if (append) range.collapse(false);
            sel.removeAllRanges();
            sel.addRange(range);

            // Compute the actual chunk to insert. In append mode we prepend
            // a space when the editor already has non-whitespace content, so
            // "How do you" + "handle X?" → "How do you handle X?" not
            // "How do youhandle X?".
            let chunk = text;
            if (append) {{
                const current = (el.innerText || el.textContent || '').replace(/ /g, ' ');
                if (current && !/\s$/.test(current)) chunk = ' ' + text;
            }}

            // insertText respects beforeinput, which is what Quill/ProseMirror
            // listen to. Fallback to manual node manipulation if it fails.
            const ok = document.execCommand('insertText', false, chunk);
            if (!ok) {{
                if (!append) {{
                    while (el.firstChild) el.removeChild(el.firstChild);
                }}
                el.appendChild(document.createTextNode(chunk));
            }}

            // Some editors only update on explicit input event.
            el.dispatchEvent(new InputEvent('input', {{
              bubbles: true, data: chunk, inputType: 'insertText',
            }}));
            stickFocus(el);
            return true;
        }})()"#
    );
    ai.eval(&script).map_err(|e| e.to_string())?;
    Ok(())
}

/// Read the current inject mode so the chrome UI can render the CAT chip
/// in its persisted state after a dev rebuild / window reload.
#[tauri::command]
fn get_inject_mode(state: tauri::State<InjectMode>) -> bool {
    *state.0.lock().unwrap()
}

/// Toggle or explicitly set the inject mode. Returns the new state so the
/// caller can update its UI without a separate get.
#[tauri::command]
fn set_inject_mode(
    append: Option<bool>,
    state: tauri::State<InjectMode>,
    app: AppHandle,
) -> bool {
    let mut guard = state.0.lock().unwrap();
    let next = match append {
        Some(v) => v,
        None => !*guard,
    };
    *guard = next;
    // Broadcast so any other webview (teleprompter footer, future UIs)
    // can mirror the state without polling.
    let _ = app.emit("inject-mode-changed", next);
    next
}

/// Programmatically click the active service's send button. Used by the
/// ⌃⌥⌘S global shortcut and the SEND chip. Necessary because:
///   1. Claude has a user setting that makes Enter create a newline instead
///      of sending — many users hit this and don't know about the toggle.
///   2. Even when Enter would send, the user is typically focused on the
///      meeting app (not Claude) when they press the shortcut. A global
///      shortcut can't deliver a synthetic Enter to a background webview's
///      editor reliably, but a programmatic button.click() works because
///      React/Angular `onClick` handlers don't check `isTrusted`.
///
/// Service-specific selectors are tried in order, falling back to a layout
/// heuristic (small rightmost button in the bottom third) if none match.
#[tauri::command]
fn submit_ai_input(app: AppHandle) -> Result<(), String> {
    let ai = app
        .webviews()
        .get("ai")
        .cloned()
        .ok_or_else(|| "ai webview not found".to_string())?;
    let script = r#"(() => {
        // Defensive: ensure the editor is focused before clicking send.
        // Some services keep the send button disabled while their editor
        // believes it has no content (state desync) — touching focus + the
        // selection model forces a beforeinput cycle that re-syncs.
        const input =
            document.querySelector('rich-textarea .ql-editor') ||
            document.querySelector('rich-textarea [contenteditable="true"]') ||
            document.querySelector('#prompt-textarea') ||
            document.querySelector('div.ProseMirror[contenteditable="true"]');
        if (input) {
            try {
                input.focus();
                if (input.isContentEditable) {
                    const s = window.getSelection();
                    const r = document.createRange();
                    r.selectNodeContents(input);
                    r.collapse(false);
                    s.removeAllRanges();
                    s.addRange(r);
                }
            } catch (_) {}
        }

        // Service-specific send button selectors, most specific first.
        // Each chat app rev-bumps these occasionally — keep the list wide.
        const selectors = [
            // Claude
            'button[aria-label="Send Message"]',
            'button[aria-label="Send message"]',
            'button[aria-label="Submit message"]',
            'fieldset button[type="button"][aria-label*="Send" i]',
            // ChatGPT
            'button[data-testid="composer-send-button"]',
            'button[data-testid="send-button"]',
            'button[data-testid="fruitjuice-send-button"]',
            'button[aria-label="Send prompt"]',
            'button[aria-label*="Send message" i]',
            // Gemini
            'button[aria-label="Send message"][mattooltip]',
            'button[aria-label*="Send" i]:not([aria-label*="image" i])',
            'button[mattooltip="Send"]',
            'button[mat-tooltip="Send"]',
        ];
        let btn = null;
        for (const sel of selectors) {
            try {
                const el = document.querySelector(sel);
                if (el && !el.disabled && el.offsetParent !== null) {
                    btn = el;
                    break;
                }
            } catch (_) { /* invalid selector on this service — skip */ }
        }
        // Layout fallback: small square-ish button in the bottom third of
        // the viewport. Chat send buttons are universally ~32-48px, near
        // the input. Excludes wide UI buttons (settings, profile, etc).
        if (!btn) {
            const all = Array.from(document.querySelectorAll('button:not([disabled])'));
            const cands = all.filter(b => {
                if (b.offsetParent === null) return false;
                const r = b.getBoundingClientRect();
                const square = Math.abs(r.width - r.height) < 12;
                return square
                    && r.top > innerHeight * 0.6
                    && r.width >= 24 && r.width <= 56;
            });
            cands.sort((a, b) => {
                const ra = a.getBoundingClientRect(), rb = b.getBoundingClientRect();
                return rb.right - ra.right; // rightmost first
            });
            btn = cands[0];
        }
        if (!btn) return false;
        btn.click();
        return true;
    })()"#;
    ai.eval(script).map_err(|e| e.to_string())?;
    Ok(())
}

/// Focus the active chat input on the AI webview without touching its content.
/// Same selector strategy as inject_into_ai. Used by the ⌃⌥⌘I global shortcut
/// so the user can hand-type a follow-up without leaving the meeting context.
#[tauri::command]
fn focus_ai_input(app: AppHandle) -> Result<(), String> {
    let ai = app
        .webviews()
        .get("ai")
        .cloned()
        .ok_or_else(|| "ai webview not found".to_string())?;
    let script = r#"(() => {
        const el =
            document.querySelector('rich-textarea .ql-editor') ||
            document.querySelector('rich-textarea [contenteditable="true"]') ||
            document.querySelector('#prompt-textarea') ||
            document.querySelector('div.ProseMirror[contenteditable="true"]') ||
            (() => {
              const cands = Array.from(document.querySelectorAll(
                'textarea, [contenteditable=""], [contenteditable="true"], input[type="text"]'
              )).filter(c => {
                const r = c.getBoundingClientRect();
                return r.width > 100 && r.height > 20 && r.top >= 0 && r.bottom <= innerHeight;
              });
              cands.sort((a, b) => {
                const ra = a.getBoundingClientRect(), rb = b.getBoundingClientRect();
                return (rb.width * rb.height) - (ra.width * ra.height);
              });
              return cands[0];
            })();
        if (!el) return false;
        el.focus();
        // For contenteditable, collapse caret to end of existing content so
        // the user can append without first having to click.
        if (el.isContentEditable) {
          const sel = window.getSelection();
          const range = document.createRange();
          range.selectNodeContents(el);
          range.collapse(false);
          sel.removeAllRanges();
          sel.addRange(range);
        }
        return true;
    })()"#;
    ai.eval(script).map_err(|e| e.to_string())?;
    Ok(())
}

/// Clear the active chat input on the AI webview. Same selector strategy as
/// inject_into_ai — service-specific first, then largest-visible fallback.
#[tauri::command]
fn clear_ai_input(app: AppHandle) -> Result<(), String> {
    let ai = app
        .webviews()
        .get("ai")
        .cloned()
        .ok_or_else(|| "ai webview not found".to_string())?;
    let script = r#"(() => {
        const specific =
            document.querySelector('rich-textarea .ql-editor') ||
            document.querySelector('rich-textarea [contenteditable="true"]') ||
            document.querySelector('#prompt-textarea') ||
            document.querySelector('div.ProseMirror[contenteditable="true"]');

        let el = specific;
        if (!el) {
            const candidates = Array.from(document.querySelectorAll(
              'textarea, [contenteditable=""], [contenteditable="true"], input[type="text"]'
            )).filter(c => {
              const r = c.getBoundingClientRect();
              return r.width > 100 && r.height > 20
                  && r.top >= 0 && r.bottom <= innerHeight;
            });
            candidates.sort((a, b) => {
              const ra = a.getBoundingClientRect(), rb = b.getBoundingClientRect();
              return (rb.width * rb.height) - (ra.width * ra.height);
            });
            el = candidates[0];
        }
        if (!el) return false;

        if (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT') {
            el.focus();
            el.value = '';
            el.dispatchEvent(new InputEvent('input', {
              bubbles: true, data: null, inputType: 'deleteContent',
            }));
            return true;
        }

        el.focus();
        const sel = window.getSelection();
        const range = document.createRange();
        range.selectNodeContents(el);
        sel.removeAllRanges();
        sel.addRange(range);

        const ok = document.execCommand('delete', false, null);
        if (!ok) {
            while (el.firstChild) el.removeChild(el.firstChild);
        }
        el.dispatchEvent(new InputEvent('input', {
          bubbles: true, data: null, inputType: 'deleteContent',
        }));
        return true;
    })()"#;
    ai.eval(script).map_err(|e| e.to_string())?;
    Ok(())
}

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
    platform::set_capslock_disabled(stealth_on);
    let _ = app.emit_to("chrome", "stealth-changed", stealth_on);
}

// ─── Global shortcut wiring ──────────────────────────────────────────────────
//
// All shortcuts route through `⌃⌥⌘` (the "Hyper" key) except the legacy
// stealth toggle on `⌘⇧\`. The Hyper combo has zero collisions with Zoom /
// Microsoft Teams / Google Meet, with browsers, and with macOS system
// shortcuts — making it safe to leave registered globally while the user is
// in a video call. Each binding emits a typed event to the relevant webview
// so all decision logic lives in JS where state already is.
//
// Events:
//   shortcut:tab            { index: 1|2|3 }   → chrome
//   shortcut:listen-toggle                     → chrome (reuses #listenToggle click)
//   shortcut:language-cycle                    → chrome (reuses #langCycle click)
//   shortcut:focus-input                       → chrome (forwards to focus_ai_input)
//   shortcut:help-toggle                       → chrome (opens cheat sheet overlay)
//   shortcut:question-prev | next | inject     → teleprompter
fn register_global_shortcuts(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    use Code::*;
    // Hyper modifier prefix: `⌃⌥⌘` on macOS, `Ctrl+Alt+Shift` on Windows.
    // Win+L is hard-coded by Microsoft as lock-workstation, so the Windows
    // build can't use SUPER — Shift is the safe third bit.
    #[cfg(target_os = "macos")]
    const HYPER: Modifiers = Modifiers::CONTROL
        .union(Modifiers::ALT)
        .union(Modifiers::SUPER);
    #[cfg(not(target_os = "macos"))]
    const HYPER: Modifiers = Modifiers::CONTROL
        .union(Modifiers::ALT)
        .union(Modifiers::SHIFT);

    // Stealth toggle — `⌘⇧\` on macOS (legacy, user already trained on it),
    // `Ctrl+Alt+Shift+\` on Windows (Hyper-prefixed for consistency).
    #[cfg(target_os = "macos")]
    let stealth = Shortcut::new(Some(Modifiers::SUPER | Modifiers::SHIFT), Backslash);
    #[cfg(not(target_os = "macos"))]
    let stealth = Shortcut::new(Some(HYPER), Backslash);
    let h = app.clone();
    app.global_shortcut().on_shortcut(stealth, move |_a, s, e| {
        if e.state() == ShortcutState::Pressed && s == &stealth {
            toggle_stealth(&h);
        }
    })?;

    // ⌃⌥⌘L — Listen Mode (Deepgram sidecar) start/stop. Async toggle so we
    // don't block the shortcut callback waiting on network init.
    let listen = Shortcut::new(Some(HYPER), KeyL);
    let h = app.clone();
    app.global_shortcut().on_shortcut(listen, move |_a, s, e| {
        if e.state() != ShortcutState::Pressed || s != &listen { return; }
        let h2 = h.clone();
        tauri::async_runtime::spawn(async move {
            let state = h2.state::<ListenState>();
            let active = *state.active.lock().unwrap();
            let r = if active {
                stop_listen(h2.clone(), state)
            } else {
                start_listen(None, h2.clone(), state).await
            };
            if let Err(e) = r { eprintln!("[listen] hotkey error: {e}"); }
        });
    })?;

    // Hyper+V — legacy SFSpeech meeting verify path. macOS-only (uses Apple
    // Speech.framework). On Windows the Deepgram listen pipeline covers the
    // same use case so we just skip registering this shortcut.
    #[cfg(target_os = "macos")]
    {
        static MEETING_BUSY: AtomicBool = AtomicBool::new(false);
        let meeting = Shortcut::new(Some(HYPER), KeyV);
        let h = app.clone();
        app.global_shortcut().on_shortcut(meeting, move |app_handle, s, e| {
            if e.state() != ShortcutState::Pressed || s != &meeting { return; }
            if MEETING_BUSY.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_err() {
                eprintln!("[meeting] busy — ignored press");
                return;
            }
            let h2 = h.clone();
            let app_inner = app_handle.clone();
            std::thread::Builder::new()
                .name("meeting-toggle".into())
                .spawn(move || {
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let state = app_inner.state::<MeetingState>();
                        let in_progress = state.0.lock().unwrap().is_some();
                        if in_progress {
                            let _ = stop_meeting(h2.clone());
                        } else {
                            let _ = start_meeting("es-AR".into(), "en-US".into(), h2.clone());
                        }
                    }));
                    if let Err(p) = r { eprintln!("[meeting] panic: {p:?}"); }
                    MEETING_BUSY.store(false, Ordering::SeqCst);
                })
                .ok();
        })?;
    }

    // Event-relay shortcuts. Each press fires a Tauri event the receiving
    // webview already listens for. Keeps the Rust side dumb.
    //
    // Tuples: (key, event-name, optional JSON payload).
    let relays: &[(Code, &str, serde_json::Value)] = &[
        (Digit1,    "shortcut:tab",             serde_json::json!({ "index": 1 })),
        (Digit2,    "shortcut:tab",             serde_json::json!({ "index": 2 })),
        (Digit3,    "shortcut:tab",             serde_json::json!({ "index": 3 })),
        (KeyG,      "shortcut:language-cycle",  serde_json::Value::Null),
        (KeyI,      "shortcut:focus-input",     serde_json::Value::Null),
        (KeyA,      "shortcut:inject-mode",     serde_json::Value::Null),
        (KeyC,      "shortcut:clear-input",     serde_json::Value::Null),
        (KeyS,      "shortcut:submit-input",    serde_json::Value::Null),
        (ArrowUp,   "shortcut:question-prev",   serde_json::Value::Null),
        (ArrowDown, "shortcut:question-next",   serde_json::Value::Null),
        (Enter,     "shortcut:question-inject", serde_json::Value::Null),
        // Opacity bump — volume-style controls. Frontend does the math
        // (localStorage source of truth) and invokes `set_app_opacity`.
        (Minus,     "shortcut:opacity-down",    serde_json::Value::Null),
        (Equal,     "shortcut:opacity-up",      serde_json::Value::Null),
    ];

    for (code, event, payload) in relays.iter() {
        let shortcut = Shortcut::new(Some(HYPER), *code);
        let h = app.clone();
        let event_name = (*event).to_string();
        let payload = payload.clone();
        app.global_shortcut().on_shortcut(shortcut, move |_a, s, e| {
            if e.state() != ShortcutState::Pressed || s != &shortcut { return; }
            let _ = h.emit(&event_name, payload.clone());
        })?;
    }

    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_shell::init())
        .manage(StealthState(Mutex::new(false)))
        .manage(ListenState::default())
        .manage(PopupState::default())
        .manage(InjectMode(Mutex::new(false)));

    #[cfg(target_os = "macos")]
    let builder = builder
        .manage(MeetingState(Mutex::new(None)))
        .manage(LocalePrefsState(Mutex::new(LocalePrefs::default())));

    // Two `invoke_handler` calls would replace each other; the macOS branch
    // includes the meeting commands, every other platform omits them.
    #[cfg(target_os = "macos")]
    let builder = builder.invoke_handler(tauri::generate_handler![
        switch_service,
        get_initial_service,
        start_drag,
        drag_window_by,
        window_ready,
        start_meeting,
        stop_meeting,
        start_listen,
        stop_listen,
        set_listen_language,
        get_listen_state,
        toggle_teleprompter,
        set_recall_visible,
        export_recall_bank,
        inject_into_ai,
        clear_ai_input,
        get_permissions_status,
        open_permission_settings,
        open_popup,
        popup_post_message,
        popup_close,
        get_api_key_status,
        set_api_key,
        clear_api_key,
        open_api_key_config,
        close_api_key_config,
        resize_api_key_config,
        is_listen_supported,
        get_hyper_label,
        set_app_opacity,
        open_settings,
        close_settings,
        resize_settings,
        focus_ai_input,
        submit_ai_input,
        get_inject_mode,
        set_inject_mode,
    ]);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.invoke_handler(tauri::generate_handler![
        switch_service,
        get_initial_service,
        drag_window_by,
        window_ready,
        start_listen,
        stop_listen,
        set_listen_language,
        get_listen_state,
        toggle_teleprompter,
        set_recall_visible,
        export_recall_bank,
        inject_into_ai,
        clear_ai_input,
        get_permissions_status,
        open_permission_settings,
        open_popup,
        popup_post_message,
        popup_close,
        get_api_key_status,
        set_api_key,
        clear_api_key,
        open_api_key_config,
        close_api_key_config,
        resize_api_key_config,
        is_listen_supported,
        get_hyper_label,
        set_app_opacity,
        open_settings,
        close_settings,
        resize_settings,
        focus_ai_input,
        submit_ai_input,
        get_inject_mode,
        set_inject_mode,
    ]);

    builder
        .setup(|app| {
            platform::set_activation_accessory(app.handle());
            platform::install_cursor_keeper();

            build_main_window(app.handle())?;

            // AI webview URL polling for diagnostics. `__TAURI__` is not
            // injected into external origins (security boundary), so JS-side
            // event emit doesn't work. Polling `webview.url()` from Rust
            // every 500ms gives us URL transitions in stderr. Set
            // DEVOPS_AI_DEBUG=0 to silence.
            if std::env::var("DEVOPS_AI_DEBUG").unwrap_or_else(|_| "1".into()) != "0" {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let mut last: std::collections::HashMap<String, String> = Default::default();
                    loop {
                        for (label, wv) in handle.webviews().iter() {
                            if label == "chrome" || label == "teleprompter" {
                                continue;
                            }
                            if let Ok(u) = wv.url() {
                                let s = u.to_string();
                                let entry = last.entry(label.clone()).or_default();
                                if *entry != s {
                                    eprintln!("[{label}:url] {s}");
                                    *entry = s;
                                }
                            }
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    }
                });
            }

            // Subtle, unobtrusive tray glyph — no red. macOS uses a template
            // image (black + alpha) so the OS tints it like every other menu-
            // bar icon and it adapts to light/dark automatically. Windows uses
            // a neutral light-gray glyph that stays visible on the dark taskbar
            // without drawing attention.
            #[cfg(target_os = "macos")]
            let icon_bytes: &[u8] = include_bytes!("../icons/tray-mac.png");
            #[cfg(not(target_os = "macos"))]
            let icon_bytes: &[u8] = include_bytes!("../icons/tray-win.png");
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
            // API-key status: "configured" / "needed" suffix is computed
            // at tray-build time. Same staleness caveat as the Permissions
            // snapshot — user can `Reload` (or just open the window once
            // and close it) to refresh. The status string in the label is
            // a small live cue; full editing happens in the config window.
            // On macOS <13 the Deepgram path can't run (sidecar uses
            // ScreenCaptureKit APIs added in macOS 13). Tell the user
            // exactly why instead of offering a config entry that leads
            // to a feature that can't work.
            let supports_listen = listen_supported();
            let (key_label, key_enabled) = if !supports_listen {
                ("Listen Mode requires macOS 13+".to_string(), false)
            } else {
                let key_status = get_api_key_status(app.handle().clone());
                let label = match key_status["source"].as_str().unwrap_or("none") {
                    "stored" => format!("Deepgram API Key  [ {} ]", key_status["masked"].as_str().unwrap_or("•••")),
                    "env"    => "Deepgram API Key  [ env ]".to_string(),
                    _        => "Deepgram API Key  [ not set ]".to_string(),
                };
                (label, true)
            };
            let apikey_item = MenuItem::with_id(app, "apikey", key_label, key_enabled, None::<&str>)?;

            let settings_item =
                MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;

            let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;

            // Permissions submenu — snapshot built at tray creation. Right-click
            // rebuild is not wired yet; user can use `Reload` to pick up changes.
            let perms = listen::get_permissions_status();
            let dot = |s: &str| match s {
                "granted" => "●",
                "denied" | "restricted" => "×",
                _ => "○",
            };
            let perm_str = |k: &str| perms[k].as_str().unwrap_or("?").to_string();
            let mic_item = MenuItem::with_id(
                app,
                "perm:mic",
                format!("{}  Microphone: {}", dot(&perm_str("microphone")), perm_str("microphone")),
                true,
                None::<&str>,
            )?;
            let scr_item = MenuItem::with_id(
                app,
                "perm:screen",
                format!("{}  Screen Recording: {}", dot(&perm_str("screen")), perm_str("screen")),
                true,
                None::<&str>,
            )?;
            let acc_item = MenuItem::with_id(
                app,
                "perm:accessibility",
                format!("{}  Accessibility: {}", dot(&perm_str("accessibility")), perm_str("accessibility")),
                true,
                None::<&str>,
            )?;
            let perms_submenu = Submenu::with_id_and_items(
                app,
                "perms",
                "Permissions",
                true,
                &[&mic_item, &scr_item, &acc_item],
            )?;

            let menu = Menu::with_items(
                app,
                &[
                    &show_item,
                    &hide_item,
                    &reload_item,
                    &stealth_item,
                    &perms_submenu,
                    &apikey_item,
                    &settings_item,
                    &quit_item,
                ],
            )?;

            let _tray = TrayIconBuilder::with_id(TRAY_ID)
                .icon(tray_icon)
                // macOS: render as a template so the menu bar tints it natively
                // (the unobtrusive, system-consistent look). No-op elsewhere.
                .icon_as_template(cfg!(target_os = "macos"))
                .tooltip("DevOps Overlay")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => {
                        // Hardening (NSWindowSharingNone / SetWindowDisplayAffinity
                        // + HWND_TOPMOST) persists across hide/show — it's a
                        // per-window flag, not per-visibility. Re-applying from
                        // a tray-menu thread can race WebView2 on Windows and
                        // fail with ERROR_ACCESS_DENIED when another app owns
                        // foreground. The build-time harden is sufficient.
                        if let Some(w) = app.windows().get("main").cloned() {
                            let _ = w.show();
                            let _ = w.set_focus();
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
                    "perm:mic" => listen::permissions::open_settings("microphone"),
                    "perm:screen" => listen::permissions::open_settings("screen"),
                    "perm:accessibility" => listen::permissions::open_settings("accessibility"),
                    "apikey" => {
                        // `open_api_key_config` is now `async fn` to avoid the
                        // Windows WebView2 deadlock — spawn it on the async
                        // runtime instead of trying to drive the future on the
                        // tray-event thread.
                        let app2 = app.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Err(e) = open_api_key_config(app2).await {
                                eprintln!("[apikey] open window failed: {e}");
                            }
                        });
                    }
                    "settings" => {
                        let app2 = app.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Err(e) = open_settings(app2).await {
                                eprintln!("[settings] open window failed: {e}");
                            }
                        });
                    }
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
                                // No re-harden — see "show" handler above.
                            }
                        }
                    }
                })
                .build(app)?;

            register_global_shortcuts(app.handle())?;

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, event| {
            // Restore Caps Lock on any path that ends the app — quit menu,
            // ⌘Q, dock kill, etc. Without this, hidutil leaves the remap
            // sticky for the rest of the login session.
            if matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit) {
                platform::set_capslock_disabled(false);
                // Restore the user's real system cursors (Windows replaced the
                // I-beam/hand/etc bitmaps with the arrow for the stealth lock).
                #[cfg(target_os = "windows")]
                platform::restore_system_cursors();
                #[cfg(target_os = "macos")]
                transcript_storage::wipe_dir();
            }
        });
}
