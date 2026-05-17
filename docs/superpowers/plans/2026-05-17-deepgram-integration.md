# Deepgram Listen Mode — Tauri Spike Integration Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Integrate the validated `deepgram-live` Swift CLI as a Tauri **sidecar** inside the existing devops-spike app, exposing a togglable Listen Mode that streams system-audio transcription, surfaces interviewer questions in a teleprompter webview, and one-click-injects them into the active AI service (Claude / Gemini / GPT) input.

**Architecture:** The Rust backend spawns the existing signed `DeepgramLive` Mach-O binary as a sidecar child process and parses newline-delimited JSON from its stdout. Events fan out via Tauri's `emit_to` to a new **teleprompter** child webview that lives on the right rail (110 px wide) when Listen Mode is active. The window grows 430 → 540 px on toggle, the chrome webview stretches to span the new width, and a new teleprompter webview is added as a child. Click-to-inject goes back through a Rust command that evals JS inside the `ai` webview. The old SFSpeechRecognizer "meeting" path is left intact — Listen Mode is additive.

**Tech Stack:** Tauri 2.x · Rust (existing objc-rs + serde stack) · `tauri-plugin-shell` for sidecar spawn · `tokio` async streams for stdout reading · vanilla HTML/CSS/JS for all webviews · existing JetBrains Mono / tactical-telemetry register · DeepgramLive Swift CLI (already signed with `DevOps Spike Local CodeSign`).

---

## File Structure

**DeepgramLive Swift binary** (`~/apps/devops-spike/deepgram-live/`):
- `main.swift` — emit JSON Lines + `--language` CLI arg (one-time change)

**devops-spike Tauri app** (`~/apps/devops-spike/`):
- `src-tauri/Cargo.toml` — add `tauri-plugin-shell` + `tokio` features
- `src-tauri/tauri.conf.json` — register sidecar via `bundle.externalBin`
- `src-tauri/binaries/DeepgramLive-aarch64-apple-darwin` — **NEW** copy/symlink of the signed binary
- `src-tauri/src/listen/mod.rs` — **NEW** sidecar lifecycle, JSON parser, event emitter
- `src-tauri/src/listen/permissions.rs` — **NEW** macOS TCC status checks (objc FFI; mirrors patterns in `audio/recognizer.rs`)
- `src-tauri/src/lib.rs` — wire `listen` module into the Tauri builder; add commands, tray submenu, window resize logic, new teleprompter webview lifecycle
- `src/index.html` — add LSTN button + language chip into the existing `.chrome__meta` row
- `src/main.js` — handle LSTN click, language cycle, subscribe to `listen:event`, drive UI
- `src/styles.css` — LSTN chip styles + language chip (no new rules outside tactical register)
- `src/teleprompter.html` — **NEW** the right-rail teleprompter document
- `src/teleprompter.js` — **NEW** receives events, renders question list, dispatches inject commands
- `src/teleprompter.css` — **NEW** styling consistent with chrome (scanlines, no border-radius, JetBrains Mono)

**Files NOT touched:**
- Existing `audio/`, `transcript/`, `start_meeting`, `stop_meeting` paths — left intact and untouched. Listen Mode is a parallel feature.
- `Sidebar` etc. (no such file in spike)

---

## Phase 0: Preflight

### Task 0.1: Verify DeepgramLive is built + signed with the stable cert

**Files:**
- Inspect: `~/apps/devops-spike/deepgram-live/build/DeepgramLive.app/Contents/MacOS/DeepgramLive`

- [ ] **Step 1: Confirm binary + cert**

```bash
codesign -dv ~/apps/devops-spike/deepgram-live/build/DeepgramLive.app 2>&1 | grep Authority
```
Expected: `Authority=DevOps Spike Local CodeSign`. If you see `Signature=adhoc`, run `./setup-cert.sh` then `./run.sh` in the deepgram-live folder once to rebuild.

- [ ] **Step 2: Confirm Tauri dev mode still boots**

```bash
cd ~/apps/devops-spike && npm run tauri dev
```
Expected: chrome window appears, tabs switch services, no console errors. Quit with `⌘Q`. We just want a clean baseline.

---

## Phase 1: Swift binary — JSON Lines + `--language` CLI

Reason: The current Swift binary prints human-readable text. The Rust backend needs deterministic, machine-readable events.

### Task 1.1: Add `--language` CLI argument

**Files:**
- Modify: `~/apps/devops-spike/deepgram-live/main.swift`

- [ ] **Step 1: Replace the hardcoded language constant**

Find:
```swift
let language: String = "multi"       // nova-3 autodetects per utterance (es, en, pt, etc.)
```

Replace with:
```swift
let language: String = {
    let args = CommandLine.arguments
    if let idx = args.firstIndex(of: "--language"), idx + 1 < args.count {
        return args[idx + 1]
    }
    return "multi"
}()
```

### Task 1.2: JSON Lines emitter + replace text prints

**Files:**
- Modify: `~/apps/devops-spike/deepgram-live/main.swift`

