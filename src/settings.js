const { invoke } = window.__TAURI__.core;

// Native context menus are system-owned — not covered by NSWindowSharingNone.
document.addEventListener("contextmenu", (e) => e.preventDefault(), true);

const OPACITY_STORAGE_KEY = "devops:opacity";
const DEFAULT_OPACITY = 100;
const MIN_OPACITY = 30;
const MAX_OPACITY = 100;

const slider = document.getElementById("opacitySlider");
const valueLabel = document.getElementById("opacityValue");
const resetBtn = document.getElementById("resetBtn");
const closeBtn = document.getElementById("closeBtn");

function clamp(pct) {
  if (!Number.isFinite(pct)) return DEFAULT_OPACITY;
  return Math.max(MIN_OPACITY, Math.min(MAX_OPACITY, pct));
}

function loadStored() {
  const raw = localStorage.getItem(OPACITY_STORAGE_KEY);
  const parsed = raw ? parseInt(raw, 10) : DEFAULT_OPACITY;
  return clamp(parsed);
}

function applyOpacity(pct, persist) {
  const clamped = clamp(pct);
  slider.value = String(clamped);
  valueLabel.textContent = `${clamped}%`;
  invoke("set_app_opacity", { opacity: clamped / 100 }).catch((err) =>
    console.error("set_app_opacity failed", err),
  );
  if (persist) localStorage.setItem(OPACITY_STORAGE_KEY, String(clamped));
}

slider.addEventListener("input", (e) => {
  applyOpacity(parseInt(e.target.value, 10), true);
});

resetBtn.addEventListener("click", () => {
  applyOpacity(DEFAULT_OPACITY, true);
});

closeBtn.addEventListener("click", () => {
  invoke("close_settings").catch(console.error);
});

// Press Esc to close — same affordance as the API key window.
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    invoke("close_settings").catch(console.error);
  }
});

function fitWindowToContent() {
  requestAnimationFrame(() =>
    requestAnimationFrame(() => {
      const head = document.querySelector(".cfg__head");
      const body = document.querySelector(".cfg__body");
      if (!head || !body) return;
      const bodyStyle = getComputedStyle(body);
      const padY =
        parseFloat(bodyStyle.paddingTop) + parseFloat(bodyStyle.paddingBottom);
      const gap = parseFloat(bodyStyle.rowGap || bodyStyle.gap || "0") || 0;
      const children = Array.from(body.children).filter(
        (el) => getComputedStyle(el).display !== "none",
      );
      let contentH = 0;
      children.forEach((el, i) => {
        contentH += el.getBoundingClientRect().height;
        if (i < children.length - 1) contentH += gap;
      });
      const total = Math.ceil(head.offsetHeight + padY + contentH);
      invoke("resize_settings", { height: total }).catch(console.error);
    }),
  );
}

window.addEventListener("DOMContentLoaded", () => {
  applyOpacity(loadStored(), false);
  fitWindowToContent();
});
