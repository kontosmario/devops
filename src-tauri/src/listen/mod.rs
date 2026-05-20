// src-tauri/src/listen/mod.rs
//
// Lifecycle of the DeepgramLive sidecar.
// Spawns the signed binary, reads newline-delimited JSON from its stdout,
// and emits each event to the webviews via `app.emit`.
// Starting while already running stops the previous instance first.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_shell::ShellExt;
use tauri_plugin_shell::process::{CommandChild, CommandEvent};

pub mod permissions;

fn listen_unsupported_message() -> String {
    #[cfg(target_os = "macos")]
    {
        "Listen Mode requires macOS 13 or later".to_string()
    }
    #[cfg(target_os = "windows")]
    {
        "Listen Mode requires Windows 10 build 19041 (May 2020 Update) or newer".to_string()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        "Listen Mode is not supported on this platform".to_string()
    }
}

pub struct ListenState {
    pub child: Mutex<Option<CommandChild>>,
    pub language: Mutex<String>,
    pub active: Mutex<bool>,
    // Monotonic id of the latest spawn. The reader task captures its own id
    // and only mutates shared state / emits "active:false" if it still matches.
    // Prevents an old reader's Terminated event from clobbering a new run.
    pub generation: AtomicU64,
}

impl Default for ListenState {
    fn default() -> Self {
        Self {
            child: Mutex::new(None),
            language: Mutex::new("multi".to_string()),
            active: Mutex::new(false),
            generation: AtomicU64::new(0),
        }
    }
}

/// Spawn the sidecar at the given language. Inserts the child into state,
/// captures the new generation token, and starts the stdout-reader task.
/// Caller decides whether to emit `listen:state` afterward (loud vs silent
/// restart). On natural sidecar exit the reader emits `listen:state`
/// regardless — that's a real state change the UI needs to see.
fn spawn_sidecar(
    app: &AppHandle,
    state: &State<'_, ListenState>,
    language: &str,
) -> Result<(), String> {
    // Resolve API key here (not at compile time, not from inherited env
    // alone) so the user-configured key from the tray's API-key config
    // window takes effect immediately. Hard-fail with a clear message
    // when nothing is configured — the sidecar would otherwise spin and
    // emit an opaque ws-error.
    let api_key = crate::resolve_deepgram_api_key(app).ok_or_else(|| {
        "Deepgram API key not configured. Open the tray menu \
        → Deepgram API Key… to set one."
            .to_string()
    })?;

    let shell = app.shell();
    let cmd = shell
        .sidecar("DeepgramLive")
        .map_err(|e| format!("sidecar lookup failed: {e}"))?
        .args(["--language", language])
        .env("DEEPGRAM_API_KEY", api_key);

    let (mut rx, child) = cmd.spawn().map_err(|e| format!("spawn failed: {e}"))?;

    let gen = state.generation.fetch_add(1, Ordering::SeqCst) + 1;
    *state.child.lock().unwrap() = Some(child);
    *state.active.lock().unwrap() = true;

    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(event) = rx.recv().await {
            match event {
                CommandEvent::Stdout(bytes) => {
                    if let Ok(s) = std::str::from_utf8(&bytes) {
                        for line in s.split('\n') {
                            let line = line.trim();
                            if line.is_empty() { continue; }
                            if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
                                let _ = app_handle.emit("listen:event", value);
                            }
                        }
                    }
                }
                CommandEvent::Stderr(bytes) => {
                    if let Ok(s) = std::str::from_utf8(&bytes) {
                        eprintln!("[deepgram:stderr] {}", s.trim_end());
                    }
                }
                CommandEvent::Terminated(payload) => {
                    let code = payload.code.unwrap_or(-1);
                    if let Some(state) = app_handle.try_state::<ListenState>() {
                        let current = state.generation.load(Ordering::SeqCst);
                        if current == gen {
                            *state.active.lock().unwrap() = false;
                            *state.child.lock().unwrap() = None;
                            let _ = app_handle.emit(
                                "listen:state",
                                serde_json::json!({ "active": false, "code": code }),
                            );
                        }
                    }
                    break;
                }
                _ => {}
            }
        }
    });

    Ok(())
}