Event schema (one JSON per line, `\n` terminated):
```json
{"type":"status","event":"capture_started","details":"lang=es"}
{"type":"status","event":"ws_open","details":"model=nova-3"}
{"type":"status","event":"ws_closed","details":"code=1011"}
{"type":"question","speaker":0,"count":1,"text":"What is X?"}
{"type":"transcript","speaker":1,"text":"I think..."}
{"type":"vad","dropped":4300,"sent":3578,"voicedPct":45.4}
{"type":"error","message":"Screen Recording denied"}
```

- [ ] **Step 1: Add the emitter helper near `setvbuf`**

```swift
func emit(_ obj: [String: Any]) {
    guard let data = try? JSONSerialization.data(withJSONObject: obj),
          let s = String(data: data, encoding: .utf8) else { return }
    print(s)
}
```

- [ ] **Step 2: Replace key prints**

`print("[capture] started — opening Deepgram WS now that audio is flowing")` →
```swift
emit(["type": "status", "event": "capture_started",
      "details": "lang=\(language) sampleRate=\(sampleRate)"])
```

`print("[ws] connected — model=\(model) lang=\(language) rate=\(sampleRate)Hz")` →
```swift
emit(["type": "status", "event": "ws_open", "details": "model=\(model)"])
```

`print("[ws] closed code=\(closeCode.rawValue) reason=\(reasonStr)")` →
```swift
emit(["type": "status", "event": "ws_closed",
      "details": "code=\(closeCode.rawValue) reason=\(reasonStr)"])
```

Question emission inside the words loop:
```swift
emit(["type": "question", "speaker": sp, "count": count, "text": sentence])
```

VAD stats periodic line:
```swift
emit(["type": "vad",
      "dropped": silencedBuffersDropped,
      "sent": voicedBuffersSent,
      "voicedPct": voicedPct])
```

Errors:
```swift
emit(["type": "error", "message": "Screen Recording denied by macOS."])
```

Keep `setvbuf(stdout, nil, _IOLBF, 0)` so each line flushes immediately.

### Task 1.3: Smoke-test JSON output

**Files:**
- Use: `~/apps/devops-spike/deepgram-live/run.sh`

- [ ] **Step 1: Rebuild + verify each line parses**

```bash
cd ~/apps/devops-spike/deepgram-live
pkill -9 -f DeepgramLive 2>/dev/null
rm -f /tmp/deepgram-live.log
./run.sh
```

Play audio, then in another terminal:
```bash
tail -F /tmp/deepgram-live.log | jq -c .
```
Expected: every line is valid JSON. Status, then ws_open, then transcripts/questions, then vad.

- [ ] **Step 2: Test language CLI directly**

```bash
DEEPGRAM_API_KEY=... ~/apps/devops-spike/deepgram-live/build/DeepgramLive.app/Contents/MacOS/DeepgramLive --language es 2>&1 | head -3
```
Expected: status line includes `lang=es`.

---

## Phase 2: Tauri sidecar registration

### Task 2.1: Place the sidecar at the expected location

**Files:**
- Create: `~/apps/devops-spike/src-tauri/binaries/DeepgramLive-aarch64-apple-darwin` (symlink to the .app binary)

Tauri sidecar convention: `<name>-<target-triple>` in the `binaries/` directory under `src-tauri/`.

- [ ] **Step 1: Make the symlink**

```bash
mkdir -p ~/apps/devops-spike/src-tauri/binaries
ln -sfn ~/apps/devops-spike/deepgram-live/build/DeepgramLive.app/Contents/MacOS/DeepgramLive \
  ~/apps/devops-spike/src-tauri/binaries/DeepgramLive-aarch64-apple-darwin
ls -la ~/apps/devops-spike/src-tauri/binaries/
```
Expected: symlink shows up. We use a symlink so re-builds of the spike auto-update the bundled binary.

### Task 2.2: Register the sidecar in `tauri.conf.json`

**Files:**
- Modify: `~/apps/devops-spike/src-tauri/tauri.conf.json`

- [ ] **Step 1: Add `externalBin` under `bundle`**

Find the `"bundle"` block. Add the `externalBin` array (preserving existing fields):
```json
"bundle": {
  "active": true,
  "targets": "all",
  "externalBin": ["binaries/DeepgramLive"],
  "icon": [
    "icons/32x32.png",
    "icons/128x128.png",
    "icons/128x128@2x.png",
    "icons/icon.icns",
    "icons/icon.ico"
  ]
}
```

Tauri will resolve `binaries/DeepgramLive` to `binaries/DeepgramLive-aarch64-apple-darwin` at runtime based on host triple.

### Task 2.3: Add `tauri-plugin-shell`

**Files:**
- Modify: `~/apps/devops-spike/src-tauri/Cargo.toml`

- [ ] **Step 1: Add dependency**

Under `[dependencies]`:
```toml
tauri-plugin-shell = "2"
tokio = { version = "1", features = ["full"] }
```

(If `tokio` is already a transitive dep, this just promotes it to a direct dep with the features we need.)

- [ ] **Step 2: Verify it builds**

```bash
cd ~/apps/devops-spike && ~/.cargo/bin/cargo check --manifest-path src-tauri/Cargo.toml 2>&1 | tail -5
```
Expected: `Finished` — no errors.

### Task 2.4: Configure shell-plugin permissions

**Files:**
- Inspect/modify: `~/apps/devops-spike/src-tauri/capabilities/*.json`

- [ ] **Step 1: Allow the sidecar to be spawned by name**

