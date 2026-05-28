const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

// Block native context menu — the WKWebView "Reload / Inspect Element / Back"
// NSMenu is owned by the system, not our window, so it bypasses NSWindowSharingNone
// and would render visibly on a screen share if any right-click happens.
document.addEventListener("contextmenu", (e) => e.preventDefault(), true);

const SERVICE_LABEL = {
  claude: "CLAUDE",
  gemini: "GEMINI",
  gpt: "GPT",
  recall: "RECALL",
};

window.addEventListener("DOMContentLoaded", async () => {
  // ── Hyper prefix label (per-platform) ──────────────────────
  // macOS: ⌃⌥⌘ (Control+Option+Command).
  // Windows: Ctrl+Alt+Shift (Win+L is hard-coded as lock-workstation, so SUPER
  // can't be the Hyper bit). Rust owns the source of truth; we just paint it.
  try {
    const label = await invoke("get_hyper_label");
    document.querySelectorAll(".chrome__prefix").forEach((el) => {
      el.textContent = label;
    });
  } catch (_) {
    // Older build without get_hyper_label — leave the static ⌃⌥⌘ in place.
  }

  // ── Cold start ─────────────────────────────────────────────
  // Tell Rust to show the window AFTER CSS is applied. Until window_ready
  // returns the window is invisible and no white flash is possible. As soon
  // as the call resolves, we add `booted` so the first painted frame already
  // contains animation frame 0 — perfectly synced reveal.
  try {
    await invoke("window_ready");
  } catch (err) {
    console.error("window_ready failed", err);
  }

  // ── Restore persisted opacity ──────────────────────────────
  // Stored as integer percent (30-100). Applied to ALL app windows including
  // the AI tabs (Claude/Gemini/GPT) by design — uniform translucency.
  try {
    const stored = localStorage.getItem("devops:opacity");
    const pct = stored ? parseInt(stored, 10) : 100;
    if (Number.isFinite(pct) && pct !== 100) {
      invoke("set_app_opacity", { opacity: Math.max(30, Math.min(100, pct)) / 100 })
        .catch((err) => console.error("set_app_opacity failed", err));
    }
  } catch (_) {}
  requestAnimationFrame(() => {
    document.body.classList.add("booted");
  });
  // Lock-in pulse on the dot at ~700ms (right as the tab cascade lands).
  // Self-removes the class so the idle dot-pulse resumes seamlessly.
  setTimeout(() => {
    const dot = document.querySelector(".chrome__dot");
    if (!dot) return;
    dot.classList.add("locking-in");
    setTimeout(() => dot.classList.remove("locking-in"), 620);
  }, 700);
  // `booted` is intentionally permanent — animations are forwards-filled so
  // the visible end-state is held without needing to strip the class.

  // ── Stealth indicator ──────────────────────────────────────
  // The STEALTH overlay (with its embedded dot) slides in/out via CSS
  // when body.stealth-on toggles. The slide is the cue — no extra
  // lock-in pulse needed.
  listen("stealth-changed", (event) => {
    document.body.classList.toggle("stealth-on", event.payload === true);
  }).catch((err) => console.error("stealth listener failed", err));

  // ── API key + listen-support gate ─────────────────────────
  // Two-level gate:
  //   1. listen_supported (macOS 13+): if false, we permanently pin
  //      no-key + listen-unsupported. LSTN/MULTI stay hidden, the config
  //      window does NOT auto-open, and api-key-changed events are
  //      ignored. Same single binary serves Monterey users with the
  //      Listen pipeline gracefully disabled.
  //   2. api-key configured: if listen_supported is true, normal flow —
  //      pop the config window on cold start when there's no key.
  let listenSupported = true;
  try {
    listenSupported = await invoke("is_listen_supported");
  } catch (err) {
    console.error("is_listen_supported failed", err);
  }
  function applyKeyStatus(status) {
    if (!listenSupported) return; // pinned no-key, do not toggle off
    const ok = !!(status && status.configured);
    document.body.classList.toggle("no-key", !ok);
  }
  if (!listenSupported) {
    document.body.classList.add("no-key", "listen-unsupported");
  } else {
    try {
      const status = await invoke("get_api_key_status");
      applyKeyStatus(status);
      if (!status || !status.configured) {
        // Defer to next frame so the chrome boot cascade can land first,
        // then the config window slides in over the settled overlay.
        requestAnimationFrame(() => {
          invoke("open_api_key_config").catch((err) =>
            console.error("open_api_key_config failed", err),
          );
        });
      }
    } catch (err) {
      console.error("get_api_key_status failed", err);
    }
  }
  listen("api-key-changed", (event) => {
    applyKeyStatus(event.payload);
  }).catch((err) => console.error("api-key-changed subscribe failed", err));

  // ── Anti-selection ─────────────────────────────────────────
  document.addEventListener("selectstart", (e) => e.preventDefault());
  document.addEventListener("dragstart", (e) => e.preventDefault());

  // ── Drag ───────────────────────────────────────────────────
  // Manual drag via pointer events + Rust set_position. The OS-native path
  // (`start_dragging` → `ReleaseCapture` + `WM_NCLBUTTONDOWN(HTCAPTION)`) is
  // unusable here because:
  //   1. WebView2 runs the chrome webview in a separate process from the
  //      host. `ReleaseCapture` in the host process can't release the
  //      capture held by WebView2's renderer process.
  //   2. `data-tauri-drag-region` is non-recursive in Tauri 2 and conflicts
  //      with manual listeners — github.com/tauri-apps/tauri/issues/9901.
  //   3. Tauri's multi-webview `Window` (Window + add_child(Webview)) is
  //      unstable and the drag-region IPC plumbing isn't reliably wired.
  // Pointer-capture keeps mousemove deltas flowing even when the user drags
  // past the chrome's bounds — critical for dragging the window across the
  // screen edge into a second monitor.
  const chromeEl = document.querySelector(".chrome");
  let dragging = false;
  let lastX = 0;
  let lastY = 0;

  chromeEl.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    if (e.target.closest("button, input, [data-no-drag]")) return;
    dragging = true;
    lastX = e.screenX;
    lastY = e.screenY;
    try {
      chromeEl.setPointerCapture(e.pointerId);
    } catch (_) {}
    window.getSelection()?.removeAllRanges();
  });

  chromeEl.addEventListener("pointermove", (e) => {
    if (!dragging) return;
    const dx = e.screenX - lastX;
    const dy = e.screenY - lastY;
    if (dx === 0 && dy === 0) return;
    lastX = e.screenX;
    lastY = e.screenY;
    // Fire-and-forget — never await; awaiting on every pointermove would
    // serialize the IPC and the window would lag behind the cursor.
    invoke("drag_window_by", { dx, dy }).catch(() => {});
  });

  const endDrag = (e) => {
    if (!dragging) return;
    dragging = false;
    try {
      chromeEl.releasePointerCapture(e.pointerId);
    } catch (_) {}
  };
  chromeEl.addEventListener("pointerup", endDrag);
  chromeEl.addEventListener("pointercancel", endDrag);

  // ── Tab switcher ───────────────────────────────────────────
  const tabs = document.querySelectorAll(".tab");
  const linkTarget = document.querySelector(".chrome__link-target");
  let linkingTimer = null;

  // Restore active tab from Rust-side persisted state. Dev rebuilds restart
  // the binary and the AI webview would otherwise always reopen on Gemini.
  try {
    const initial = await invoke("get_initial_service");
    tabs.forEach((t) => {
      const isActive = t.dataset.service === initial;
      t.classList.toggle("tab--active", isActive);
      t.setAttribute("aria-selected", isActive ? "true" : "false");
    });
    if (linkTarget && SERVICE_LABEL[initial]) {
      linkTarget.textContent = SERVICE_LABEL[initial];
    }
  } catch (err) {
    console.error("get_initial_service failed", err);
  }

  tabs.forEach((tab) => {
    tab.addEventListener("click", async () => {
      const service = tab.dataset.service;
      if (tab.classList.contains("tab--active")) return;

      tabs.forEach((t) => {
        t.classList.toggle("tab--active", t === tab);
        t.setAttribute("aria-selected", t === tab ? "true" : "false");
      });

      // Enter linking state — meta swaps to `▸ CLAUDE`, tabs desaturate,
      // active dot pulses faster. AI webview's own init script paints its
      // tactical overlay during the network load.
      if (linkTarget) linkTarget.textContent = SERVICE_LABEL[service] ?? service.toUpperCase();
      document.body.classList.add("linking");
      clearTimeout(linkingTimer);
      linkingTimer = setTimeout(
        () => document.body.classList.remove("linking"),
        900,
      );

      try {
        if (service === "recall") {
          await invoke("set_recall_visible", { on: true });
        } else {
          await invoke("set_recall_visible", { on: false });
          await invoke("switch_service", { service });
        }
      } catch (err) {
        console.error("tab switch failed", err);
        document.body.classList.remove("linking");
      }
    });
  });

  // ── Listen Mode ────────────────────────────────────────────
  const LANGS = ["multi", "es", "en"];
  const listenBtn = document.getElementById("listenToggle");
  const langBtn = document.getElementById("langCycle");
  const langLabel = langBtn?.querySelector(".chip__label");

  let listenActive = false;
  let listenLang = "multi";

  async function applyListenState({ active, language }) {
    const next = !!active;
    const changed = next !== listenActive;
    listenActive = next;
    if (typeof language === "string") listenLang = language;
    if (listenBtn) listenBtn.setAttribute("aria-pressed", String(listenActive));
    if (langLabel) langLabel.textContent = listenLang.toUpperCase();
    // Only toggle the teleprompter webview + window resize when active
    // actually flips. Language-change restarts now arrive as silent
    // active:true pings — they should be no-ops for the UI shell.
    if (changed) {
      try {
        await invoke("toggle_teleprompter", { on: listenActive });
      } catch (err) {
        console.error("toggle_teleprompter failed", err);
      }
      // CAT (concat/append) ON by default whenever LSTN turns on, so captured
      // questions accumulate into one prompt instead of replacing the input.
      // Emits inject-mode-changed → the CAT chip reflects it automatically.
      if (listenActive) {
        invoke("set_inject_mode", { append: true }).catch((err) =>
          console.error("set_inject_mode (auto-on) failed", err),
        );
      }
    }
  }

  try {
    const initial = await invoke("get_listen_state");
    await applyListenState(initial);
  } catch (err) {
    console.error("get_listen_state failed", err);
  }

  listenBtn?.addEventListener("click", async () => {
    try {
      if (listenActive) {
        await invoke("stop_listen");
      } else {
        await invoke("start_listen", { language: listenLang });
      }
    } catch (err) {
      console.error("listen toggle failed", err);
    }
  });

  // Label crossfade — fade out + blur, swap textContent at the midpoint,
  // fade back in. CSS handles the opacity/filter via the .is-swapping
  // class on the chip; we drive the timing here. 160ms each side mirrors
  // the CSS transition. Without this the text snaps from MULTI to ES,
  // which reads as a typo rather than a state change.
  langBtn?.addEventListener("click", async () => {
    const idx = LANGS.indexOf(listenLang);
    listenLang = LANGS[(idx + 1) % LANGS.length];
    try {
      await invoke("set_listen_language", { language: listenLang });
    } catch (err) {
      console.error("set_listen_language failed", err);
    }
    if (!langLabel) return;
    langBtn.classList.add("is-swapping");
    setTimeout(() => {
      langLabel.textContent = listenLang.toUpperCase();
      langBtn.classList.remove("is-swapping");
    }, 160);
  });

  listen("listen:state", (event) => {
    applyListenState(event.payload || {});
  }).catch((err) => console.error("listen:state subscribe failed", err));

  // ── Inject mode (CAT chip) ─────────────────────────────────
  // Binary: aria-pressed="true" → append, "false" → replace. The chip
  // mirrors Rust-side state via `inject-mode-changed` events so a
  // shortcut press and a click stay in sync.
  const catBtn = document.getElementById("catToggle");

  function applyInjectMode(append) {
    if (!catBtn) return;
    catBtn.setAttribute("aria-pressed", String(!!append));
  }

  try {
    const initial = await invoke("get_inject_mode");
    applyInjectMode(initial);
  } catch (err) {
    console.error("get_inject_mode failed", err);
  }

  catBtn?.addEventListener("click", () => {
    invoke("set_inject_mode", { append: null }).catch((err) =>
      console.error("set_inject_mode failed", err),
    );
  });

  listen("inject-mode-changed", (event) => {
    applyInjectMode(event.payload === true);
  }).catch((err) => console.error("inject-mode-changed subscribe failed", err));

  // ── SEND action chip ──────────────────────────────────────
  const sendBtn = document.getElementById("sendBtn");
  function fireSend() {
    if (sendBtn) {
      // Brief flash so the click is felt — sendBtn is an action button,
      // not a toggle, so we use a transient `is-firing` class instead of
      // aria-pressed. CSS strips it on animationend.
      sendBtn.classList.remove("is-firing");
      void sendBtn.offsetWidth;
      sendBtn.classList.add("is-firing");
    }
    invoke("submit_ai_input").catch((err) =>
      console.error("submit_ai_input failed", err),
    );
  }
  sendBtn?.addEventListener("click", fireSend);

  // ── Global shortcut event relays ────────────────────────────
  // Rust registers ⌃⌥⌘ bindings and re-emits a typed event per action.
  // We translate each event into the existing user-facing handler (button
  // click for chip toggles, tab.click() for tab switching) so the visual
  // feedback is identical whether the user clicked or pressed the key.

  listen("shortcut:tab", (e) => {
    const idx = e.payload?.index;
    const tab = document.querySelector(`.tab:nth-of-type(${idx})`);
    tab?.click();
  }).catch((err) => console.error("shortcut:tab subscribe failed", err));

  // Listen + language shortcuts no-op when there's no Deepgram key —
  // we don't want a global hotkey silently kicking off a sidecar that
  // would just fail. CAT/SEND/clear/focus/tab shortcuts stay active
  // (those don't depend on Deepgram).
  listen("shortcut:listen-toggle", () => {
    if (document.body.classList.contains("no-key")) return;
    listenBtn?.click();
  }).catch((err) => console.error("shortcut:listen-toggle subscribe failed", err));

  listen("shortcut:language-cycle", () => {
    if (document.body.classList.contains("no-key")) return;
    langBtn?.click();
  }).catch((err) => console.error("shortcut:language-cycle subscribe failed", err));

  listen("shortcut:focus-input", () => {
    invoke("focus_ai_input").catch((err) =>
      console.error("focus_ai_input failed", err),
    );
  }).catch((err) => console.error("shortcut:focus-input subscribe failed", err));

  listen("shortcut:inject-mode", () => {
    catBtn?.click();
  }).catch((err) => console.error("shortcut:inject-mode subscribe failed", err));

  listen("shortcut:clear-input", () => {
    invoke("clear_ai_input").catch((err) =>
      console.error("clear_ai_input failed", err),
    );
  }).catch((err) => console.error("shortcut:clear-input subscribe failed", err));

  listen("shortcut:submit-input", fireSend).catch((err) =>
    console.error("shortcut:submit-input subscribe failed", err),
  );

  // ── Opacity hotkeys ───────────────────────────────────────────
  // Hyper+- decreases, Hyper+= increases, by OPACITY_STEP, clamped to
  // [OPACITY_MIN, OPACITY_MAX]. localStorage is the source of truth so a
  // refresh and the Settings window slider stay in sync.
  const OPACITY_STORAGE_KEY = "devops:opacity";
  const OPACITY_MIN = 30;
  const OPACITY_MAX = 100;
  const OPACITY_STEP = 10;

  function bumpOpacity(delta) {
    const raw = localStorage.getItem(OPACITY_STORAGE_KEY);
    const cur = raw ? parseInt(raw, 10) : OPACITY_MAX;
    const next = Math.max(
      OPACITY_MIN,
      Math.min(OPACITY_MAX, (Number.isFinite(cur) ? cur : OPACITY_MAX) + delta),
    );
    localStorage.setItem(OPACITY_STORAGE_KEY, String(next));
    invoke("set_app_opacity", { opacity: next / 100 }).catch((err) =>
      console.error("set_app_opacity (hotkey) failed", err),
    );
  }

  listen("shortcut:opacity-down", () => bumpOpacity(-OPACITY_STEP)).catch(
    (err) => console.error("shortcut:opacity-down subscribe failed", err),
  );
  listen("shortcut:opacity-up", () => bumpOpacity(+OPACITY_STEP)).catch(
    (err) => console.error("shortcut:opacity-up subscribe failed", err),
  );
});
