// src-tauri/src/popup.rs
//
// OAuth popup bridge. The AI webview's `window.open` is overridden to invoke
// `open_popup`, which creates a new Tauri WebviewWindow at the given URL.
// The popup's `window.opener.postMessage` is overridden to invoke
// `popup_post_message`, which fans the data out as a `popup:message` event
// the parent webview listens to and re-dispatches as a real MessageEvent.
// `popup_close` closes the popup window and notifies the parent.
//
// The popup window's label follows the pattern `auth-popup-<popupId>` so
// the init script can detect popup-mode and the capability scope can use a
// `auth-popup-*` glob match.

use std::collections::HashMap;
use std::sync::Mutex;
use tauri::{
    webview::WebviewWindowBuilder, AppHandle, Emitter, Manager, WebviewUrl,
};

/// popup_id -> parent webview label (so we can route messages back).
#[derive(Default)]
pub struct PopupState {
    pub registry: Mutex<HashMap<String, String>>,
}

fn popup_label(popup_id: &str) -> String {
    format!("auth-popup-{popup_id}")
}

/// Create a new webview window hosting the OAuth IdP login page.
#[tauri::command]
pub async fn open_popup(
    popup_id: String,
    url: String,
    parent_label: String,
    app: AppHandle,
    state: tauri::State<'_, PopupState>,
) -> Result<(), String> {
    let parsed: url::Url = url::Url::parse(&url).map_err(|e| e.to_string())?;
    let label = popup_label(&popup_id);

    if app.get_webview_window(&label).is_some() {
        return Ok(());
    }

    {
        let mut reg = state.registry.lock().unwrap();
        reg.insert(popup_id.clone(), parent_label.clone());
    }

    let popup_id_for_close = popup_id.clone();
    let parent_for_close = parent_label.clone();
    let app_for_close = app.clone();

    // The popup webview MUST carry the same init script as the AI webview so:
    //   1. window.opener.postMessage relays to the parent via popup_post_message
    //   2. window.close calls popup_close instead of trying to close a popup
    //      that wasn't actually opened by JS
    //   3. The role-detection logic (__isPopup) sees the auth-popup-* label
    // Same UA so the IdP doesn't reject WKWebView's default.
    // Build the window HIDDEN first so we close the race between window
    // creation and `setSharingType:None`. Otherwise there's a ~1 frame window
    // (~33ms at 30fps capture) where a screen share could see the popup
    // before NSWindowSharingNone is applied. We harden, then explicitly show.
    let win = WebviewWindowBuilder::new(&app, &label, WebviewUrl::External(parsed))
        .title("Sign in")
        .inner_size(520.0, 720.0)
        .min_inner_size(400.0, 500.0)
        .center()
        .resizable(true)
        .decorations(true)
        .focused(false) // focus AFTER harden+show, not at build time
        .visible(false)
        .user_agent(crate::CHROME_UA)
        .initialization_script(crate::WEBVIEW_LOCK_JS)
        .build()
        .map_err(|e| e.to_string())?;

    // Mirror the main overlay's cover: NSWindowSharingNone so the OAuth
    // popup never appears on Meet/Teams/Zoom screen share. Kept at normal
    // window level (0) — the popup is a regular decorated window the user
    // moves around freely; only the screen-share path is suppressed.
    #[cfg(target_os = "macos")]
    if let Ok(ptr) = win.ns_window() {
        crate::harden_ns_window_at_level(ptr, 0);
    }

    // Now safe to surface: sharing-none is applied, the first paint will
    // already be excluded from any concurrent screen capture session.
    let _ = win.show();
    let _ = win.set_focus();

    // Notify the parent if the user closes the popup window manually
    // (via the OS close button) so it can clean up its popup proxy.
    win.on_window_event(move |event| {
        if let tauri::WindowEvent::CloseRequested { .. } = event {
            eprintln!(
                "[popup] CloseRequested popup_id={popup_id_for_close} (OS close or JS-triggered)"
            );
            if let Some(state) = app_for_close.try_state::<PopupState>() {
                state.registry.lock().unwrap().remove(&popup_id_for_close);
            }
            let _ = app_for_close.emit_to(
                parent_for_close.clone(),
                "popup:closed",
                serde_json::json!({ "popupId": popup_id_for_close }),
            );
        }
    });

    Ok(())
}

/// Relay `window.opener.postMessage(data, origin)` from the popup to its
/// parent webview as a `popup:message` event with the original popup id.
#[tauri::command]
pub fn popup_post_message(
    popup_id: String,
    data: serde_json::Value,
    sender_origin: String,
    target_origin: String,
    app: AppHandle,
    state: tauri::State<'_, PopupState>,
) -> Result<(), String> {
    let parent = state
        .registry
        .lock()
        .unwrap()
        .get(&popup_id)
        .cloned()
        .ok_or_else(|| format!("unknown popup_id: {popup_id}"))?;
    let preview = serde_json::to_string(&data).unwrap_or_default();
    let preview = if preview.len() > 200 { &preview[..200] } else { &preview };
    eprintln!(
        "[popup] post_message popup_id={popup_id} sender={sender_origin} target={target_origin} data={preview}"
    );
    app.emit_to(
        parent,
        "popup:message",
        serde_json::json!({
            "popupId": popup_id,
            "data": data,
            "senderOrigin": sender_origin,
            "targetOrigin": target_origin,
        }),
    )
    .map_err(|e| e.to_string())
}

/// Close the popup window, drop its registration, and notify the parent.
#[tauri::command]
pub fn popup_close(
    popup_id: String,
    app: AppHandle,
    state: tauri::State<'_, PopupState>,
) -> Result<(), String> {
    eprintln!("[popup] popup_close invoked from JS popup_id={popup_id}");
    let parent = state.registry.lock().unwrap().remove(&popup_id);
    if let Some(parent_label) = parent {
        let _ = app.emit_to(
            parent_label,
            "popup:closed",
            serde_json::json!({ "popupId": popup_id }),
        );
    }
    let label = popup_label(&popup_id);
    if let Some(win) = app.get_webview_window(&label) {
        let _ = win.close();
    }
    Ok(())
}