```bash
ls ~/apps/devops-spike/src-tauri/capabilities/
```
Open the default capability JSON (likely `default.json` or `main.json`). Add to `permissions`:
```json
"shell:allow-execute",
{
  "identifier": "shell:allow-spawn",
  "allow": [{ "name": "binaries/DeepgramLive", "sidecar": true }]
}
```

If the file structure differs, follow the Tauri 2 docs convention — the key idea is to permit spawning our specific sidecar.

---

## Phase 3: Rust backend — `listen` module

### Task 3.1: Create `listen/mod.rs`

**Files:**
- Create: `~/apps/devops-spike/src-tauri/src/listen/mod.rs`

- [ ] **Step 1: Write the module**

```rust
// src-tauri/src/listen/mod.rs
//
// Lifecycle of the DeepgramLive sidecar.
// Spawns the signed binary, reads newline-delimited JSON from its stdout,
// and emits each event to the `chrome` and `teleprompter` webviews.
// Starting while already running stops the previous instance first.

use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_shell::ShellExt;
use tauri_plugin_shell::process::{CommandChild, CommandEvent};
use serde::{Deserialize, Serialize};

pub mod permissions;

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ListenEvent {
    Status { event: String, details: String },
    Question { speaker: i64, count: i64, text: String },
    Transcript { speaker: i64, text: String },
    Vad { dropped: u64, sent: u64, #[serde(rename = "voicedPct")] voiced_pct: f64 },
    Error { message: String },
}

pub struct ListenState {
    pub child: Mutex<Option<CommandChild>>,
    pub language: Mutex<String>,
    pub active: Mutex<bool>,
}

impl Default for ListenState {
    fn default() -> Self {
        Self {
            child: Mutex::new(None),
            language: Mutex::new("multi".to_string()),
            active: Mutex::new(false),
        }
    }
}

#[tauri::command]
pub async fn start_listen(
    language: Option<String>,
    app: AppHandle,
    state: State<'_, ListenState>,
) -> Result<(), String> {
    // Stop any prior run first.
    stop_listen_inner(&app, &state)?;

    let lang = language.unwrap_or_else(|| state.language.lock().unwrap().clone());
    *state.language.lock().unwrap() = lang.clone();

    let shell = app.shell();
    let cmd = shell
        .sidecar("DeepgramLive")
        .map_err(|e| format!("sidecar lookup failed: {e}"))?
        .args(["--language", &lang]);

    let (mut rx, child) = cmd.spawn().map_err(|e| format!("spawn failed: {e}"))?;
    *state.child.lock().unwrap() = Some(child);
    *state.active.lock().unwrap() = true;

    // Forward state change to the UI.
    let _ = app.emit("listen:state", serde_json::json!({ "active": true, "language": lang }));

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
                    // Swift's fputs(_, stderr) — log on the Rust side for debugging.
                    if let Ok(s) = std::str::from_utf8(&bytes) {
                        eprintln!("[deepgram:stderr] {}", s.trim_end());
                    }
                }
                CommandEvent::Terminated(payload) => {
                    let code = payload.code.unwrap_or(-1);
                    let _ = app_handle.emit(
                        "listen:state",
                        serde_json::json!({ "active": false, "code": code }),
                    );
                    break;
                }
                _ => {}
            }
        }
    });

    Ok(())
}

#[tauri::command]
pub fn stop_listen(app: AppHandle, state: State<'_, ListenState>) -> Result<(), String> {
    stop_listen_inner(&app, &state)
}

fn stop_listen_inner(app: &AppHandle, state: &State<'_, ListenState>) -> Result<(), String> {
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
    *state.language.lock().unwrap() = language.clone();
    let active = *state.active.lock().unwrap();
    if active {
        // Restart with the new language. Deepgram's query string is fixed at spawn.
        start_listen(Some(language), app, state).await
    } else {
        Ok(())
    }
}

#[tauri::command]
pub fn get_listen_state(state: State<'_, ListenState>) -> serde_json::Value {
    serde_json::json!({
        "active": *state.active.lock().unwrap(),
        "language": *state.language.lock().unwrap(),
    })
}
```

### Task 3.2: Wire the module into `lib.rs`

**Files:**
- Modify: `~/apps/devops-spike/src-tauri/src/lib.rs`

- [ ] **Step 1: Declare the module and import its commands**

Near the top, after the existing `use` block:
```rust
mod listen;
use listen::{ListenState, start_listen, stop_listen, set_listen_language, get_listen_state};
```

- [ ] **Step 2: Register the state + plugin**

Find `tauri::Builder::default()`. Update to:
```rust
tauri::Builder::default()
    .plugin(tauri_plugin_shell::init())
    .manage(MeetingState(Mutex::new(None)))
    .manage(LocalePrefsState(Mutex::new(LocalePrefs::default())))
    .manage(ListenState::default())
    .invoke_handler(tauri::generate_handler![
        switch_service,
        start_drag,
        window_ready,
        start_meeting,
        stop_meeting,
        start_listen,
        stop_listen,
        set_listen_language,
        get_listen_state,
        inject_into_ai,           // added in Phase 5
        clear_ai_input,           // added in Phase 5
        toggle_teleprompter,      // added in Phase 4
    ])
    .setup(|app| { ... })
```

