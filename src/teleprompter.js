const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

// Native context menus are system-owned NSMenu — not covered by NSWindowSharingNone.
document.addEventListener("contextmenu", (e) => e.preventDefault(), true);

const listEl = document.getElementById("list");
const countEl = document.getElementById("count");
const clearBtn = document.getElementById("clearBtn");

const MAX_KEPT = 100;
const seenTexts = new Set();
let count = 0;

// Build a single <li> for a question. Returned with class `.is-entering`
// so CSS runs the `cs-question-in` keyframe once on mount. The class is
// stripped after the animation so a later first-child swap (when a newer
// item is prepended) doesn't accidentally re-fire it.
function buildItem(q) {
  const li = document.createElement("li");
  li.dataset.id = q.id;
  li.classList.add("is-entering");

  const meta = document.createElement("div");
  meta.className = "meta";

  const spk = document.createElement("span");
  spk.textContent = `S${q.speaker}`;
  const sep = document.createElement("span");
  sep.className = "sep";
  sep.textContent = "·";
  const cnt = document.createElement("span");
  cnt.textContent = `#${q.count}`;
  meta.append(spk, sep, cnt);

  const text = document.createElement("div");
  text.className = "text";
  text.textContent = q.text;

  li.append(meta, text);

  li.addEventListener("click", () => {
    // Functional press feedback — the click is "heard" before the
    // inject command even returns. Listener listens to animationend so
    // back-to-back clicks restart cleanly.
    li.classList.remove("is-flashing");
    // Force reflow so the class re-application restarts the animation.
    void li.offsetWidth;
    li.classList.add("is-flashing");
    invoke("inject_into_ai", { text: q.text }).catch((err) =>
      console.error("inject_into_ai failed", err),
    );
  });

  // Strip the entry class once the animation finishes — keeps the
  // first-child styles clean and prevents re-trigger on later mutation.
  li.addEventListener(
    "animationend",
    (e) => {
      if (e.animationName === "cs-question-in") {
        li.classList.remove("is-entering");
      }
    },
    { once: false },
  );

  return li;
}

function addQuestion(q) {
  count += 1;
  countEl.textContent = String(count);

  const li = buildItem(q);
  // Insert at the top so the newest is always at index 0. We never
  // re-render existing items — that's what made the previous version
  // re-fire entrance animations on stale rows.
  listEl.prepend(li);

  // Evict the oldest if we're over the cap. Keep DOM lean.
  while (listEl.children.length > MAX_KEPT) {
    listEl.lastElementChild?.remove();
  }

  // Snap the rail to the top so the new item is in view. requestAnimationFrame
  // lets the layout settle (the new node was just inserted) before scrolling.
  requestAnimationFrame(() => {
    listEl.scrollTop = 0;
  });
}

clearBtn.addEventListener("click", () => {
  invoke("clear_ai_input").catch((err) =>
    console.error("clear_ai_input failed", err),
  );
});

listen("listen:event", (event) => {
  const ev = event.payload;
  if (!ev || ev.type !== "question") return;
  if (typeof ev.text !== "string" || ev.text.length === 0) return;
  if (seenTexts.has(ev.text)) return;
  seenTexts.add(ev.text);
  addQuestion({
    id: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
    speaker: ev.speaker ?? 0,
    count: ev.count ?? count + 1,
    text: ev.text,
  });
}).catch((err) => console.error("listen:event subscribe failed", err));

// Reset dedup set when Listen Mode toggles off so repeated runs can
// re-emit the same questions without being silenced.
listen("listen:state", (event) => {
  if (event.payload && event.payload.active === false) {
    seenTexts.clear();
    setFocused(null);
  }
}).catch((err) => console.error("listen:state subscribe failed", err));

// ─── Keyboard focus model ──────────────────────────────────────
// One question at a time can carry the `.is-focused` class. ⌃⌥⌘↑/↓ walk
// the list (newest = top), ⌃⌥⌘↩ injects the focused one. A click also
// updates focus so mouse and keyboard stay in sync. The visual treatment
// for `.is-focused` lives in teleprompter.css.

function setFocused(li) {
  listEl.querySelectorAll("li.is-focused").forEach((el) => {
    if (el !== li) el.classList.remove("is-focused");
  });
  if (li) {
    li.classList.add("is-focused");
    // scrollIntoView with block:nearest avoids jolts when the focused
    // item is already visible; only scrolls when it would otherwise be
    // clipped at the edge.
    li.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }
}

function focusedItem() {
  return listEl.querySelector("li.is-focused");
}

function moveFocus(delta) {
  const items = Array.from(listEl.children);
  if (items.length === 0) return;
  const current = focusedItem();
  let idx = current ? items.indexOf(current) : -1;
  idx = idx === -1 ? 0 : Math.min(items.length - 1, Math.max(0, idx + delta));
  setFocused(items[idx]);
}

// Click → also marks focus so keyboard nav resumes from where you clicked.
listEl.addEventListener("click", (e) => {
  const li = e.target.closest("li");
  if (li) setFocused(li);
});

listen("shortcut:question-prev", () => moveFocus(-1)).catch((err) =>
  console.error("shortcut:question-prev subscribe failed", err),
);
listen("shortcut:question-next", () => moveFocus(1)).catch((err) =>
  console.error("shortcut:question-next subscribe failed", err),
);
listen("shortcut:question-inject", () => {
  const li = focusedItem() || listEl.firstElementChild;
  // Reuse the click handler — single source of truth for inject feedback.
  li?.click();
}).catch((err) =>
  console.error("shortcut:question-inject subscribe failed", err),
);
