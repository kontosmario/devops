# DevOps Spike — Project State

Living snapshot. Read this first when resuming work — it captures what's built,
what's working, the architecture, and the constraints learned along the way.

> **Hard constraint (still active):** the user explicitly said
> *"no commitees a ningun lado hasta nueevo aviso"* — do NOT create commits,
> do NOT push, do NOT amend. Only build artifacts and edit working tree.

> **Communication preference:** user is Spanish-speaking. Default to Spanish
> for all responses unless they switch. Terse, no emojis, no marketing words.
> They appreciate honest "what's actually working / what isn't" framing over
> optimistic summaries.

---

## 1. What this is

**DevOps Spike** is a macOS overlay app that sits invisibly during video
meetings (Meet, Teams, Zoom, Slack, Discord) and:

- Hosts three AI services (Claude, GPT, Gemini) in tab-switched webviews so
  you can keep an AI conversation parallel to a call without alt-tabbing.
- Live-transcribes the meeting's system audio + your mic via a Swift
  sidecar that streams to Deepgram (`nova-3`, multi-language). Extracts
  detected questions and lists them in a side teleprompter rail.
- Lets you inject teleprompter questions into the active AI's input with
  one click or one shortcut. Optionally concatenate multiple questions
  for context.
- All windows use `NSWindowSharingNone` so screen capture (ScreenCaptureKit)
  cannot see them. Plus tray icon hiding, Caps Lock LED disable, and
  context-menu suppression for full cover during meetings.

Project root: `/Users/mario/apps/devops-spike`.

---

## 2. Current state (snapshot)

**Builds shipped (ad-hoc / unsigned):**

| Target | Artifact | Min OS | Listen Mode |
|---|---|---|---|
| `aarch64-apple-darwin` | `target/aarch64-apple-darwin/release/bundle/dmg/DevOps Spike_0.1.0_aarch64.dmg` (~5 MB) | macOS 12.3 | yes (on macOS 13+) |
| `x86_64-apple-darwin` | `target/x86_64-apple-darwin/release/bundle/dmg/DevOps Spike_0.1.0_x64.dmg` (~5 MB) | macOS 12.3 | yes on macOS 13+ / degraded on 12.x |
| `x86_64-pc-windows-msvc` | `dist/windows-x64/devops-spike.exe` (21 MB) + `DeepgramLive.exe` (1.2 MB) portable bundle | Win10 build 19041 | yes (on Win10 19041+); degraded on older |

**Single codebase, gracefully degrading.** macOS 12.x (Monterey) users get
everything except Listen Mode — the runtime check `listen_supported()` (in
`src-tauri/src/lib.rs`) reads `sw_vers` at startup and gates the UI + Rust
guards. macOS 13+ users see no behavioral difference from before the gate
was added.