(The four extra command names are forward references — added in later phases. Compile only after those tasks complete.)

- [ ] **Step 3: Sanity check the module file compiles**

```bash
cd ~/apps/devops-spike && ~/.cargo/bin/cargo check --manifest-path src-tauri/Cargo.toml 2>&1 | tail -10
```
Expected: errors mention only the forward-referenced commands (`inject_into_ai`, etc.). Those are fine — we'll add them.

---

## Phase 4: Window resize + teleprompter webview

### Task 4.1: Add window resize logic

**Files:**
- Modify: `~/apps/devops-spike/src-tauri/src/lib.rs`

- [ ] **Step 1: Add constants and a resize helper**

Below the existing `WIN_W` / `WIN_H` / `CHROME_H`:
```rust
const WIN_W_LISTEN: f64 = 540.0;
const RAIL_W: f64 = WIN_W_LISTEN - WIN_W; // 110px
```

New function near `build_main_window`:
```rust
fn set_listen_layout(app: &AppHandle, on: bool) -> tauri::Result<()> {
    let win = app.windows().get("main").cloned().ok_or_else(|| {
        tauri::Error::WebviewLabelAlreadyExists("main".into())
    })?;
    let target_w = if on { WIN_W_LISTEN } else { WIN_W };

    // Window must be allowed to grow first — we locked it down on build.
    win.set_min_size(Some(tauri::LogicalSize::new(target_w, WIN_H)))?;
    win.set_max_size(Some(tauri::LogicalSize::new(target_w, WIN_H)))?;
    win.set_size(tauri::LogicalSize::new(target_w, WIN_H))?;

    // Stretch the chrome webview to the new width.
    if let Some(chrome) = app.webviews().get("chrome").cloned() {
        chrome.set_size(tauri::LogicalSize::new(target_w, CHROME_H))?;
    }
    Ok(())
}
```

### Task 4.2: Add/remove the teleprompter webview

**Files:**
- Modify: `~/apps/devops-spike/src-tauri/src/lib.rs`

- [ ] **Step 1: Toggle command**

```rust
#[tauri::command]
fn toggle_teleprompter(on: bool, app: AppHandle) -> Result<(), String> {
    if on {
        set_listen_layout(&app, true).map_err(|e| e.to_string())?;

        // Idempotent: skip if already present.
        if app.webviews().get("teleprompter").is_some() {
            return Ok(());
        }
        let win = app.windows().get("main").cloned().ok_or("main window gone")?;
        let teleprompter_wv = win.add_child(
            tauri::webview::WebviewBuilder::new(
                "teleprompter",
                tauri::WebviewUrl::App("teleprompter.html".into()),
            )
            .background_color(SUBSTRATE),
            tauri::LogicalPosition::new(WIN_W, CHROME_H),
            tauri::LogicalSize::new(RAIL_W, WIN_H - CHROME_H),
        ).map_err(|e| e.to_string())?;
        paint_webview_dark(&teleprompter_wv);
        Ok(())
    } else {
        if let Some(tp) = app.webviews().get("teleprompter").cloned() {
            let _ = tp.close();
        }
        set_listen_layout(&app, false).map_err(|e| e.to_string())?;
        Ok(())
    }
}
```

- [ ] **Step 2: Relax the build_main_window size lock**

In `build_main_window`, change:
```rust
.min_inner_size(WIN_W, WIN_H)
.max_inner_size(WIN_W, WIN_H)
```
to:
```rust
.min_inner_size(WIN_W, WIN_H)
.max_inner_size(WIN_W_LISTEN, WIN_H)
```
(We still keep height fixed; width has two possible values.)

- [ ] **Step 3: Compile sanity**

```bash
cd ~/apps/devops-spike && ~/.cargo/bin/cargo check --manifest-path src-tauri/Cargo.toml 2>&1 | tail -5
```

### Task 4.3: Hook resize into listen lifecycle (frontend-driven)

The frontend will call `invoke('toggle_teleprompter', { on: true })` after `start_listen` succeeds. This keeps the layout change explicit (rather than baked into `start_listen` which should stay focused on the subprocess).

---

## Phase 5: Webview injection (click-to-populate)

### Task 5.1: Rust commands for inject + clear

**Files:**
- Modify: `~/apps/devops-spike/src-tauri/src/lib.rs`

- [ ] **Step 1: Add the commands near `switch_service`**

