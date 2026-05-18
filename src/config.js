const { invoke } = window.__TAURI__.core;

// Native context menus are system-owned NSMenu — not covered by NSWindowSharingNone.
document.addEventListener("contextmenu", (e) => e.preventDefault(), true);

const $ = (id) => document.getElementById(id);

const keyInput = $("keyInput");
const showBtn = $("showBtn");
const showLabel = $("showLabel");
const saveBtn = $("saveBtn");
const clearBtn = $("clearBtn");
const cancelBtn = $("cancelBtn");
const status = $("status");
const statusText = $("statusText");
const hint = $("hint");
const statePanel = $("statePanel");
const stateTagLabel = $("stateTagLabel");
const stateMasked = $("stateMasked");
const stateMsg = $("stateMsg");
const saveLabel = $("saveLabel");
const fieldLabel = $("fieldLabel");

function setStatus(state, text) {
  status.classList.remove("is-ok", "is-warn", "is-env");
  if (state) status.classList.add(state);
  statusText.textContent = text;
}

function setHint(state, text) {
  hint.classList.remove("is-error", "is-ok");
  if (state) hint.classList.add(state);
  hint.textContent = text;
}

function applyState(s) {
  if (!s) {
    statePanel.dataset.state = "unset";
    stateTagLabel.textContent = "ERROR";
    stateMasked.textContent = "";
    stateMsg.textContent = "COULD NOT READ KEY STATUS.";
    fieldLabel.textContent = "KEY";
    saveLabel.textContent = "SAVE";
    clearBtn.disabled = true;
    return;
  }
  if (s.source === "stored") {
    statePanel.dataset.state = "stored";
    stateTagLabel.textContent = "ACTIVE";
    stateMasked.textContent = s.masked || "";
    stateMsg.textContent =
      "Key is saved on this device. Paste a new one below to replace.";
    fieldLabel.textContent = "REPLACE KEY";
    saveLabel.textContent = "REPLACE";
    clearBtn.disabled = false;
  } else if (s.source === "env") {
    statePanel.dataset.state = "env";
    stateTagLabel.textContent = "ENV FALLBACK";
    stateMasked.textContent = s.masked || "";
    stateMsg.textContent =
      "Using DEEPGRAM_API_KEY from environment. Save below to override on this device.";
    fieldLabel.textContent = "OVERRIDE KEY";
    saveLabel.textContent = "SAVE";
    clearBtn.disabled = true; // nothing to clear: stored slot is empty
  } else {
    statePanel.dataset.state = "unset";
    stateTagLabel.textContent = "NOT SET";
    stateMasked.textContent = "";
    stateMsg.textContent =
      "No key configured. Transcription is disabled until a key is saved.";
    fieldLabel.textContent = "KEY";
    saveLabel.textContent = "SAVE";
    clearBtn.disabled = true;
  }
  keyInput.placeholder = s.configured
    ? "Paste a new key to override · or leave blank to keep current"
    : "Paste your 40-char Deepgram key";
}

async function refreshStatus() {
  try {
    const s = await invoke("get_api_key_status");
    if (s.source === "stored") {
      setStatus("is-ok", `OK · ${s.masked}`);
    } else if (s.source === "env") {
      setStatus("is-env", `ENV · ${s.masked}`);
    } else {
      setStatus("is-warn", "NOT SET");
    }
    applyState(s);
    return s;
  } catch (err) {
    setStatus("is-warn", "ERROR");
    applyState(null);
    console.error("get_api_key_status failed", err);
    return null;
  }
}

showBtn.addEventListener("click", () => {
  const next = keyInput.type === "password" ? "text" : "password";
  keyInput.type = next;
  const pressed = next === "text";
  showBtn.setAttribute("aria-pressed", String(pressed));
  showLabel.textContent = pressed ? "HIDE" : "SHOW";
});

keyInput.addEventListener("input", () => {
  // Clear any prior error/ok hint as the user types.
  if (hint.textContent) setHint(null, "");
});

cancelBtn.addEventListener("click", () => {
  invoke("close_api_key_config").catch(console.error);
});

clearBtn.addEventListener("click", async () => {
  try {
    await invoke("clear_api_key");
    keyInput.value = "";
    setHint("is-ok", "Cleared · falling back to env / not set");
    await refreshStatus();
  } catch (err) {
    setHint("is-error", String(err));
  }
});

saveBtn.addEventListener("click", async () => {
  const key = keyInput.value.trim();
  if (!key) {
    setHint("is-error", "Key is empty");
    keyInput.focus();
    return;
  }
  saveBtn.disabled = true;
  setHint(null, "Saving…");
  try {
    await invoke("set_api_key", { key });
    setHint("is-ok", "Saved · sidecar will reload");
    keyInput.value = "";
    await refreshStatus();
    // Close shortly after so the user sees the confirmation.
    setTimeout(() => {
      invoke("close_api_key_config").catch(console.error);
    }, 700);
  } catch (err) {
    setHint("is-error", String(err));
  } finally {
    saveBtn.disabled = false;
  }
});

// Enter submits, Esc cancels.
keyInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    e.preventDefault();
    saveBtn.click();
  } else if (e.key === "Escape") {
    e.preventDefault();
    cancelBtn.click();
  }
});

// The Rust side spawns the config window hidden and oversized; we measure
// content here once the DOM is laid out and ask Rust to snap-fit the window
// to it. Two rAFs to make sure fonts + state-panel transitions have settled
// before reading scrollHeight (otherwise we measure pre-layout heights).
function fitWindowToContent() {
  requestAnimationFrame(() =>
    requestAnimationFrame(() => {
      // Sum each section independently — `body { overflow: hidden }` plus the
      // flex column would otherwise clip documentElement.scrollHeight to the
      // current window height instead of the natural content height.
      const head = document.querySelector(".cfg__head");
      const body = document.querySelector(".cfg__body");
      if (!head || !body) return;
      const bodyStyle = getComputedStyle(body);
      const padY =
        parseFloat(bodyStyle.paddingTop) + parseFloat(bodyStyle.paddingBottom);
      let contentH = 0;
      const gap = parseFloat(bodyStyle.rowGap || bodyStyle.gap || "0") || 0;
      const children = Array.from(body.children).filter(
        (el) => getComputedStyle(el).display !== "none"
      );
      children.forEach((el, i) => {
        contentH += el.getBoundingClientRect().height;
        if (i < children.length - 1) contentH += gap;
      });
      const total = Math.ceil(head.offsetHeight + padY + contentH);
      invoke("resize_api_key_config", { height: total }).catch(console.error);
    })
  );
}

window.addEventListener("DOMContentLoaded", async () => {
  await refreshStatus();
  fitWindowToContent();
  keyInput.focus();
});
