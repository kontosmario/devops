# DevOps Spike — Windows 10 Port Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

> **HARD CONSTRAINT — STILL ACTIVE:** User instruction *"no commitees a ningun lado hasta nuevo aviso"*. Every `git commit` step in this plan is **SKIPPED** until the user lifts the freeze. Stage changes, do not commit. When the freeze lifts, batch-commit per phase.

**Goal:** Ship a Windows 10 build of DevOps Spike that runs in parallel with the macOS build from one codebase, with the same stealth, sidecar listen pipeline, and AI overlay behavior — degrading gracefully on older Windows 10 builds the way the macOS build degrades on Monterey.

**Architecture:** Single Tauri 2 codebase with `#[cfg(target_os = ...)]` gates. macOS keeps its Swift sidecar (`deepgram-live`). Windows gets a **new Rust sidecar** (`deepgram-live-win`) that speaks the same JSON-lines protocol on stdout so the Tauri Rust core reads it identically. Window stealth uses `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` (Win10 build 19041+, May 2020 Update). Audio capture uses WASAPI loopback on the default render endpoint. Hyper shortcut prefix is rebound from `⌃⌥⌘` to `Ctrl+Alt+Shift` on Windows to avoid the unkillable `Win+L` lock-workstation collision.

**Tech Stack:** Tauri 2, Rust (cpal or wasapi crate for audio, tokio-tungstenite for WS), WebView2 (Edge), Win32 API via `windows` crate (`SetWindowDisplayAffinity`, `RegisterHotKey`, low-level keyboard hook), Deepgram nova-3 streaming (unchanged), MSI installer via Tauri bundler.

---

## Phase 0 — Strategic decision checkpoint (DO BEFORE WRITING CODE)

These are decisions I made for the plan. **User should confirm or override before Phase 1.**

| Decision | Choice | Rationale | Alternative |
|---|---|---|---|
| Codebase strategy | Monorepo, `cfg`-gated | Tauri designed for this; shared frontend, capabilities, commands | Fork repo (rejected — divergence cost) |
| Sidecar language (Win) | Rust | Same toolchain as Tauri core; `cpal` + `tokio-tungstenite` handle WASAPI + WS cleanly | C# + NAudio (extra runtime dep); C++ raw WASAPI (more code) |
| macOS sidecar | Keep Swift | Don't disturb working path | Rewrite both in Rust later (out of scope) |
| Stealth API (Win) | `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` | Direct semantic match to `NSWindowSharingNone`. Needs Win10 build 19041+ | `WDA_MONITOR` (black-rectangle fallback) on older builds |
| Hyper prefix (Win) | `Ctrl+Alt+Shift` | `Win+L` is hard-coded by Microsoft as lock-workstation; using Win modifier breaks listen toggle | `Ctrl+Alt` (collides with AltGr on EU layouts) |
| Caps Lock LED disable | Low-level keyboard hook (`SetWindowsHookEx WH_KEYBOARD_LL`) | No reboot needed (Scancode Map requires reboot) | Registry Scancode Map (rejected) |
| Build host | Windows 10/11 VM or real machine | Cross-compiling Tauri to Win from Mac is fragile (xwin headers, MSVC quirks). One-time VM setup pays off | GitHub Actions (slow feedback loop for dev) |
| Min Windows version | Win10 build 19041 (May 2020) for full features; Win10 build 17134 (April 2018) for degraded | 19041 is when WDA_EXCLUDEFROMCAPTURE + WASAPI process loopback API both stabilized | Win11-only (rejected — narrows user base) |
| Signing | Unsigned `.exe` + documented SmartScreen workaround | Mirror macOS ad-hoc approach | EV cert ~$300/yr (overkill for spike) |
| Sidecar binary naming | `binaries/DeepgramLive-{x86_64,aarch64}-pc-windows-msvc.exe` | Tauri sidecar naming convention | — |

- [ ] **Step 0.1: Get user confirmation on the table above before Phase 1.** Items most likely to flip: sidecar language (if user has a strong .NET shop preference) and Hyper prefix (if `Ctrl+Alt+Shift` collides with something they use).

---

## Phase 1 — Windows dev host setup

**Files:** none yet (environment-only).