```rust
#[tauri::command]
fn inject_into_ai(text: String, app: AppHandle) -> Result<(), String> {
    let ai = app.webviews().get("ai").cloned().ok_or("ai webview missing")?;
    let payload = serde_json::to_string(&text).map_err(|e| e.to_string())?;
    let script = format!(r#"(() => {{
        const candidates = Array.from(document.querySelectorAll(
          'textarea, [contenteditable=""], [contenteditable="true"], input[type="text"]'
        )).filter(el => {{
          const r = el.getBoundingClientRect();
          return r.width > 100 && r.height > 20 && r.top >= 0 && r.bottom <= innerHeight;
        }});
        if (candidates.length === 0) return false;
        candidates.sort((a, b) => {{
          const ra = a.getBoundingClientRect(), rb = b.getBoundingClientRect();
          return (rb.width * rb.height) - (ra.width * ra.height);
        }});
        const el = candidates[0];
        el.focus();
        if (el.isContentEditable) {{
          document.execCommand('selectAll', false, null);
          document.execCommand('insertText', false, {payload});
        }} else {{
          el.value = {payload};
          el.dispatchEvent(new Event('input', {{ bubbles: true }}));
        }}
        return true;
    }})()"#);
    ai.eval(&script).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn clear_ai_input(app: AppHandle) -> Result<(), String> {
    let ai = app.webviews().get("ai").cloned().ok_or("ai webview missing")?;
    let script = r#"(() => {
        const el = document.activeElement
          || document.querySelector('textarea, [contenteditable=""], [contenteditable="true"]');
        if (!el) return false;
        el.focus();
        if (el.isContentEditable) {
          document.execCommand('selectAll', false, null);
          document.execCommand('delete', false, null);
        } else {
          el.value = '';
          el.dispatchEvent(new Event('input', { bubbles: true }));
        }
        return true;
    })()"#;
    ai.eval(script).map_err(|e| e.to_string())?;
    Ok(())
}
```

---

## Phase 6: Frontend — chrome bar updates

### Task 6.1: Add LSTN + language chips to `index.html`

**Files:**
- Modify: `~/apps/devops-spike/src/index.html`

- [ ] **Step 1: Inside `.chrome__meta`, after the `chrome__link` span, add:**

```html
<span class="chrome__sep">//</span>
<button
  class="chip chip--listen"
  id="listenToggle"
  type="button"
  aria-pressed="false"
  title="Toggle Listen Mode (⌘⇧L)"
><span class="chrome__bracket">[</span><span class="chip__label">LSTN</span><span class="chrome__bracket">]</span></button>
<button
  class="chip chip--lang"
  id="langCycle"
  type="button"
  title="Cycle language: ES → EN → MULTI"
><span class="chip__label">MULTI</span></button>
```

### Task 6.2: Style the chips (match tactical register)

**Files:**
- Modify: `~/apps/devops-spike/src/styles.css`

- [ ] **Step 1: Append**

```css
.chip {
  background: transparent;
  border: 0;
  color: var(--fg-muted, #7A7A7A);
  font-family: inherit;
  font-size: 10px;
  letter-spacing: 0.15em;
  text-transform: uppercase;
  padding: 0 6px;
  cursor: pointer;
}
.chip:hover { color: var(--fg, #EAEAEA); }

.chip--listen[aria-pressed="true"] {
  color: var(--accent-red, #E61919);
  animation: chip-pulse 1.2s ease-in-out infinite;
}
@keyframes chip-pulse {
  0%, 100% { opacity: 1; }
  50% { opacity: 0.45; }
}
.chip--lang { min-width: 56px; text-align: left; }
```

### Task 6.3: Wire in `main.js`

**Files:**
- Modify: `~/apps/devops-spike/src/main.js`

- [ ] **Step 1: Inside the `DOMContentLoaded` async handler, after the tab switcher block, add:**

```javascript
// ── Listen Mode ────────────────────────────────────────────
const LANGS = ['multi', 'es', 'en'];
const listenBtn = document.getElementById('listenToggle');
const langBtn = document.getElementById('langCycle');
const langLabel = langBtn.querySelector('.chip__label');

let listenActive = false;
let listenLang = 'multi';

async function applyListenState({ active, language }) {
  listenActive = active;
  if (typeof language === 'string') listenLang = language;
  listenBtn.setAttribute('aria-pressed', String(listenActive));
  langLabel.textContent = listenLang.toUpperCase();
  try {
    await invoke('toggle_teleprompter', { on: listenActive });
  } catch (err) {
    console.error('toggle_teleprompter failed', err);
  }
}

// Pull current state on boot.
try {
  const initial = await invoke('get_listen_state');
  await applyListenState(initial);
} catch (err) { console.error('get_listen_state failed', err); }

listenBtn.addEventListener('click', async () => {
  try {
    if (listenActive) {
      await invoke('stop_listen');
    } else {
      await invoke('start_listen', { language: listenLang });
    }
  } catch (err) {
    console.error('listen toggle failed', err);
  }
});

langBtn.addEventListener('click', async () => {
  const idx = LANGS.indexOf(listenLang);
  listenLang = LANGS[(idx + 1) % LANGS.length];
  langLabel.textContent = listenLang.toUpperCase();
  try {
    await invoke('set_listen_language', { language: listenLang });
  } catch (err) { console.error('set_listen_language failed', err); }
});

listen('listen:state', (event) => {
  applyListenState(event.payload || {});
}).catch((err) => console.error('listen:state subscribe failed', err));
```

### Task 6.4: Hotkey `⌘⇧L`

**Files:**
- Modify: `~/apps/devops-spike/src-tauri/src/lib.rs`

- [ ] **Step 1: Register the shortcut in the setup block**

Find the existing `let stealth_shortcut = Shortcut::new(...)` block. Add below it:
```rust
let listen_shortcut =
    Shortcut::new(Some(Modifiers::SUPER | Modifiers::SHIFT), Code::KeyL);
let listen_handle = app.handle().clone();
app.global_shortcut().on_shortcut(listen_shortcut, move |_app, scut, event| {
    if event.state() == ShortcutState::Pressed && scut == &listen_shortcut {
        let h = listen_handle.clone();
        tauri::async_runtime::spawn(async move {
            let state = h.state::<ListenState>();
            let active = *state.active.lock().unwrap();
            if active {
                let _ = stop_listen(h.clone(), state);
            } else {
                let _ = start_listen(None, h.clone(), state).await;
            }
            let _ = h.emit("listen:hotkey-fired", ());
        });
    }
})?;
```