/// Kill the currently-running sidecar (if any) without emitting any state
/// event. Bumps generation so the dying reader's Terminated arm becomes a
/// no-op. Used for silent restarts (e.g. language change) where the UI
/// should not see an active:false flicker.
fn kill_sidecar_silent(state: &State<'_, ListenState>) {
    state.generation.fetch_add(1, Ordering::SeqCst);
    if let Some(child) = state.child.lock().unwrap().take() {
        let _ = child.kill();
    }
}

/// Public silent restart, exposed for callers outside this module (e.g.
/// when the user updates the API key from the config window — we want
/// the new key to take effect without flickering the teleprompter off
/// and back on). Returns a fresh spawn_sidecar error if anything fails.
pub fn restart_sidecar_silently(app: &AppHandle, language: &str) -> Result<(), String> {
    let state = app.state::<ListenState>();
    kill_sidecar_silent(&state);
    spawn_sidecar(app, &state, language)
}

#[tauri::command]
pub async fn start_listen(
    language: Option<String>,
    app: AppHandle,
    state: State<'_, ListenState>,
) -> Result<(), String> {
    // Defensive: bail before spawning the Swift sidecar if the host macOS
    // is too old. SCK's capturesAudio + excludesCurrentProcessAudio are
    // macOS 13+; on Monterey the sidecar dyld-crashes on first call and
    // the user sees a confusing silent failure. UI already hides LSTN on
    // unsupported macOS — this gate exists in case the command is invoked
    // some other way (devtools, future plugin, etc).
    if !crate::listen_supported() {
        return Err(listen_unsupported_message());
    }
    // Stop any prior run first (loud — emits active:false).
    stop_listen_inner(&app, &state)?;

    let lang = language.unwrap_or_else(|| state.language.lock().unwrap().clone());
    *state.language.lock().unwrap() = lang.clone();

    spawn_sidecar(&app, &state, &lang)?;
    let _ = app.emit(
        "listen:state",
        serde_json::json!({ "active": true, "language": lang }),
    );
    Ok(())
}

#[tauri::command]
pub fn stop_listen(app: AppHandle, state: State<'_, ListenState>) -> Result<(), String> {
    stop_listen_inner(&app, &state)
}

fn stop_listen_inner(app: &AppHandle, state: &State<'_, ListenState>) -> Result<(), String> {
    // Bump generation so the soon-to-die reader's Terminated arm becomes a no-op.
    state.generation.fetch_add(1, Ordering::SeqCst);
    if let Some(child) = state.child.lock().unwrap().take() {
        let _ = child.kill();
    }
    *state.active.lock().unwrap() = false;
    let _ = app.emit("listen:state", serde_json::json!({ "active": false }));
    Ok(())
}

#[tauri::command]
pub async fn set_listen_language(
    language: String,
    app: AppHandle,
    state: State<'_, ListenState>,
) -> Result<(), String> {
    if !crate::listen_supported() {
        return Err(listen_unsupported_message());
    }
    *state.language.lock().unwrap() = language.clone();
    let active = *state.active.lock().unwrap();
    if !active {
        return Ok(());
    }
    // SILENT RESTART. The sidecar's WebSocket query string is fixed at
    // spawn time, so changing language requires a relaunch. But from the
    // UI's perspective listen stays "active" through the swap — emitting
    // active:false then active:true would make the frontend tear down
    // the teleprompter webview + shrink the window then rebuild + grow
    // it, visible as a hard flicker every time the user cycles
    // MULTI/ES/EN. We bump the generation so the old reader's terminate
    // arm goes silent, kill+respawn without any listen:state emit, and
    // notify the UI only of the language change.
    kill_sidecar_silent(&state);
    spawn_sidecar(&app, &state, &language)?;
    let _ = app.emit(
        "listen:state",
        serde_json::json!({ "active": true, "language": language }),
    );
    Ok(())
}

#[tauri::command]
pub fn get_listen_state(state: State<'_, ListenState>) -> serde_json::Value {
    serde_json::json!({
        "active": *state.active.lock().unwrap(),
        "language": *state.language.lock().unwrap(),
    })
}

#[tauri::command]
pub fn get_permissions_status() -> serde_json::Value {
    serde_json::json!({
        "microphone": permissions::microphone_status(),
        "screen": permissions::screen_capture_status(),
        "accessibility": permissions::accessibility_status(),
    })
}

#[tauri::command]
pub fn open_permission_settings(which: String) -> Result<(), String> {
    permissions::open_settings(&which);
    Ok(())
}