- [ ] **Step 1.1: Decide on Windows host.** Options, ranked:
  1. Parallels Desktop on the M-series Mac running Win11 ARM (Mario's primary machine is Apple Silicon). Tauri can target `aarch64-pc-windows-msvc` natively from inside the VM.
  2. UTM (free) running Win10/11 ARM, slower than Parallels.
  3. Bootcamp dual-boot (impossible on Apple Silicon).
  4. Cloud VM (Azure Spot or Hetzner) — only if no local option works.

  Recommendation: Parallels. Document the exact VM specs in `docs/windows-dev-env.md` (4 GB RAM minimum, 60 GB disk for Rust + WebView2 SDK).

- [ ] **Step 1.2: Install build dependencies on the Windows host.**
  ```powershell
  # PowerShell, Admin
  winget install --id=Rustlang.Rustup -e
  winget install --id=Microsoft.VisualStudio.2022.BuildTools -e --override "--add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
  winget install --id=OpenJS.NodeJS.LTS -e
  winget install --id=Microsoft.EdgeWebView2Runtime -e
  rustup target add x86_64-pc-windows-msvc
  rustup target add aarch64-pc-windows-msvc  # only on ARM host
  ```

- [ ] **Step 1.3: Clone repo into VM and verify the macOS source compiles on Windows (it won't — but we want the exact error list).**
  ```powershell
  git clone <repo-or-rsync-from-mac> C:\dev\devops-spike
  cd C:\dev\devops-spike
  npm install
  npm run tauri build -- --target x86_64-pc-windows-msvc 2>&1 | Out-File build-errors.txt
  ```
  Expected: build fails on `cocoa`/`objc` dependencies (gated by macOS cfg, but the unconditional use of `objc::msg_send` macros in `paint_webview_dark` proves the gate works — those should already be cfg-gated and the build should get further than expected). The real failures will likely be in `audio/` or `listen/` modules referencing macOS-specific paths unconditionally.

- [ ] **Step 1.4: Capture the exact compilation error list as a punch list for Phase 2.** Save as `docs/windows-port-build-errors.md`.

---

## Phase 2 — Compile-clean skeleton (cfg-gating)

**Goal:** Make the existing Rust + frontend code compile on Windows without crashing, even though Windows-specific features are stubs. Frontend works (tabs, OAuth, inject) but listen mode is disabled.

**Files:**
- Modify: `src-tauri/Cargo.toml` — add Windows-target dependencies block
- Modify: `src-tauri/src/lib.rs` — cfg-gate every cocoa/objc/Cocoa-API path
- Modify: `src-tauri/src/popup.rs` — cfg-gate sharing-none calls
- Modify: `src-tauri/src/listen/permissions.rs` — cfg-gate TCC checks
- Modify: `src-tauri/src/listen/mod.rs` — cfg-gate sidecar binary naming
- Create: `src-tauri/src/platform/mod.rs` — new module for platform abstraction
- Create: `src-tauri/src/platform/macos.rs` — move all macOS code here
- Create: `src-tauri/src/platform/windows.rs` — Windows stubs (will fill in Phase 3+)

- [ ] **Step 2.1: Add the Windows dependencies block to `src-tauri/Cargo.toml`.**

  After line 38 (the existing `[target.'cfg(target_os = "macos")']` block), append:
  ```toml
  [target.'cfg(target_os = "windows")'.dependencies]
  windows = { version = "0.58", features = [
      "Win32_Foundation",
      "Win32_UI_WindowsAndMessaging",
      "Win32_UI_Input_KeyboardAndMouse",
      "Win32_Graphics_Dwm",
      "Win32_Media_Audio",
      "Win32_System_Com",
      "Win32_System_Registry",
  ] }
  cpal = "0.15"
  tokio-tungstenite = { version = "0.23", features = ["native-tls"] }
  ```

- [ ] **Step 2.2: Create the platform module skeleton.**

  `src-tauri/src/platform/mod.rs`:
  ```rust
  //! Cross-platform abstraction for OS-specific hardening.
  //! Each function has a macOS impl and a Windows impl; non-supported platforms
  //! get no-op stubs so the codebase compiles on Linux dev hosts.

  use tauri::Window;

  #[cfg(target_os = "macos")]
  mod macos;
  #[cfg(target_os = "macos")]
  pub use macos::*;

  #[cfg(target_os = "windows")]
  mod windows;
  #[cfg(target_os = "windows")]
  pub use windows::*;

  #[cfg(not(any(target_os = "macos", target_os = "windows")))]
  pub fn harden_window(_w: &Window) {}
  #[cfg(not(any(target_os = "macos", target_os = "windows")))]
  pub fn harden_window_at_level(_w: &Window, _level: i64) {}
  #[cfg(not(any(target_os = "macos", target_os = "windows")))]
  pub fn paint_webview_dark(_wv: &tauri::webview::Webview) {}
  #[cfg(not(any(target_os = "macos", target_os = "windows")))]
  pub fn install_cursor_keeper() {}
  #[cfg(not(any(target_os = "macos", target_os = "windows")))]
  pub fn set_capslock_disabled(_disabled: bool) {}
  #[cfg(not(any(target_os = "macos", target_os = "windows")))]
  pub fn listen_supported() -> bool { false }
  ```

- [ ] **Step 2.3: Move all `#[cfg(target_os = "macos")]` blocks out of `lib.rs` into `platform/macos.rs`.**

  Move these functions verbatim from `lib.rs` (lines listed are current locations from inventory):
  - `paint_webview_dark` (lines 116-147)
  - `install_cursor_keeper` (lines 162-188)
  - `harden_macos_window` (lines 193-200)
  - `harden_ns_window_at_level` (lines 203-223 — exact range, verify)
  - `listen_supported` (lines 64-90)
  - `set_capslock_disabled` body (lines 1068-1081)

  In `lib.rs`, replace each definition with `use crate::platform::*;` and call the re-exported symbol. The cfg-gated `#[cfg(not(target_os = "macos"))]` empty-body variants in `lib.rs` should be DELETED — they're now in `platform/mod.rs`.

- [ ] **Step 2.4: Create `src-tauri/src/platform/windows.rs` with stub bodies that return safe defaults.**

  ```rust
  //! Windows implementation stubs. Filled in across Phases 3-7.
  //! Stubs are CALLABLE — they panic in nothing, they just no-op or return
  //! the safest fallback so the rest of the codebase works during Phase 2.

  use tauri::Window;

  pub fn harden_window(_w: &Window) {
      // TODO Phase 3: SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE), HWND_TOPMOST
  }

  pub fn harden_window_at_level(_w: &Window, _level: i64) {
      // TODO Phase 3: same as harden_window; level is macOS-specific concept
  }

  pub fn paint_webview_dark(_wv: &tauri::webview::Webview) {
      // WebView2 doesn't have WKWebView's white-flash problem. No-op is correct.
  }

  pub fn install_cursor_keeper() {
      // TODO Phase 4: keyboard hook to keep cursor visible during typing.
      // Lower priority than macOS because Windows doesn't auto-hide cursor on type by default.
  }

  pub fn set_capslock_disabled(_disabled: bool) {
      // TODO Phase 4: WH_KEYBOARD_LL hook to swallow VK_CAPITAL.
  }

  pub fn listen_supported() -> bool {
      // TODO Phase 6: check Windows build >= 19041 via GetVersionEx.
      // For Phase 2 (skeleton-only), return false so listen UI is hidden.
      false
  }
  ```

- [ ] **Step 2.5: Cfg-gate the sidecar binary naming in `listen/mod.rs`.**

  Find where the sidecar is invoked (line ~59-64 per inventory). The sidecar string `"DeepgramLive"` is fine on both platforms; Tauri's sidecar resolver picks the correct triple-suffixed binary from `binaries/`. Confirm no hardcoded path needs gating.

- [ ] **Step 2.6: Cfg-gate the permission checks in `listen/permissions.rs`.**

  ```rust
  #[cfg(target_os = "macos")]
  pub fn check_microphone_permission() -> Status { /* existing FourCC "soun" code */ }

  #[cfg(target_os = "windows")]
  pub fn check_microphone_permission() -> Status {
      // TODO Phase 7: WinRT MediaCapture.RequestAccessAsync or graceful fallback.
      Status::Granted // Windows doesn't gate WASAPI loopback on mic permission
  }
  ```
  Apply the same pattern to `check_screen_recording_permission` (Windows has no TCC; return `Granted`) and `check_accessibility_permission` (return `Granted`).

- [ ] **Step 2.7: Cfg-gate `open_permission_settings` URLs.**

  In `listen/permissions.rs:63-77`, the `x-apple.systempreferences:...` URLs need a Windows arm:
  ```rust
  #[cfg(target_os = "windows")]
  fn settings_url(pane: PermissionPane) -> &'static str {
      match pane {
          PermissionPane::Microphone => "ms-settings:privacy-microphone",
          PermissionPane::ScreenRecording => "ms-settings:privacy-broadfilesystemaccess", // closest analogue
          PermissionPane::Accessibility => "ms-settings:easeofaccess",
      }
  }
  ```

- [ ] **Step 2.8: Run a clean Windows build and verify it compiles + launches.**
  ```powershell
  npm run tauri dev -- --target x86_64-pc-windows-msvc
  ```
  Expected: window opens, chrome bar visible, can switch tabs (CLAUDE/GEMINI/GPT), OAuth login works (WebView2 handles it). Listen mode UI must be hidden because `listen_supported()` returns false.

- [ ] **Step 2.9: Stage changes (DO NOT COMMIT — freeze active).** Note in `STATE.md` §13 that Phase 2 skeleton compiles on Windows.

---

## Phase 3 — Window stealth on Windows

**Goal:** Main overlay, config window, and OAuth popups are invisible to screen capture on Win10 build 19041+. Degrades to `WDA_MONITOR` (black rectangle) on older builds.

**Files:**
- Modify: `src-tauri/src/platform/windows.rs` — implement `harden_window`
- Modify: `src-tauri/src/popup.rs` — call `platform::harden_window` instead of macOS-only path

- [ ] **Step 3.1: Implement Win10 version detection.**

  In `platform/windows.rs`:
  ```rust
  use windows::Win32::System::SystemInformation::{NTDDI_VERSION, OSVERSIONINFOEXW};
  use windows::Wdk::System::SystemServices::RtlGetVersion;

  pub fn windows_build_number() -> u32 {
      let mut info = OSVERSIONINFOEXW::default();
      info.dwOSVersionInfoSize = std::mem::size_of::<OSVERSIONINFOEXW>() as u32;
      unsafe {
          let _ = RtlGetVersion(&mut info as *mut _ as *mut _);
      }
      info.dwBuildNumber
  }

  pub fn supports_exclude_from_capture() -> bool {
      windows_build_number() >= 19041
  }
  ```
  Note: `GetVersionEx` lies on Win10+ unless app manifest opts in. `RtlGetVersion` (NTDLL) returns the truth.

- [ ] **Step 3.2: Implement `harden_window` with SetWindowDisplayAffinity.**

  ```rust
  use windows::Win32::Foundation::HWND;
  use windows::Win32::UI::WindowsAndMessaging::{
      SetWindowDisplayAffinity, SetWindowPos, HWND_TOPMOST,
      SWP_NOMOVE, SWP_NOSIZE, SWP_NOACTIVATE,
      WDA_EXCLUDEFROMCAPTURE, WDA_MONITOR, WDA_NONE,
  };

  pub fn harden_window(window: &tauri::Window) {
      let Ok(raw) = window.hwnd() else { return };
      let hwnd = HWND(raw.0 as _);

      let affinity = if supports_exclude_from_capture() {
          WDA_EXCLUDEFROMCAPTURE
      } else {
          WDA_MONITOR  // black rectangle replacement; better than nothing
      };

      unsafe {
          let _ = SetWindowDisplayAffinity(hwnd, affinity);
          let _ = SetWindowPos(
              hwnd, HWND_TOPMOST, 0, 0, 0, 0,
              SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
          );
      }
  }

  pub fn harden_window_at_level(window: &tauri::Window, _level: i64) {
      // Windows has no "level" hierarchy; HWND_TOPMOST is binary topmost-or-not.
      // The macOS `level` parameter was per-window (config window 1001, main 1000)
      // but on Windows we just topmost everything that gets hardened.
      harden_window(window);
  }
  ```

- [ ] **Step 3.3: Wire `popup.rs` to use the cross-platform path.**

  The current popup hardening in `popup.rs:62-85` is gated `#[cfg(target_os = "macos")]`. Change it to call `crate::platform::harden_window(&window)` unconditionally — the platform module already returns the right impl.

- [ ] **Step 3.4: Empirical test on Win10/11 host.**

  Test procedure (no automated test possible — this is OS-level capture behavior):
  1. Launch DevOps Spike.
  2. Open the Windows Snipping Tool (Win+Shift+S) → screen-region snip. Confirm the overlay is absent from the snip.
  3. Start a Teams/Meet/Zoom screen share (share entire screen). On a second device or via OBS, capture the share. Confirm overlay absent.
  4. Repeat with the API key config window open.
  5. Repeat with an OAuth popup mid-flow.
  6. On a Win10 host with build < 19041 (if accessible), verify the fallback shows a black rectangle (not the overlay).

  Document results in `docs/windows-stealth-test-matrix.md`.

- [ ] **Step 3.5: Edge cases to verify (add to test matrix).**
  - GPU-accelerated capture (NVIDIA ShadowPlay, AMD ReLive): `WDA_EXCLUDEFROMCAPTURE` should still hide. ShadowPlay used to bypass; verify current behavior.
  - Game Bar (Win+G recording): same.
  - OBS Studio with `Window Capture` source set to DevOps Spike: should fail to capture (empty/black).
  - OBS Studio with `Display Capture` of entire monitor: should not include overlay.
  - Remote Desktop session: known leak (RDP uses different capture path). Document as residual leak in `STATE.md §7`.
  - Multi-monitor: confirm hardening applies regardless of which monitor the window sits on.

---

## Phase 4 — Caps Lock, cursor, tray, Dock-equivalent on Windows

**Goal:** Stealth Mode (`Ctrl+Alt+Shift+\` — the rebound `⌘⇧\`) hides the tray icon and disables Caps Lock LED, matching the macOS UX.

**Files:**
- Modify: `src-tauri/src/platform/windows.rs` — implement `set_capslock_disabled`, optionally `install_cursor_keeper`
- Modify: `src-tauri/src/lib.rs` — confirm tray icon hide path is platform-agnostic (Tauri tray API is cross-platform)

- [ ] **Step 4.1: Implement low-level keyboard hook for Caps Lock.**

  ```rust
  use std::sync::atomic::{AtomicBool, Ordering};
  use windows::Win32::UI::WindowsAndMessaging::{
      SetWindowsHookExW, UnhookWindowsHookEx, CallNextHookEx,
      HHOOK, WH_KEYBOARD_LL, KBDLLHOOKSTRUCT,
      HC_ACTION, WM_KEYDOWN, WM_SYSKEYDOWN,
  };
  use windows::Win32::Foundation::{LPARAM, WPARAM, LRESULT};
  use windows::Win32::UI::Input::KeyboardAndMouse::VK_CAPITAL;

  static CAPSLOCK_DISABLED: AtomicBool = AtomicBool::new(false);
  static mut HOOK_HANDLE: Option<HHOOK> = None;

  unsafe extern "system" fn capslock_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
      if code == HC_ACTION as i32 && CAPSLOCK_DISABLED.load(Ordering::Relaxed) {
          let kb = &*(l.0 as *const KBDLLHOOKSTRUCT);
          if kb.vkCode == VK_CAPITAL.0 as u32
             && (w.0 as u32 == WM_KEYDOWN || w.0 as u32 == WM_SYSKEYDOWN)
          {
              return LRESULT(1); // consume — Caps Lock toggle never happens
          }
      }
      CallNextHookEx(None, code, w, l)
  }

  pub fn set_capslock_disabled(disabled: bool) {
      CAPSLOCK_DISABLED.store(disabled, Ordering::Relaxed);
      unsafe {
          if disabled && HOOK_HANDLE.is_none() {
              if let Ok(h) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(capslock_hook), None, 0) {
                  HOOK_HANDLE = Some(h);
              }
          } else if !disabled {
              if let Some(h) = HOOK_HANDLE.take() {
                  let _ = UnhookWindowsHookEx(h);
              }
          }
      }
  }
  ```

  Important: the hook runs on the thread that called `SetWindowsHookExW`, and that thread MUST have a message pump. Tauri's main thread does. If we run this from a worker, it silently breaks. Add a doc comment to that effect.

  Also: if the Caps Lock LED is currently ON when the user hits stealth mode, the hook prevents further toggles but doesn't turn the LED off. Need to also send a synthetic Caps Lock keydown+keyup BEFORE installing the hook to flip it off if it was on:
  ```rust
  use windows::Win32::UI::Input::KeyboardAndMouse::{
      keybd_event, KEYEVENTF_KEYUP, KEYEVENTF_EXTENDEDKEY,
  };
  use windows::Win32::UI::WindowsAndMessaging::GetKeyState;

  fn capslock_is_on() -> bool {
      unsafe { (GetKeyState(VK_CAPITAL.0 as i32) & 0x0001) != 0 }
  }

  fn toggle_capslock_off_if_on() {
      if capslock_is_on() {
          unsafe {
              keybd_event(VK_CAPITAL.0 as u8, 0, KEYEVENTF_EXTENDEDKEY, 0);
              keybd_event(VK_CAPITAL.0 as u8, 0, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP, 0);
          }
      }
  }
  ```
  Call this at the start of `set_capslock_disabled(true)`.

- [ ] **Step 4.2: Confirm tray icon hide works on Windows.**

  Tauri's `TrayIcon::set_visible(bool)` is cross-platform. No code change expected — just verify the existing `lib.rs:1091` path works on Windows. Empirical check: stealth on → tray icon disappears from system tray (notification area). Stealth off → reappears.

- [ ] **Step 4.3: Hide app from taskbar (Windows analogue to Dock hiding).**

  Tauri window option: `.skip_taskbar(true)` on `WindowBuilder`. Find every `WindowBuilder::new(...)` call site (main window, config window, popup) and add `.skip_taskbar(true)`. This is cross-platform safe (no-op on macOS).

- [ ] **Step 4.4: Hide from Alt+Tab on Windows.**

  Two-step:
  1. `.skip_taskbar(true)` (above) — removes most Alt+Tab entries.
  2. Set `WS_EX_TOOLWINDOW` extended style to remove the residual Alt+Tab presence:
     ```rust
     use windows::Win32::UI::WindowsAndMessaging::{
         GetWindowLongPtrW, SetWindowLongPtrW,
         GWL_EXSTYLE, WS_EX_TOOLWINDOW,
     };
     pub fn hide_from_alt_tab(window: &tauri::Window) {
         let Ok(raw) = window.hwnd() else { return };
         let hwnd = HWND(raw.0 as _);
         unsafe {
             let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
             SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_TOOLWINDOW.0 as isize);
         }
     }
     ```
     Call from `harden_window` after setting display affinity.

- [ ] **Step 4.5: Cursor keeper — defer.**

  Windows doesn't auto-hide cursor on typing in standard apps. The macOS `install_cursor_keeper` is solving a problem that doesn't exist on Windows. Leave the stub as a no-op. Document in `STATE.md`.

- [ ] **Step 4.6: Test the stealth toggle end-to-end.**

  1. Launch app. Tray icon visible. Caps Lock LED toggles normally.
  2. Press `Ctrl+Alt+Shift+\` (the rebound stealth shortcut — wired in Phase 5). Tray icon disappears. Caps Lock no longer toggles when pressed, LED stays off.
  3. Press again. Tray returns. Caps Lock toggles normally.

---

## Phase 5 — Global shortcuts: Hyper translation

**Goal:** Every macOS `⌃⌥⌘X` shortcut works on Windows as `Ctrl+Alt+Shift+X`. The Tauri `global-shortcut` plugin is cross-platform; we just rebind the keys.

**Files:**
- Modify: `src-tauri/src/lib.rs` — `register_global_shortcuts` function (lines ~1121-1197 per inventory)

- [ ] **Step 5.1: Add a Hyper constant that switches per platform.**

  Near the top of `lib.rs`:
  ```rust
  #[cfg(target_os = "macos")]
  const HYPER: Modifiers = Modifiers::CONTROL
      .union(Modifiers::ALT)
      .union(Modifiers::SUPER);

  #[cfg(target_os = "windows")]
  const HYPER: Modifiers = Modifiers::CONTROL
      .union(Modifiers::ALT)
      .union(Modifiers::SHIFT);

  #[cfg(not(any(target_os = "macos", target_os = "windows")))]
  const HYPER: Modifiers = Modifiers::CONTROL.union(Modifiers::ALT).union(Modifiers::SHIFT);
  ```
  Note: `Modifiers::union` may not be `const`. If not, fall back to a function `fn hyper() -> Modifiers { ... }`.

- [ ] **Step 5.2: Replace every `Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER` in the shortcut registration with `HYPER`.**

  Lines from inventory: 1131, 1153, 1186-1188, 1189-1197. The stealth shortcut at 1121 (`⌘⇧\`) becomes a separate per-platform thing:
  ```rust
  #[cfg(target_os = "macos")]
  let stealth_shortcut = Shortcut::new(Some(Modifiers::SUPER | Modifiers::SHIFT), Code::Backslash);
  #[cfg(target_os = "windows")]
  let stealth_shortcut = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SHIFT), Code::Backslash);
  ```
  On Windows, the stealth shortcut shares the Hyper prefix because there's no clean equivalent to `⌘⇧\`.

- [ ] **Step 5.3: Collision audit on Windows.**

  Verify each Hyper-bound key (L, V, 1, 2, 3, G, I, A, C, S, ↑, ↓, ↩, \\) doesn't collide with:
  - Windows system shortcuts (`Win+L`, `Win+Shift+S`, etc.) — only Win-modified, so safe with Ctrl+Alt+Shift.
  - Common browser shortcuts (`Ctrl+Shift+L` for clear-browsing in some browsers — but those need browser focus; global shortcuts intercept first).
  - Office/Teams/Zoom shortcuts — verify none use Ctrl+Alt+Shift+letter combos. Spot-check: Teams uses Ctrl+Shift, Zoom uses Alt+letter. Ctrl+Alt+Shift is mostly unbound.
  - AltGr issue: on some EU keyboard layouts, AltGr = Ctrl+Alt. Adding Shift to make Ctrl+Alt+Shift breaks AltGr-typed characters... actually no, AltGr is typed without Shift, so Ctrl+Alt+Shift+letter is distinct. Verify on a Spanish keyboard (Mario's daily driver).

  Document the audit results in `docs/windows-shortcut-audit.md`.

- [ ] **Step 5.4: Update the UI legend on Windows.**

  The chrome bar shows `⌃⌥⌘` as the Hyper prefix legend (`src/index.html` + `src/styles.css`). On Windows it should show `Ctrl+Alt+Shift` or `⌃⌥⇧`. Two options:
  1. Use JS to detect platform at boot (`navigator.userAgentData.platform` or `navigator.platform`) and swap the prefix label.
  2. Inject from Rust via a Tauri command `get_platform_hyper_label() -> String`.

  Prefer option 2 — single source of truth in Rust. Implement:
  ```rust
  #[tauri::command]
  fn get_hyper_label() -> &'static str {
      #[cfg(target_os = "macos")] { "⌃⌥⌘" }
      #[cfg(target_os = "windows")] { "Ctrl+Alt+Shift" }
      #[cfg(not(any(target_os = "macos", target_os = "windows")))] { "Ctrl+Alt+Shift" }
  }
  ```
  Add to `invoke_handler!`. Call from `main.js` at boot, write into the `.hyper-legend` DOM node.

- [ ] **Step 5.5: Test every shortcut.**

  Walk the table in `STATE.md §5`. For each row, press the Windows equivalent (`Ctrl+Alt+Shift+X`) and confirm the action fires (tab switch, language cycle, etc.).

---

## Phase 6 — Windows sidecar in Rust (DeepgramLive-win)

**Goal:** A standalone Rust binary that captures system audio via WASAPI loopback, captures mic via WASAPI default capture, streams both to Deepgram WebSocket with `language=multi`, and emits the same JSON-lines protocol on stdout that the Swift sidecar emits. The Tauri Rust core needs zero changes to consume it.

**Files:**
- Create: `deepgram-live-win/Cargo.toml`
- Create: `deepgram-live-win/src/main.rs`
- Create: `deepgram-live-win/src/audio.rs` — WASAPI capture logic
- Create: `deepgram-live-win/src/ws.rs` — Deepgram client
- Create: `deepgram-live-win/src/vad.rs` — same threshold logic as Swift
- Create: `deepgram-live-win/src/questions.rs` — same dedup + `?`-terminator detection
- Create: `deepgram-live-win/build.sh` and `deepgram-live-win/build.ps1`

- [ ] **Step 6.1: Create the workspace structure.**

  `deepgram-live-win/Cargo.toml`:
  ```toml
  [package]
  name = "deepgram-live-win"
  version = "0.1.0"
  edition = "2021"

  [[bin]]
  name = "DeepgramLive"
  path = "src/main.rs"

  [dependencies]
  cpal = "0.15"
  tokio = { version = "1", features = ["full"] }
  tokio-tungstenite = { version = "0.23", features = ["native-tls"] }
  futures-util = "0.3"
  serde = { version = "1", features = ["derive"] }
  serde_json = "1"
  url = "2"
  ```

  Decision point: `cpal` is the high-level abstraction. If `cpal`'s loopback support proves flaky, fall back to the lower-level `wasapi` crate or raw `windows` crate `IAudioClient` calls. Validate cpal works first.

- [ ] **Step 6.2: Port the Swift VAD and question-extraction logic verbatim.**

  `src/vad.rs`:
  ```rust
  pub const VAD_PEAK_THRESHOLD: f32 = 0.02; // -34 dBFS, matches Swift
  pub const HANGOVER_BUFFERS: usize = 15;   // ~1.5s tail at ~100ms buffers

  pub struct Vad {
      hangover: usize,
  }

  impl Vad {
      pub fn new() -> Self { Self { hangover: 0 } }

      pub fn should_send(&mut self, samples: &[f32]) -> bool {
          let peak = samples.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
          if peak > VAD_PEAK_THRESHOLD {
              self.hangover = HANGOVER_BUFFERS;
              true
          } else if self.hangover > 0 {
              self.hangover -= 1;
              true
          } else {
              false
          }
      }
  }
  ```

  `src/questions.rs`: port `extractQuestionSentences` from `main.swift:66-98` with the same Spanish + English starters array and dedupe-against-last-50 ring buffer.

- [ ] **Step 6.3: Implement WASAPI system-audio loopback via cpal.**

  `src/audio.rs`:
  ```rust
  use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
  use cpal::{SampleFormat, StreamConfig};
  use std::sync::mpsc::Sender;

  /// Captures the default render endpoint in loopback mode and pushes 16kHz
  /// mono f32 samples to `tx`. Returns a Stream handle that must be kept
  /// alive (drop = stop).
  pub fn start_system_loopback(tx: Sender<Vec<f32>>) -> Result<cpal::Stream, Box<dyn std::error::Error>> {
      let host = cpal::default_host();
      // cpal exposes loopback as input on default OUTPUT device on Windows.
      let device = host.default_output_device().ok_or("no default output device")?;
      let config = device.default_input_config()?;

      let sample_rate = config.sample_rate().0;
      let channels = config.channels() as usize;

      let stream = device.build_input_stream(
          &config.config(),
          move |data: &[f32], _| {
              // Downmix to mono and resample to 16kHz if needed.
              let mono = downmix_to_mono(data, channels);
              let resampled = resample_to_16k(&mono, sample_rate);
              let _ = tx.send(resampled);
          },
          |err| eprintln!("loopback err: {err}"),
          None,
      )?;
      stream.play()?;
      Ok(stream)
  }
  ```

  Note: cpal historically had loopback support gated by feature flag or differing per OS. Verify the API in current cpal (0.15+). If cpal lacks Windows loopback, use the `wasapi` crate directly with `Direction::Render` + loopback flag.

  Mic capture mirrors the same shape on `default_input_device()`.

- [ ] **Step 6.4: Exclude our own process audio from the loopback.**

  Windows 10 build 20348+ (Win11 / late Win10 server) supports the process-loopback API (`ActivateAudioInterfaceAsync` with `AUDIOCLIENT_ACTIVATION_PARAMS` and `PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE`). On older Win10 there's no exclusion — webview audio will be captured back into Deepgram, causing self-talk.

  Mitigation matrix:
  - Win 11 / Win10 build ≥ 20348: use process-loopback API to exclude `GetCurrentProcessId()` and its tree.
  - Win10 < 20348: leave system loopback as-is. Document the self-talk risk. Workaround for user: route AI service audio output (TTS readback if any) to a dummy sink.

  Implement the modern path conditionally:
  ```rust
  if windows_build_number() >= 20348 {
      start_process_excluded_loopback(/* current pid */)
  } else {
      start_system_loopback()
  }
  ```

- [ ] **Step 6.5: Port the Deepgram WebSocket client from Swift to Rust.**

  `src/ws.rs`:
  ```rust
  use futures_util::{SinkExt, StreamExt};
  use tokio_tungstenite::{connect_async, tungstenite::Message};
  use url::Url;

  pub async fn run_deepgram(
      api_key: String,
      language: String,
      mut audio_rx: tokio::sync::mpsc::Receiver<Vec<u8>>, // PCM 16-bit LE bytes
  ) -> Result<(), Box<dyn std::error::Error>> {
      let url = format!(
          "wss://api.deepgram.com/v1/listen?model=nova-3&language={}\
           &smart_format=true&punctuate=true&diarize=true&interim_results=false\
           &encoding=linear16&sample_rate=16000&channels=1",
          language,
      );

      let mut req = Url::parse(&url)?.into_client_request()?;
      req.headers_mut().insert("Authorization", format!("Token {}", api_key).parse()?);

      let (mut ws, _) = connect_async(req).await?;

      // Spawn keepalive ticker.
      let mut keepalive = tokio::time::interval(std::time::Duration::from_secs(5));

      loop {
          tokio::select! {
              Some(pcm) = audio_rx.recv() => {
                  ws.send(Message::Binary(pcm)).await?;
              }
              _ = keepalive.tick() => {
                  ws.send(Message::Text(r#"{"type":"KeepAlive"}"#.into())).await?;
              }
              Some(msg) = ws.next() => {
                  let Ok(Message::Text(txt)) = msg else { continue };
                  handle_deepgram_response(&txt);
              }
          }
      }
  }
  ```

  `handle_deepgram_response` parses Deepgram JSON (final transcript with words array + diarization speaker IDs) and emits `{"type":"question","text":"...","speaker":N}` JSON lines to stdout when a sentence ending in `?` is detected. Same dedupe ring as Swift.

- [ ] **Step 6.6: Wire main.rs together.**

  `src/main.rs`:
  - Parse `--language` argv (default "multi").
  - Read `DEEPGRAM_API_KEY` env var; exit 2 if missing.
  - Spawn loopback capture + mic capture (parallel pipes).
  - Spawn one Deepgram session for system audio. (For Phase 6.6, mic goes to a second Deepgram session — same model. Mark in JSON which speaker the question came from.)
  - Tokio runtime, `select!` over channels, emit JSON lines on stdout.
  - Match the Swift `setvbuf` line-buffering with `BufWriter::new(stdout())` flush after every println.

- [ ] **Step 6.7: Build for both Windows targets.**

  `deepgram-live-win/build.ps1`:
  ```powershell
  $ErrorActionPreference = "Stop"
  cargo build --release --target x86_64-pc-windows-msvc
  cargo build --release --target aarch64-pc-windows-msvc
  Copy-Item target\x86_64-pc-windows-msvc\release\DeepgramLive.exe `
    ..\src-tauri\binaries\DeepgramLive-x86_64-pc-windows-msvc.exe -Force
  Copy-Item target\aarch64-pc-windows-msvc\release\DeepgramLive.exe `
    ..\src-tauri\binaries\DeepgramLive-aarch64-pc-windows-msvc.exe -Force
  ```

  Verify Tauri's sidecar resolver picks these up. In `tauri.conf.json`, the `externalBin: ["binaries/DeepgramLive"]` line stays unchanged — Tauri appends the triple at runtime.

- [ ] **Step 6.8: Implement `listen_supported` for Windows.**

  In `platform/windows.rs`, replace the Phase-2 stub:
  ```rust
  pub fn listen_supported() -> bool {
      // WASAPI loopback works on Win10 1809+, but we gate on 19041 because
      // that's where WDA_EXCLUDEFROMCAPTURE landed — without stealth, listen
      // mode would reveal the overlay during the meeting it's transcribing.
      windows_build_number() >= 19041
  }
  ```

- [ ] **Step 6.9: Empirical validation.**

  1. Launch a Zoom / Meet / Teams meeting with two participants.
  2. Have the other participant talk in English.
  3. Toggle Listen Mode (`Ctrl+Alt+Shift+L`).
  4. Confirm questions appear in the teleprompter rail within 1-2s.
  5. Repeat with Spanish speaker.
  6. Repeat with code-switching (ES ↔ EN mid-sentence) and `language=multi`.
  7. Confirm own webview audio (AI TTS if any) is excluded on Win10 ≥ 20348.
  8. Confirm latency is comparable to macOS (~500-800ms from `?` spoken to teleprompter entry).

  Log `%TEMP%\deepgram-live.log` exists and contains finals.

---

## Phase 7 — Permissions, onboarding, WebView2 install gate

**Goal:** First-run on Windows checks for WebView2 Runtime, prompts microphone permission via WinRT, and surfaces the API key config window.

**Files:**
- Modify: `src-tauri/src/listen/permissions.rs` — Windows mic permission check via WinRT
- Modify: `src-tauri/src/lib.rs` — boot-time WebView2 Runtime check
- Modify: `src/main.js` — Windows onboarding messaging

- [ ] **Step 7.1: WebView2 Runtime presence check.**

  Add a Rust command:
  ```rust
  #[tauri::command]
  fn webview2_installed() -> bool {
      #[cfg(target_os = "windows")]
      {
          use windows::Win32::System::Registry::*;
          // Check HKLM\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{...}\pv
          // (system-wide) AND HKCU equivalent (per-user install).
          // Return true if either has a non-empty version string.
          check_webview2_registry()
      }
      #[cfg(not(target_os = "windows"))]
      { true }
  }
  ```

  If `webview2_installed() == false`, JS shows a fullscreen modal: "DevOps Spike requires Microsoft Edge WebView2. [Install]" → opens the WebView2 bootstrapper URL `https://go.microsoft.com/fwlink/p/?LinkId=2124703`.

  Tauri 2 already auto-installs WebView2 on first run via the bundler's `webview-runtime` setting; verify that's enabled in `tauri.conf.json` under `bundle.windows`. If not, add:
  ```json
  "windows": {
    "webviewInstallMode": { "type": "downloadBootstrapper" }
  }
  ```

- [ ] **Step 7.2: Microphone permission (Windows).**

  Modern Windows requires apps to declare mic capability in their app manifest and the user grants/denies in `ms-settings:privacy-microphone`. For desktop (non-MSIX) apps, the OS doesn't strictly enforce — WASAPI capture works without explicit permission. But mic privacy is gated globally via `Allow apps to access your microphone` toggle in Settings.

  Add a probe:
  ```rust
  pub fn check_microphone_permission() -> Status {
      // Try a 100ms WASAPI capture session. If it returns empty buffers
      // or fails with AUDCLNT_E_DEVICE_INVALIDATED, mic is blocked.
      // If it returns silence-but-nonzero samples, mic is accessible.
      // Cheap heuristic; not perfect but adequate for onboarding hint.
      probe_mic_briefly()
  }
  ```

- [ ] **Step 7.3: Onboarding flow update.**

  `src/main.js` boot sequence on Windows:
  1. `invoke('webview2_installed')` — if false, show install modal, halt.
  2. `invoke('is_listen_supported')` — if false (build < 19041), pin `body.listen-unsupported` (existing class), tray shows "Listen Mode requires Windows 10 build 19041+".
  3. `invoke('get_api_key_status')` — if no key and listen supported, auto-open config window.

  Translate the macOS-specific copy in the config window's onboarding text:
  - Replace "macOS 13+ required" with "Windows 10 build 19041+ required".
  - Replace "Screen Recording permission" with "(no equivalent — Windows allows WASAPI loopback without TCC)".

- [ ] **Step 7.4: Paths — Application Support equivalent.**

  Verify `app.path().app_local_data_dir()` returns `%LOCALAPPDATA%\com.devops.spike\` on Windows. Storage of `deepgram_api_key.txt`: instead of chmod 0600 (no-op on Windows), use the DPAPI wrapper:
  ```rust
  #[cfg(target_os = "windows")]
  fn write_api_key_secure(path: &Path, key: &str) -> std::io::Result<()> {
      let blob = dpapi_protect(key.as_bytes())?;
      std::fs::write(path, blob)
  }
  ```
  This uses `CryptProtectData` (DPAPI) bound to the current user account, so other users on the same machine can't read the key even with filesystem access.

- [ ] **Step 7.5: Test the boot flow.**

  Run on a clean Windows 10 VM with no WebView2 installed. Confirm:
  1. Install modal appears, link opens bootstrapper.
  2. After install, app launches normally.
  3. API key prompt appears.
  4. Saving the key writes a DPAPI-protected blob to `%LOCALAPPDATA%\com.devops.spike\deepgram_api_key.dat`.
  5. Restarting the app reads the key back successfully.

---

## Phase 8 — Build pipeline + MSI installer

**Goal:** `npm run tauri build -- --target x86_64-pc-windows-msvc` produces a `.msi` and `.exe` installer. Document the SmartScreen bypass for users.

**Files:**
- Modify: `src-tauri/tauri.conf.json` — Windows bundle settings
- Create: `docs/install-windows.md` — user-facing install + SmartScreen bypass instructions

- [ ] **Step 8.1: Add Windows bundle config to `tauri.conf.json`.**

  ```json
  "bundle": {
    ...
    "windows": {
      "webviewInstallMode": { "type": "downloadBootstrapper" },
      "wix": {
        "language": ["en-US", "es-ES"]
      },
      "nsis": {
        "installMode": "perUser",
        "installerIcon": "icons/icon.ico"
      }
    }
  }
  ```

  Tauri bundles both `.msi` (WiX) and `.exe` (NSIS) by default. Per-user install avoids UAC prompt at install time — important UX win.

- [ ] **Step 8.2: Generate Windows icon (`.ico` multi-resolution).**

  `src-tauri/scripts/gen_icon.py` already produces `.icns`. Extend it to also write `icons/icon.ico` containing 16, 32, 48, 64, 128, 256 px frames using PIL:
  ```python
  from PIL import Image
  sizes = [(16,16),(32,32),(48,48),(64,64),(128,128),(256,256)]
  imgs = [base_img.resize(s, Image.LANCZOS) for s in sizes]
  imgs[0].save('icons/icon.ico', format='ICO', sizes=sizes, append_images=imgs[1:])
  ```

- [ ] **Step 8.3: Build the installers.**

  ```powershell
  npm run tauri build -- --target x86_64-pc-windows-msvc
  npm run tauri build -- --target aarch64-pc-windows-msvc
  ```

  Expected output:
  - `src-tauri/target/x86_64-pc-windows-msvc/release/bundle/msi/DevOps Spike_0.1.0_x64_en-US.msi`
  - `src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/DevOps Spike_0.1.0_x64-setup.exe`
  - ARM equivalents.

  File size sanity check: should be ~5-8 MB for the `.exe` (NSIS compresses well), ~10-15 MB for `.msi`.

- [ ] **Step 8.4: Document SmartScreen workaround.**

  `docs/install-windows.md`:
  ```markdown
  # Installing DevOps Spike on Windows

  ## First-run SmartScreen warning

  The installer is unsigned (no Authenticode certificate). Windows SmartScreen
  will show "Windows protected your PC".

  1. Click **More info** (small link, easy to miss).
  2. Click **Run anyway**.

  ## Required Windows version

  - **Full features:** Windows 10 build 19041 (May 2020 Update) or newer, or
    Windows 11. Run `winver` to check.
  - **Degraded:** older Windows 10 still installs but Listen Mode is disabled.

  ## WebView2 Runtime

  Installer auto-downloads WebView2 if not present. Required for the AI
  service webviews (Claude / Gemini / ChatGPT).
  ```

- [ ] **Step 8.5: Smoke-test the installer on a clean VM.**

  Spin up a fresh Win10 VM (no Rust, no dev tools). Run the `.exe` installer:
  1. SmartScreen appears → bypass.
  2. NSIS installer runs, completes silently (per-user, no UAC).
  3. Start Menu has "DevOps Spike" shortcut.
  4. Launch → boot flow completes, API key prompt appears.

---

## Phase 9 — Validation matrix

**Goal:** Confirm feature parity with the macOS build across the supported Windows version range.

- [ ] **Step 9.1: Build a matrix doc `docs/windows-validation-matrix.md`.**

  | Feature | Win10 17763 | Win10 19041 | Win10 22000+ | Win11 |
  |---|---|---|---|---|
  | App launches | ✓ expected | ✓ expected | ✓ expected | ✓ expected |
  | WebView2 install prompt | ✓ | ✓ | ✓ | pre-installed |
  | Tabs CLAUDE/GEMINI/GPT | ✓ | ✓ | ✓ | ✓ |
  | OAuth login (Claude) | ✓ | ✓ | ✓ | ✓ |
  | OAuth login (Gemini) | ✓ | ✓ | ✓ | ✓ |
  | OAuth login (ChatGPT) | ✓ | ✓ | ✓ | ✓ |
  | Stealth: invisible in snip | WDA_MONITOR fallback (black box) | ✓ EXCLUDE | ✓ EXCLUDE | ✓ EXCLUDE |
  | Stealth: invisible in Teams share | WDA_MONITOR | ✓ | ✓ | ✓ |
  | Listen Mode UI visible | hidden | ✓ | ✓ | ✓ |
  | Question detection EN | n/a | ✓ | ✓ | ✓ |
  | Question detection ES | n/a | ✓ | ✓ | ✓ |
  | Process audio exclusion | n/a | partial | ✓ (≥20348) | ✓ |
  | Global shortcuts | ✓ | ✓ | ✓ | ✓ |
  | Tray hide on stealth | ✓ | ✓ | ✓ | ✓ |
  | Caps Lock disable on stealth | ✓ | ✓ | ✓ | ✓ |
  | Inject question into AI | ✓ | ✓ | ✓ | ✓ |
  | Send (Ctrl+Alt+Shift+S) | ✓ | ✓ | ✓ | ✓ |

  Fill empirically. Mark blockers in red.

- [ ] **Step 9.2: Compare against macOS feature matrix in STATE.md §11.** Identify any unexpected gaps and address before declaring port complete.

---

## Phase 10 — STATE.md + memory updates

- [ ] **Step 10.1: Update `STATE.md`.**

  Add a §16 "Windows port status" mirroring §11 macOS compatibility. Update §13 with the chronological log of Phases 1-9. Update §2 builds-shipped table with the Windows MSI/EXE sizes.

- [ ] **Step 10.2: Update `STATE.md` §14 open items.**

  Remove "Field-test x86_64 build on actual Intel hardware" (subsumed by Windows port). Add new Windows-specific TODOs (process loopback exclusion on Win10 ≥ 20348 if not done; remote-desktop leak documentation).

- [ ] **Step 10.3: Update auto-memory `project_devops_spike.md`.**

  Append a "Windows port (2026-05-18)" section noting:
  - Sidecar split: macOS Swift, Windows Rust (`deepgram-live-win/`).
  - Hyper prefix translation: `⌃⌥⌘` → `Ctrl+Alt+Shift`.
  - Stealth via `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`, gated on Win10 build ≥ 19041.
  - Build host: Parallels VM (or equivalent).

---

## Phase 11 — Defer / out-of-scope items

These were considered and explicitly deferred. Documenting so the next agent doesn't redo the analysis.

- **Rewriting macOS sidecar in Rust.** Out of scope. The Swift sidecar works; touching it during a Windows port doubles risk surface. Schedule for a separate "unify sidecar in Rust" plan after Windows ships.
- **EV code-signing certificate.** $300/year; not justified for a spike. Document SmartScreen bypass instead.
- **MSIX packaging.** Modern Windows packaging format, requires Store signing or sideload cert config. Overkill for a personal-use spike. Stick with WiX/NSIS.
- **ARM64 Windows daily testing.** Mario's primary host is Apple Silicon, so ARM Windows is the most accessible target via Parallels. x64 Windows testing requires either a separate VM or a real Intel machine — schedule sparingly.
- **Linux build.** Tauri supports it, but capture/stealth has no Wayland-friendly equivalent (no `NSWindowSharingNone` analogue). Not in scope.
- **Captions-style inline overlay on screen-shared video.** Brainstormed as a Windows-only feature (overlay sits on top of the meeting tile, captures via mss). Out of scope; this plan only ports existing features.

---

## Self-Review (run after writing, before handing off)

**Spec coverage:**
- macOS feature surface fully inventoried in Explore agent output? ✓
- Every macOS-specific item from inventory has a Windows-equivalent task? ✓ (Phases 3-7 cover stealth, audio, permissions, shortcuts, tray, Caps Lock; cursor keeper explicitly deferred as not-applicable)
- Sidecar replacement strategy explicit? ✓ (Phase 6 — Rust + cpal)
- Build/install path documented? ✓ (Phase 8)

**Placeholders:**
- No "TODO Phase X" placeholders in committed code intentions — they exist only as comments in stub bodies during Phase 2, with concrete fill-in tasks in Phases 3-7. Acceptable.
- "Verify on a Spanish keyboard" (Phase 5.3) — concrete action, not a placeholder.

**Type consistency:**
- `harden_window` signature `(&Window)` consistent across `platform/macos.rs` and `platform/windows.rs`? ✓
- `Status` enum referenced in Phase 2.6 and Phase 7.2 — defined in existing `listen/permissions.rs` (verified during inventory). ✓
- `HYPER` constant approach in Phase 5.1 with fallback if `union` isn't const — flagged inline. ✓

**Risk items called out:**
- cpal Windows loopback maturity (Phase 6.1) — fallback to `wasapi` crate documented.
- Process loopback exclusion availability on Win10 < 20348 (Phase 6.4) — risk + mitigation documented.
- AltGr keyboard collision (Phase 5.3) — verification step included.
- Tauri sidecar autoinstall path (Phase 7.1) — verification step included.

---

## Execution Handoff

Plan saved to `docs/superpowers/plans/2026-05-18-windows-10-port.md`.

Two execution options:

**1. Subagent-Driven (recommended)** — Dispatch fresh subagent per task, review between tasks, fast iteration. Best for this plan because Phase 6 (sidecar) is the highest-risk and benefits from fresh-context per attempt.

**2. Inline Execution** — Execute tasks in this session using executing-plans, batch with checkpoints.

Recommend: **start with Phase 0 confirmation, then Phase 1 (env setup) manually**, because env setup is OS-side configuration where agents add little value. Hand off Phases 2+ to subagents.