---

## Phase 7: Teleprompter webview content

### Task 7.1: HTML

**Files:**
- Create: `~/apps/devops-spike/src/teleprompter.html`

- [ ] **Step 1: Write the page**

```html
<!doctype html>
<html lang="en">
  <head>
    <meta charset="UTF-8" />
    <title>Teleprompter</title>
    <link rel="stylesheet" href="teleprompter.css" />
    <script type="module" src="/teleprompter.js" defer></script>
  </head>
  <body>
    <header class="rail__head" data-tauri-drag-region>
      <span class="rail__brand">[ QSTNS ]</span>
      <span class="rail__count" id="count">0</span>
      <button class="rail__clear" id="clearBtn" type="button" title="Clear active input">[×]</button>
    </header>
    <ul class="rail__list" id="list" role="listbox" aria-label="Detected questions"></ul>
    <div class="rail__empty" id="empty">↳ listening for questions…</div>
  </body>
</html>
```

### Task 7.2: CSS

**Files:**
- Create: `~/apps/devops-spike/src/teleprompter.css`

- [ ] **Step 1: Write the styles**

```css
:root {
  --bg0: #0A0A0A;
  --bg1: #121212;
  --bg2: #1A1A1A;
  --fg: #EAEAEA;
  --fg-muted: #7A7A7A;
  --fg-dim: #3F3F3F;
  --line: #222222;
  --accent-red: #E61919;
}

* { box-sizing: border-box; margin: 0; padding: 0; }

body {
  background: var(--bg0);
  color: var(--fg);
  font-family: 'JetBrains Mono', 'SF Mono', Menlo, monospace;
  font-size: 11px;
  height: 100vh;
  display: flex;
  flex-direction: column;
  user-select: none;
  cursor: default;
}

/* Subtle scanlines on the chrome only. */
.rail__head {
  background: var(--bg0);
  border-bottom: 1px solid var(--line);
  padding: 6px 8px;
  display: flex;
  align-items: center;
  gap: 6px;
  text-transform: uppercase;
  letter-spacing: 0.15em;
  font-size: 9px;
  position: relative;
  overflow: hidden;
}
.rail__head::after {
  content: '';
  position: absolute; inset: 0;
  background: repeating-linear-gradient(
    to bottom,
    transparent 0,
    transparent 2px,
    rgba(255,255,255,0.02) 2px,
    rgba(255,255,255,0.02) 3px
  );
  pointer-events: none;
}
.rail__brand { color: var(--fg); }
.rail__count {
  margin-left: auto;
  color: var(--fg-muted);
}
.rail__clear {
  background: transparent;
  border: 0;
  color: var(--fg-muted);
  font-family: inherit;
  cursor: pointer;
  letter-spacing: 0.15em;
}
.rail__clear:hover { color: var(--accent-red); }

.rail__list {
  list-style: none;
  flex: 1;
  overflow-y: auto;
  overflow-x: hidden;
}
.rail__list li {
  padding: 8px;
  border-bottom: 1px solid var(--line);
  cursor: pointer;
  background: var(--bg0);
  transition: background-color 80ms linear;
}
.rail__list li:first-child { background: var(--bg1); }
.rail__list li:hover { background: var(--bg2); }
.rail__list li .meta {
  font-size: 8px;
  text-transform: uppercase;
  letter-spacing: 0.15em;
  color: var(--fg-muted);
  margin-bottom: 4px;
}
.rail__list li .text {
  font-size: 10px;
  line-height: 1.35;
  word-break: break-word;
}

.rail__empty {
  display: none;
  padding: 16px 12px;
  color: var(--fg-dim);
  font-style: italic;
  font-size: 10px;
}
.rail__list:empty + .rail__empty { display: block; }
```

### Task 7.3: JS — receive events, render, inject

**Files:**
- Create: `~/apps/devops-spike/src/teleprompter.js`

- [ ] **Step 1: Write the script**

```javascript
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const listEl = document.getElementById('list');
const countEl = document.getElementById('count');
const clearBtn = document.getElementById('clearBtn');

const MAX_KEPT = 100;
const items = [];          // newest first
const emittedTexts = new Set();

function render() {
  listEl.innerHTML = '';
  for (const q of items) {
    const li = document.createElement('li');
    li.dataset.id = q.id;
    li.innerHTML = `<div class="meta">S${q.speaker} · #${q.count}</div><div class="text"></div>`;
    li.querySelector('.text').textContent = q.text;
    li.addEventListener('click', () => {
      invoke('inject_into_ai', { text: q.text }).catch(console.error);
    });
    listEl.appendChild(li);
  }
  countEl.textContent = String(items.length);
}

clearBtn.addEventListener('click', () => {
  invoke('clear_ai_input').catch(console.error);
});