**Validated empirically:**
- Listen Mode in English on author's Apple Silicon ✓
- OAuth login working on all 3 services (Claude/GPT/Gemini) ✓
- Stealth mode hides the overlay from screen capture (verified with
  Quicktime screen recording → frames don't contain the overlay) ✓
- Question detection via Deepgram `?` punctuation works in real-time ✓

**Not yet validated:**
- Listen Mode in Spanish — designed to work (Deepgram nova-3 supports
  `language=multi` autodetect + `language=es`) but no field test. See §10.
- The x86_64 build on actual Intel hardware. Built and signature-verified
  but not run on a real Intel machine yet.

---

## 3. Architecture

```
┌─────────────────────────────────────────────────────────────────────┐
│  Main NSWindow (level 1000, NSWindowSharingNone)                    │
│  ┌───────────────────────────────────────────────────────────────┐  │
│  │  chrome webview (index.html, src/main.js)                      │  │
│  │  [DEVOPS] ⌘⇧\  · [LSTN]L [SEND]S  ·  MULTI G [CAT]A  ⌃⌥⌘       │  │
│  │  01 CLAUDE | 02 GEMINI | 03 GPT                                │  │
│  └───────────────────────────────────────────────────────────────┘  │
│  ┌───────────────────────────┐  ┌──────────────────────────────┐    │
│  │  ai webview (external)    │  │  teleprompter webview        │    │
│  │  claude.ai / chatgpt.com /│  │  (only when Listen Mode on)  │    │
│  │  gemini.google.com        │  │  question list + footer kbd  │    │
│  │  injected webview_init.js │  │  legend                      │    │
│  └───────────────────────────┘  └──────────────────────────────┘    │
└─────────────────────────────────────────────────────────────────────┘

  Separate top-level windows (also hardened):
   - api-key-config (level 1001) — Deepgram key entry / onboarding
   - auth-popup-<id> (level 0)   — OAuth popups (Google, Apple, MS)

  Swift sidecar (separate process):
   - DeepgramLive (binaries/DeepgramLive-{arm64,x86_64}-apple-darwin)
   - Uses ScreenCaptureKit for system audio + AVAudioEngine for mic
   - Streams to Deepgram WebSocket, emits {type:"question",text,speaker}
     JSON lines on stdout — parsed by Rust and re-emitted as Tauri events
```

**Key event flow for a question injection:**

1. Swift sidecar detects sentence ending in `?` → emits JSON line.
2. Rust's `listen::mod.rs` reader (async task with generation token) reads
   stdout, parses, emits `listen:event` to all webviews.
3. Teleprompter JS receives event, prepends `<li>` to list with
   `is-entering` class (CSS animation), dedupes by exact text.
4. User clicks `<li>` OR presses `⌃⌥⌘↩` (which triggers `li.click()` on
   the focused item).
5. Click handler calls `invoke("inject_into_ai", {text})`.
6. Rust's `inject_into_ai` reads `InjectMode` state (replace vs append)
   and evals a script in the `ai` webview that finds the right input
   per service (Claude ProseMirror / GPT ProseMirror / Gemini Quill)
   and inserts text via `document.execCommand('insertText')`.
7. After insertion, `stickFocus(el)` runs through 3 rAF ticks to outlast
   React/Quill re-renders that would otherwise steal focus.

---

## 4. Build flow

**Always build via npm script** so Tauri picks up `tauri.conf.json`:

```bash
# Apple Silicon (default)
npm run tauri build -- --target aarch64-apple-darwin

# Intel
npm run tauri build -- --target x86_64-apple-darwin
```

Output: `src-tauri/target/<target>/release/bundle/{macos,dmg}/`.

**Signing:** ad-hoc only (`bundle.macOS.signingIdentity = "-"` in
`tauri.conf.json`). NO Apple Developer cert in keychain
(`security find-identity -v -p codesigning` returns 0 identities).

**Consequence of ad-hoc:** users hit Gatekeeper "unidentified developer"
on first launch. Workaround: right-click → Open the first time.

**Self-signed cert** mentioned in user memory (*"DevOps Spike Local
CodeSign"*) does NOT exist on this machine. Memory likely stale or from
another machine. If we ever want stable TCC perms across rebuilds,
generate a fresh self-signed cert and reference it via
`APPLE_SIGNING_IDENTITY` env var.

**Notarization:** not configured. The bundler warns
*"skipping app notarization, no APPLE_ID..."* — that's expected.

**Sidecar Swift build (Intel cross-compile from arm64 host):**

```bash
cd deepgram-live
xcrun swiftc -O -target x86_64-apple-macos14.4 main.swift \
    -o /tmp/DeepgramLive-x86_64 \
    -framework ScreenCaptureKit -framework AVFoundation \
    -framework CoreMedia -framework CoreGraphics
cp /tmp/DeepgramLive-x86_64 src-tauri/binaries/DeepgramLive-x86_64-apple-darwin
chmod +x src-tauri/binaries/DeepgramLive-x86_64-apple-darwin
```

The arm64 sidecar is a symlink to `deepgram-live/build/.../MacOS/DeepgramLive`
(produced by `deepgram-live/run.sh`). If the dev build is wiped, that
symlink breaks. Consider materializing as a copy if shipping.

**App icon generator:** `src-tauri/scripts/gen_icon.py` regenerates the
BLACK OPS reticule icon at all required sizes + `.icns`. Run after any
design change:

```bash
python3 src-tauri/scripts/gen_icon.py
```

Tray icon is separate: `src-tauri/icons/tray.png` (32×32 transparent,
loaded at `lib.rs:1255` via `include_bytes!`). Generated previously via
Python stdlib (zlib+struct PNG writer); not regenerated by `gen_icon.py`.

---

## 5. Shortcuts (all global, intercepted system-wide)

The Hyper prefix `⌃⌥⌘` was chosen because it has zero collisions with
Zoom, Teams, Meet, macOS system shortcuts, and browser shortcuts.
Verified case-by-case during design.

| Shortcut | Action | Source |
|---|---|---|
| `⌘⇧\` | Stealth Mode (hide tray, disable Caps Lock LED) | legacy, kept because `\` is safe everywhere |
| `⌃⌥⌘L` | Toggle Listen Mode | `lib.rs:register_global_shortcuts` |
| `⌃⌥⌘V` | Stage-1 SFSpeech verify path (legacy) | moved off `⌘⇧M` to avoid Teams mute collision |
| `⌃⌥⌘1/2/3` | Switch tab to CLAUDE / GEMINI / GPT | emits `shortcut:tab` |
| `⌃⌥⌘G` | Cycle language MULTI → ES → EN | emits `shortcut:language-cycle` |
| `⌃⌥⌘I` | Focus AI input | emits `shortcut:focus-input` → `focus_ai_input` |
| `⌃⌥⌘↑/↓` | Focus prev/next question in teleprompter | emits `shortcut:question-prev/next` |
| `⌃⌥⌘↩` | Inject focused question into AI input | emits `shortcut:question-inject` |
| `⌃⌥⌘A` | Toggle CAT (concatenate mode) | emits `shortcut:inject-mode` |
| `⌃⌥⌘S` | Send (programmatic click on send button) | emits `shortcut:submit-input` |
| `⌃⌥⌘C` | Clear AI input | emits `shortcut:clear-input` |

**Pattern:** Rust registers the shortcut, emits a typed Tauri event. JS
listens. The receiving handler typically triggers a click on the
corresponding UI element so click and shortcut paths share one handler.

---

## 6. UI map

**Chrome bar (chrome webview, 56px tall, split into two rows):**

Row 1 (24px) — identity + session config:
```
[DEVOPS] ⌘⇧\  ·  MULTI G  [CAT] A  ⌃⌥⌘                  REV 0.1
                                              [stealth overlay]
                                              ▸ LINK overlay
```

Row 2 (32px) — navigation + actions:
```
01 CLAUDE | 02 GEMINI | 03 GPT                  [LSTN] L  [SEND] S
```

**Compact width:** when listen off, window is 430px. When listen on,
620px (extra 190px for teleprompter rail). Media query at `max-width: 500`
tightens chips, divider, prefix legend, and meta min-width so nothing
clips at 430.

**Tooltips: FORBIDDEN.** User explicitly removed all `title=` attributes
related to shortcuts. Inline kbd badges (`L`, `G`, `A`, `S`) on chips +
`⌃⌥⌘` legend = sufficient. Don't reintroduce tooltips.

**Teleprompter (rail webview, 190px wide):**
- Header `[ QSTNS ]` + count + CLEAR button with `C` kbd
- List of `<li>` questions, newest at top
- `is-focused` class on one item (red inset 1px border + accent meta)
- Footer kbd legend: `HYP + ↑↓ NAV · ↩ INJECT`

**Config window (380px wide, snap-fits to content height via JS measure
→ Rust resize):**
- State panel at top (ACTIVE/ENV/NOT SET) with masked key + message
- Key input field
- Show/hide toggle, hint line, Clear/Cancel/Save buttons

---

## 7. Invisibility / stealth status

Honest accounting of what's hardened:

| Vector | Status |
|---|---|
| Main overlay vs SCK (Meet/Teams/Zoom) | `NSWindowSharingNone` level 1000 ✓ |
| Config window vs SCK | level 1001 ✓ |
| OAuth popups vs SCK | level 0, built `.visible(false)` then hardened then shown — no race ✓ |
| Context menus (WKWebView native NSMenu) | `preventDefault` capture phase in `webview_init.js` + each local JS file ✓ |
| Tray icon | `tray.set_visible(false)` when stealth on ✓ |
| Caps Lock LED | `hidutil` remap to noop when stealth on ✓ |
| Dock icon | Accessory policy (LSUIElement) — never appears ✓ |
| Cmd+Tab switcher | Accessory policy — absent ✓ |
| Mission Control thumbnails | sharing-none + stationary — absent ✓ |
| Share-window picker (specific-window mode) | sharing-none — invisible in picker ✓ |

**Residual leaks (documented, not mitigable in software):**

- Cursor position visible during meeting (moves over "empty" zones).
  Mitigation: shortcuts minimize cursor use.
- HDMI hardware capture (capture cards, projectors): framebuffer-level
  output, NSWindowSharingNone doesn't apply.
- VNC / TeamViewer / AnyDesk / ARD: use non-SCK capture paths; leak.
- AirPlay mirroring: not empirically tested, probably leaks (framebuffer).
- Stealth OFF during meeting: tray icon in menubar visible. Operational
  convention: stealth ON before every meeting.
- Spotlight / Activity Monitor / `ps`: reveal bundle name "DevOps Spike"
  if user opens those during a share.
- 3rd-party window managers (Raycast, Rectangle): may list the window
  via AX API which doesn't filter on sharing-type.

---

## 8. API key flow

**Storage:** `~/Library/Application Support/com.devops.spike/api_key`,
chmod 600. Helpers in `lib.rs`: `read_stored_api_key`, `write_stored_api_key`,
`clear_stored_api_key`, `resolve_deepgram_api_key`, `mask_key`.

**Resolution order:** stored key → `DEEPGRAM_API_KEY` env var → none.

**Onboarding gate:** chrome's `main.js` calls `is_listen_supported` and
`get_api_key_status` at boot. If listen is supported AND no key, auto-open
the config window. If listen not supported (macOS <13), permanently pin
`body.no-key` and `body.listen-unsupported` — LSTN/MULTI/divider hidden,
config never auto-opens.

**Sidecar reload:** `set_api_key` calls
`listen::restart_sidecar_silently` if currently active so a key change
doesn't tear down the teleprompter. `clear_api_key` stops listen
hard (since there may be no env-var fallback).

**Cross-webview sync:** `set_api_key` and `clear_api_key` emit
`api-key-changed` with the new status payload. Chrome's listener calls
`applyKeyStatus` which is a no-op when `listenSupported == false`.

---

## 9. Listen Mode pipeline

**Sidecar:** `deepgram-live/main.swift` — Swift CLI that:
- Reads `DEEPGRAM_API_KEY` env var (injected by Rust at spawn).
- Reads `--language` argv (`multi` / `es` / `en`).
- Captures system audio via ScreenCaptureKit `SCStream` with
  `capturesAudio=true` and `excludesCurrentProcessAudio=true`
  (both macOS 13+ — gating reason).
- Captures mic via AVAudioEngine tap.
- Streams to `wss://api.deepgram.com/v1/listen?model=nova-3&...`.
- Client-side VAD: `peak > 0.02` (≈ -34 dBFS) gates outgoing audio
  to keep cost down. KeepAlive every 5s to prevent WS timeout.
- Parses Deepgram word-by-word. Emits `{type:"question",...}` JSON line
  whenever a sentence ends in `?` (deduped against last 50).
- Diarization on (`diarize=true`) — each question carries `speaker` int.

**Rust glue:** `src-tauri/src/listen/mod.rs`:
- `ListenState` holds child process handle + active flag + AtomicU64
  generation token (to ignore terminate events from previously-killed
  sidecars).
- `spawn_sidecar` injects env var, spawns via `tauri-plugin-shell`.
- `start_listen` / `stop_listen` / `set_listen_language` /
  `restart_sidecar_silently`.
- Reader task forwards stdout lines as `listen:event` Tauri events.

**Question detection** (read more in §10):
- Lives in Swift sidecar, line ~226: `sentence.hasSuffix("?") && length > 1`.
- Language-agnostic (works for Spanish if Deepgram puts `?` at sentence end).
- Idle path with `interrogativeStarters` array exists (`main.swift:86-91`)
  with EN+ES starters but is **dead code** — current flow uses
  `interim_results=false` and word-by-word terminator detection.

---

## 10. Spanish question detection (open analysis, not field-tested)

Status: **probably works, not validated empirically yet.**

Detection chain:
1. Deepgram nova-3 + `language=multi` → autodetects ES per turn.
   Multi mode handles code-switching mid-sentence by word.
2. `smart_format=true` + `punctuate=true` → puts `?` at end of ES
   questions in ~most cases. May or may not include `¿` opener.
3. Our detection only checks **trailing `?`** — language-agnostic.

**Worst case:** Deepgram occasionally puts `.` or `,` where a human would
write `?` (especially short questions without strong prosody). Those get
missed silently.

**Improvement vectors if needed:**
- Activate the dead fallback (`extractQuestionSentences`) with extended
  starters: add `podría`, `puedo`, `puedes`, `podemos`, `hay`, `sabes`,
  `me podrías`, plus accent-less variants (`como`, `cuando`, `donde`).
- LLM post-classifier (gpt-4o-mini or similar) per final, $0.0015/100
  sentences, ~200-400ms latency.

Suggested next step: log all finals to stderr (not just questions),
test 15 min in ES, count misses. ~5 lines of Swift change.

---

## 11. macOS compatibility

| macOS | Status | Notes |
|---|---|---|
| 12.0 – 12.2 | unsupported | SCK introduced 12.3 |
| 12.3 – 12.7.x (Monterey) | **degraded** | App launches. LSTN/MULTI hidden. Config window suppressed. Tray shows disabled item "Listen Mode requires macOS 13+". All other features (tabs, OAuth, stealth, inject, send) work. |
| 13.x (Ventura) | full | Should work fully but no field test |
| 14.x (Sonoma) | full | Field-tested ✓ |
| 15.x (Sequoia) | full | Field-tested ✓ (author's daily driver) |

The 2015 MacBook Pro Retina is Monterey-capped. Apple won't issue
upgrades for it.

**Hardware ceilings for upgrade paths (for friend troubleshooting):**
- Ventura 13 minimum: MacBook Pro 2017+, MacBook Air 2018+, iMac 2017+
- Sonoma 14: MacBook Pro 2018+, MacBook Air 2018+, iMac 2019+
- Sequoia 15: same as Sonoma roughly

---

## 12. Critical pointers

**Files to edit when…**

- Adding a new global shortcut: `lib.rs:register_global_shortcuts`
  (add to `relays` table) + JS handler in `src/main.js` or
  `src/teleprompter.js`.
- Adding a Tauri command: `lib.rs` `#[tauri::command]` +
  `invoke_handler!` macro list + `permissions/default.toml` (both the
  `permissions` array AND a `[[permission]]` block) +
  `capabilities/default.json` (permissions array).
- Modifying chrome bar layout: `src/index.html` + `src/styles.css`.
  Watch the 430px compact media query.
- Modifying inject behavior: `lib.rs:inject_into_ai` script. Service
  selectors live there too.
- Modifying the Swift sidecar: `deepgram-live/main.swift`. Rebuild via
  `deepgram-live/run.sh` for dev (places binary at `binaries/...`).
- Tweaking the icon: `src-tauri/scripts/gen_icon.py`.

**Patterns to follow:**
- New shortcut = Rust emits typed event; JS listens; JS triggers existing
  UI element's click. Single source of truth for the action's feedback.
- New chip = HTML in `index.html`, JS handler in `main.js`, CSS variant
  class on `.chip` in `styles.css`. Brackets `[label]` for toggle
  chips, no brackets for action chips.
- macOS 13+ APIs in Rust: guard with `listen_supported()`.

**Anti-patterns to avoid:**
- Tooltips on hover for shortcut-related elements (forbidden by user).
- Emojis anywhere in code or UI (impeccable rule + user pref).
- Side-stripe borders on cards (impeccable forbidden pattern).
- Editing the lite-build vs full-build as separate builds — keep one
  binary with runtime branching.
- Adding entries to git history without explicit user OK.

**User preferences captured:**
- Cursor must always be `default !important` (arrow), never pointer
  or text I-beam. Enforced in `*` selectors of every webview CSS +
  `webview_init.js` for AI webviews.
- BLACK OPS aesthetic: red accent `#ff2a2a`, dark bg `#0a0a0a`,
  monospace, brackets `[label]`, scanlines, no decoration without
  purpose.
- Responses in Spanish. Honest framing. No emojis. Terse.

---

## 13. Recent changes (reverse chronological)

- **Windows 10 port (2026-05-18).** Full parallel Windows build from the same
  Tauri codebase via `#[cfg(target_os = ...)]` gates. Cross-compiled from
  macOS using `cargo-xwin` + Homebrew LLVM (`llvm-rc` for the resource
  compiler step). Portable bundle ships as a folder (no installer) at
  `dist/windows-x64/`.
  - New `src-tauri/src/platform/{macos,windows}/` module isolates all OS-
    specific code. macOS keeps its existing Cocoa hardening; Windows uses
    `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` (Win10 build 19041+)
    with `WDA_MONITOR` fallback for older builds.
  - Hyper prefix rebound on Windows: `⌃⌥⌘` → `Ctrl+Alt+Shift` (Win+L is
    hard-coded by Microsoft as lock-workstation, so SUPER can't carry the
    Hyper bit). Frontend reads `invoke('get_hyper_label')` at boot and
    paints the correct prefix in the chrome bar.
  - New Rust sidecar `deepgram-live-win/` mirrors the Swift sidecar's JSON-
    line protocol. Uses cpal's WASAPI loopback over the default render
    endpoint for system audio capture + tokio-tungstenite for the Deepgram
    nova-3 stream. 5/5 unit tests pass on question detection (English +
    Spanish + dedupe ring + interrogative-starter fallback).
  - Caps Lock disable on Windows uses a low-level keyboard hook
    (`WH_KEYBOARD_LL` swallowing `VK_CAPITAL`). No reboot required (unlike
    Scancode Map registry approach).
  - `audio/` module (SFSpeech-based meeting verify path with `start_meeting`/
    `stop_meeting`) is now macOS-only. Same for `transcript/`. Windows users
    use the Deepgram listen path exclusively.
  - All windows (main, config, popup) get `.skip_taskbar(true)` on Windows
    to mirror macOS's `LSUIElement` Dock-hiding.
  - `build.rs` switched from `#[cfg(target_os = "macos")]` (HOST-evaluated)
    to `CARGO_CFG_TARGET_OS` (TARGET-evaluated) so cross-compile from macOS
    doesn't accidentally emit Apple-framework link directives into Windows
    binaries.
- Built `_x64.dmg` with Monterey degraded-mode support (lowered
  LSMinimumSystemVersion to 12.3, added `listen_supported()` runtime
  check, gated UI + Rust commands).
- Added `submit_ai_input` command + ⌃⌥⌘S + SEND chip — resolves Claude's
  Enter-as-newline UX issue via programmatic send-button click.
- Added focus-stick logic to `inject_into_ai` (3 rAF ticks of refocus
  after insertText) so subsequent SEND works reliably.
- Added CAT chip + concatenate mode + ⌃⌥⌘A + ⌃⌥⌘C for
  multi-question context building.
- Re-layouted chrome bar: configs (MULTI, CAT, ⌃⌥⌘ legend) moved to
  row 1; actions (LSTN, SEND) stay in row 2. Compact-width media query
  for the 430px variant.
- Stripped all shortcut tooltips. Replaced help `?` chip with static
  prefix legend `⌃⌥⌘`.
- Added Hyper-key (⌃⌥⌘) shortcut system covering tabs, language,
  question nav, inject, focus, help (later removed).
- Added context-menu suppression in all webviews + popup race fix
  (`visible(false)` + harden + show).
- Built first DMG (4.6 MB ad-hoc arm64). Fixed `CFBundleExecutable`
  mismatch (was `DevOpsSpike`, now `devops-spike` matching the crate).
- Replaced default Tauri icon with BLACK OPS reticule via PIL script.
- Onboarding gate: auto-opens config window on first run when no key.
- API key persistence (chmod 600) + tray menu integration.
- Header layout overhaul: REV/STEALTH/LINK overlays + stealth shortcut
  hint + boot cascade animations.
- All Phase 3-8 listen pipeline (sidecar, dedupe, teleprompter,
  inject, language cycle).

---

## 14. Open items / known TODO

**Empirical Windows validation (port shipped but unvalidated on a Windows host):**
- Verify `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` actually hides the
  overlay in Snip, Teams share, OBS Display Capture, and Game Bar on a real
  Win10 19041+ host. Code is in place; behaviour assumed.
- Verify the Rust sidecar's WASAPI loopback captures the OTHER side of a
  Teams/Zoom call on Windows and emits questions within 1-2s latency
  comparable to the Swift+SCK path on macOS.
- Verify the Caps Lock keyboard hook installs cleanly and the LED stops
  flickering across a multi-meeting session.
- Verify WebView2 OAuth flow on Claude / Gemini / GPT (popup harden via
  HWND, message bridge via `popup_post_message`).
- Consider process-loopback exclusion (`ActivateAudioInterfaceAsync` with
  `PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE`) on Win11 / Win10
  build 20348+ so the AI's audible responses don't get fed back into
  Deepgram.

**macOS items (carry-over):**
- Empirical Spanish testing of question detection (§10).
- Optional: activate the dead `extractQuestionSentences` fallback
  with extended ES starters.
- Optional: log Deepgram finals to stderr to audit miss rate.
- Optional: real signing identity for stable TCC across rebuilds (would
  also remove right-click → Open friction for downstream users).
- Field-test x86_64 macOS build on actual Intel hardware.
- Validate AirPlay mirroring behavior (probably leaks; needs testing).
- Field-test Monterey degraded mode on the 2015 MBP.

**Installers (deferred — portable .exe is the shipped Win deliverable):**
- The `.msi` (WiX) and NSIS `.exe` installers configured in `tauri.conf.json`
  aren't produced when cross-compiling from macOS (the bundler shells out to
  Windows-native tooling). To produce installers, run `npm run tauri build
  -- --target x86_64-pc-windows-msvc` on a real Windows host.

---

## 15. Sensitive notes

- The user's macOS password was given once during keychain operations
  earlier. **Do not save it anywhere.** Memory and project files must
  remain clean of it.
- Deepgram and Groq API keys exist in `.env` files at chmod 600 inside
  `deepgram-live/` and `groq-live/` (gitignored). Do not copy them
  into source-controlled files or memory.
- Project is local-only. No git remote configured. No commits since
  the user instructed pause.
