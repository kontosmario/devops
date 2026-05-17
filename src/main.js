const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const SERVICE_LABEL = {
  claude: "CLAUDE",
  gemini: "GEMINI",
  gpt: "GPT",
};

window.addEventListener("DOMContentLoaded", async () => {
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
  listen("stealth-changed", (event) => {
    document.body.classList.toggle("stealth-on", event.payload === true);
  }).catch((err) => console.error("stealth listener failed", err));

  // ── Anti-selection ─────────────────────────────────────────
  document.addEventListener("selectstart", (e) => e.preventDefault());
  document.addEventListener("dragstart", (e) => e.preventDefault());

  // ── Drag ───────────────────────────────────────────────────
  const chromeEl = document.querySelector(".chrome");
  chromeEl.addEventListener("mousedown", (e) => {
    if (e.button !== 0) return;
    if (e.target.closest("button")) return;
    e.preventDefault();
    window.getSelection()?.removeAllRanges();
    invoke("start_drag").catch((err) => console.error("start_drag failed", err));
  });

  // ── Tab switcher ───────────────────────────────────────────
  const tabs = document.querySelectorAll(".tab");
  const linkTarget = document.querySelector(".chrome__link-target");
  let linkingTimer = null;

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
        await invoke("switch_service", { service });
      } catch (err) {
        console.error("switch_service failed", err);
        document.body.classList.remove("linking");
      }
    });
  });
});