listen('listen:event', (event) => {
  const ev = event.payload;
  if (!ev || ev.type !== 'question') return;
  if (emittedTexts.has(ev.text)) return;
  emittedTexts.add(ev.text);
  items.unshift({
    id: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
    speaker: ev.speaker,
    count: ev.count,
    text: ev.text,
  });
  if (items.length > MAX_KEPT) items.pop();
  render();
  listEl.scrollTop = 0;
}).catch((err) => console.error('teleprompter listen failed', err));

// Initial render
render();
```

### Task 7.4: Manual integration test

- [ ] **Step 1: Run the spike**

```bash
cd ~/apps/devops-spike && npm run tauri dev
```

- [ ] **Step 2: Toggle Listen Mode**

Click `[ LSTN ]` in the chrome bar. Expected:
- Window grows to 540×780
- Teleprompter rail appears on the right (110×724)
- DeepgramLive sidecar process starts (visible via `pgrep -af DeepgramLive` in another terminal)
- Empty-state copy `↳ listening for questions…` is visible

- [ ] **Step 3: Play audio with a question**

A `[ QSTNS ]` entry should appear. Click it. The question text gets injected into the active service's chat input (don't press Enter — user reviews).

- [ ] **Step 4: Clear + toggle off**

Click `[×]`. Active input clears. Click `[ LSTN ]` again. Sidecar exits, window shrinks back to 430.

---

## Phase 8: Tray menu — permissions submenu

### Task 8.1: macOS TCC permission checks via objc FFI

**Files:**
- Create: `~/apps/devops-spike/src-tauri/src/listen/permissions.rs`

- [ ] **Step 1: Write the module**

This mirrors the pattern of `audio/recognizer.rs::request_microphone_blocking` — pure objc FFI, no async needed for the status read.

```rust
// src-tauri/src/listen/permissions.rs
//
// Macros-free objc FFI to read TCC status for Microphone, ScreenCapture, and
// Accessibility. Each function returns a string: "granted", "denied",
// "restricted", "not-determined", or "unsupported".

#![allow(unexpected_cfgs)]

use cocoa::base::{id, nil};
use cocoa::foundation::{NSAutoreleasePool, NSString};
use objc::{class, msg_send, sel, sel_impl};

fn status_string(value: i64) -> &'static str {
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
        let pool = NSAutoreleasePool::new(nil);
        let cls = class!(AVCaptureDevice);
        let media: id = NSString::alloc(nil).init_str("soun");
        let s: i64 = msg_send![cls, authorizationStatusForMediaType: media];
        let _: () = msg_send![pool, drain];
        status_string(s)
    }
    #[cfg(not(target_os = "macos"))]
    { "unsupported" }
}

pub fn screen_capture_status() -> &'static str {
    #[cfg(target_os = "macos")]
    unsafe {
        // CGPreflightScreenCaptureAccess() lives in CoreGraphics. Bind via libc.
        extern "C" { fn CGPreflightScreenCaptureAccess() -> bool; }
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
        "microphone" => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
        "screen" => "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
        "accessibility" => "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
        _ => return,
    };
    let _ = std::process::Command::new("open").arg(url).status();
}
```

You'll need CoreGraphics + AppKit framework linkage in `Cargo.toml` (already linked transitively for the existing audio code). If linker errors mention `_CGPreflightScreenCaptureAccess` or `_AXIsProcessTrusted`, add to a `build.rs`:
```rust
println!("cargo:rustc-link-lib=framework=CoreGraphics");
println!("cargo:rustc-link-lib=framework=ApplicationServices");
```

### Task 8.2: Permissions Tauri command

**Files:**
- Modify: `~/apps/devops-spike/src-tauri/src/listen/mod.rs`

- [ ] **Step 1: Add command + state probe**

Append:
```rust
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
```

Wire them into `lib.rs` `invoke_handler!`:
```rust
get_permissions_status,
open_permission_settings,
```

### Task 8.3: Tray submenu

**Files:**
- Modify: `~/apps/devops-spike/src-tauri/src/lib.rs`

- [ ] **Step 1: Build a Permissions submenu**

Locate the existing tray menu construction. Where `MenuBuilder` and items like `show_item`, `hide_item` etc. are created, also build:
```rust
let perms = listen::get_permissions_status();
let dot = |s: &str| match s {
    "granted" => "●",
    "denied" | "restricted" => "×",
    _ => "○",
};
let mic = MenuItem::with_id(app, "perm:mic",
    format!("{}  Microphone: {}", dot(perms["microphone"].as_str().unwrap_or("?")),
            perms["microphone"].as_str().unwrap_or("?")),
    true, None::<&str>)?;
let scr = MenuItem::with_id(app, "perm:screen",
    format!("{}  Screen Recording: {}", dot(perms["screen"].as_str().unwrap_or("?")),
            perms["screen"].as_str().unwrap_or("?")),
    true, None::<&str>)?;
let acc = MenuItem::with_id(app, "perm:accessibility",
    format!("{}  Accessibility: {}", dot(perms["accessibility"].as_str().unwrap_or("?")),
            perms["accessibility"].as_str().unwrap_or("?")),
    true, None::<&str>)?;

let perms_submenu = Submenu::with_id_and_items(
    app, "perms", "Permissions", true, &[&mic, &scr, &acc])?;
