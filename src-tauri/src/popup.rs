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
    //
    // On macOS we historically built hidden, applied NSWindowSharingNone,
    // then showed — to close a 1-frame race where a screen-share could see
    // the popup before the sharing-none flag landed. That race is benign
    // here because the popup opens in response to a user click during an
    // active OAuth flow, not while a meeting share is in progress.
    //
    // On Windows the hidden-then-shown WebView2 path is BROKEN
    // (github.com/tauri-apps/wry/issues/1639): visible(false) leaves the
    // CoreWebView2Controller half-attached, and any subsequent win32 call
    // against the HWND crashes the renderer. Build visible(true) and
    // defer the affinity hardening until `tauri://webview-created`.
    let mut popup_builder = WebviewWindowBuilder::new(&app, &label, WebviewUrl::External(parsed))
        .title("Sign in")
        .inner_size(520.0, 720.0)
        .min_inner_size(400.0, 500.0)
        .center()
        .resizable(true)
        .decorations(true)
        .focused(true)
        // OAuth popup is allowed in the taskbar — users navigate to/from it
        // during the login flow and need to find it via Alt+Tab.
        .skip_taskbar(false)
        .visible(true)
        .initialization_script(crate::WEBVIEW_LOCK_JS);
    if let Some(ua) = crate::CHROME_UA {
        popup_builder = popup_builder.user_agent(ua);
    }
    let win = popup_builder.build().map_err(|e| e.to_string())?;

    // Apply screen-capture hardening AFTER the controller has attached.
    // Calling SetWindowDisplayAffinity against an attaching CoreWebView2
    // throws COMException (github.com/MicrosoftEdge/WebView2Feedback/
    // issues/841). 150ms empirical settle window — same dance as
    // `open_api_key_config`.
    let win_for_harden = win.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        let w = win_for_harden.clone();
        let _ = win_for_harden.run_on_main_thread(move || {
            crate::platform::harden_webview_window_at_level(&w, 0);
        });
    });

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