```

Add `&perms_submenu` into the main `Menu::with_items` array near `stealth_item`.

In the `on_menu_event` match, add arms:
```rust
"perm:mic" => listen::permissions::open_settings("microphone"),
"perm:screen" => listen::permissions::open_settings("screen"),
"perm:accessibility" => listen::permissions::open_settings("accessibility"),
```

Note: this snapshot is taken at tray-build time. To refresh on every open, rebuild the menu inside `on_tray_icon_event` (right-click handler). For the spike, build-time snapshot is acceptable as a first cut; add a "Refresh permissions" menu item if status drift becomes annoying.

---

## Phase 9: Polish

### Task 9.1: Smoke-test the whole flow

- [ ] **Step 1: Full happy path**

1. `npm run tauri dev`
2. Right-click tray → confirm Permissions submenu shows `●  Screen Recording: granted` (because DeepgramLive.app was already granted earlier).
3. Click `[ LSTN ]`. Window grows. Sidecar starts.
4. Play a YouTube interview clip. Within ~300 ms after each `?` the teleprompter shows the question.
5. Click a question. Active AI service gets the text in its input.
6. Click `[ × ]`. Input clears.
7. Cycle the language chip: `MULTI → ES → EN → MULTI`. Verify each restart line in `pgrep -af DeepgramLive` shows the new `--language` arg.
8. Click `[ LSTN ]` to stop. Window shrinks back. Sidecar exits.

### Task 9.2: Visual review checklist

- [ ] LSTN chip color: `var(--fg-muted)` off; `var(--accent-red)` + pulse on.
- [ ] Lang chip is uppercase, JetBrains Mono, `letter-spacing: 0.15em`.
- [ ] Teleprompter rail has scanlines only on the header. Body is flat.
- [ ] No border-radius anywhere new.
- [ ] First (newest) question has `bg-bg1`; others `bg-bg0`.
- [ ] Hover on a question goes to `bg-bg2` (mild but visible).
- [ ] Empty state copy is `var(--fg-dim) italic`.
- [ ] Tray menu Permissions submenu dots are `●` `×` `○` (no emoji, no Unicode glyphs that AppKit can't render in monospace).

### Task 9.3: Update README + TODO

**Files:**
- Modify: `~/apps/devops-spike/README.md` (replace the Tauri boilerplate) or append a section
- Append: a TODO.md at `~/apps/devops-spike/TODO.md` (create if absent)

- [ ] **Step 1: Write a small "Listen Mode" section**

```markdown
## Listen Mode

`[ LSTN ]` in the chrome bar (or `⌘⇧L`) toggles a system-audio transcription
pipeline. Audio is captured by the bundled `DeepgramLive` sidecar (lives at
`src-tauri/binaries/DeepgramLive-aarch64-apple-darwin`, symlinked from the
deepgram-live sub-spike) and streamed to Deepgram nova-3 with diarization.

Detected questions appear in the right-rail teleprompter. Click a question to
inject its text into the active AI service's chat input.

Requirements (first run):
- `DEEPGRAM_API_KEY` exported in the shell that launches `npm run tauri dev`.
- Screen Recording permission granted to `DeepgramLive.app` (System Settings
  → Privacy & Security → Screen Recording). The tray's Permissions submenu
  shows live status.
- Self-signed cert `DevOps Spike Local CodeSign` present in login keychain
  (already created during the deepgram-live spike — see that folder's
  `setup-cert.sh`).
```

- [ ] **Step 2: Final commit**

```bash
cd ~/apps/devops-spike
git add src-tauri/ src/ docs/ README.md TODO.md 2>/dev/null || true
git commit -m "feat(listen): integrate DeepgramLive sidecar + teleprompter UI"
```
(Skip if devops-spike isn't a git repo.)

---

## Open Questions / Risks

1. **DEEPGRAM_API_KEY in production.** Dev mode reads from shell env. Packaged `.app` will need either a first-run prompt that stores the key in the keychain, or a config file in `~/Library/Application Support/com.devops.spike/`. Out of scope here.

2. **Sidecar resign on packaging.** When Tauri bundles the .app, it re-signs everything. The DeepgramLive binary's TCC grant is tied to its current cdhash. Two outcomes possible: (a) Tauri's resign with the same identity preserves TCC — most likely; (b) it doesn't, and the user re-grants once after packaging. Verify on first `tauri build`.

3. **Width animation.** The plan does an abrupt 430→540 transition. If it visually pops, add a 120 ms eased tween in `set_listen_layout` similar to the Electron plan. Not blocking.

4. **Tray permission status drift.** Menu is built at right-click time only. If the user grants permission while the spike is running, the menu won't reflect it until the next right-click rebuild. Acceptable for now.

5. **Webview input heuristic.** "Largest visible textarea/contenteditable" works for current Claude / Gemini / GPT layouts. If they redesign, add per-service selectors in a future iteration.

6. **Coexistence with `start_meeting` / `stop_meeting`.** The old SFSpeechRecognizer mic-input pipeline stays wired. It's bound to `⌘⇧M`, Listen Mode is `⌘⇧L`. No conflict, but the user may want to rip out the old code later for clarity.

7. **Single-instance lock for the sidecar.** If multiple Tauri windows could exist (they can't, currently), multiple sidecars would spawn. The state mutex already prevents that within one process. Just be aware.
