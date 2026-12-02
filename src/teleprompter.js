const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

// Native context menus are system-owned NSMenu — not covered by NSWindowSharingNone.
document.addEventListener("contextmenu", (e) => e.preventDefault(), true);

const listEl = document.getElementById("list");
const countEl = document.getElementById("count");
const clearBtn = document.getElementById("clearBtn");
const liveEl = document.getElementById("live");

const MAX_KEPT = 100;
const seenTexts = new Set();
let count = 0;

// Build a single <li> for a question. Returned with class `.is-entering`
// so CSS runs the `cs-question-in` keyframe once on mount. The class is
// stripped after the animation so a later first-child swap (when a newer
// item is prepended) doesn't accidentally re-fire it.
//
// `kind` distinguishes the heuristic-detected `question` (red, prominent)
// from a full-utterance `block` (dim, gray) — recall safety net for when
// the question detector misses something the user still wants to inject.
// Distinct, consistent color per speaker so a dummy user can tell at a glance
// who said what. Indexed by speaker number, wraps if there are more speakers.
const SPEAKER_COLORS = ["#ff6b6b", "#4dabf7", "#51cf66", "#ffd43b", "#cc5de8"];
function speakerColor(n) {
  return SPEAKER_COLORS[((n % SPEAKER_COLORS.length) + SPEAKER_COLORS.length) % SPEAKER_COLORS.length];
}

// Dummy-friendly relative time. Updated in place by `refreshTimes()`.
function relativeTime(ts) {
  const s = Math.max(0, Math.round((Date.now() - ts) / 1000));
  if (s < 5) return "ahora";
  if (s < 60) return `hace ${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `hace ${m}m`;
  const h = Math.floor(m / 60);
  return `hace ${h}h`;
}

function buildItem(q) {
  const li = document.createElement("li");
  li.dataset.id = q.id;
  li.dataset.ts = String(q.ts || Date.now());
  // Speaker tag — used by addQuestion() to group consecutive same-speaker
  // chips and mark the boundary where the turn changes.
  li.dataset.speaker = String(q.speaker ?? 0);
  li.classList.add("is-entering");
  if (q.kind === "block") li.classList.add("is-block");

  const meta = document.createElement("div");
  meta.className = "meta";

  // Colored speaker dot + friendly "Hablante N" label.
  const dot = document.createElement("span");
  dot.className = "spk-dot";
  dot.style.background = speakerColor(q.speaker);
  const spk = document.createElement("span");
  spk.className = "spk-name";
  spk.textContent = `Hablante ${(q.speaker ?? 0) + 1}`;
  // Tint the name with the speaker's colour so "who" is readable at a glance,
  // not just the dot. Blocks stay muted (handled in CSS) so questions lead.
  if (q.kind !== "block") spk.style.color = speakerColor(q.speaker ?? 0);
  const sep = document.createElement("span");
  sep.className = "sep";
  sep.textContent = "·";
  // Relative time — the chronology cue. `.time` class lets refreshTimes()
  // find and update it as the message ages.
  const time = document.createElement("span");
  time.className = "time";
  time.textContent = relativeTime(Number(li.dataset.ts));
  meta.append(dot, spk, sep, time);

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

// Scroll/auto-follow state. `pinnedToTop` is true while the user is at (or
// near) the top, where newest messages live. When they scroll down to read
// older items we STOP yanking them back to top on every new message — instead
// we count the new arrivals and surface a "↑ N nuevos" button so they return
// on their own terms. (ux: state-preservation, no nested-scroll hijack.)
const TOP_THRESHOLD = 12; // px slack so "almost top" still counts as pinned
let pinnedToTop = true;
let newSinceScroll = 0;

const toTopEl = document.getElementById("toTop");
const toTopLabelEl = document.getElementById("toTopLabel");
const prefersReducedMotion = window.matchMedia(
  "(prefers-reduced-motion: reduce)",
).matches;

function updateToTopButton() {
  if (!toTopEl) return;
  if (pinnedToTop || newSinceScroll === 0) {
    if (!toTopEl.hidden) {
      toTopEl.hidden = true;
      toTopEl.classList.remove("is-in");
    }
    return;
  }
  if (toTopLabelEl) {
    toTopLabelEl.textContent =
      newSinceScroll === 1 ? "1 nuevo" : `${newSinceScroll} nuevos`;
  }
  if (toTopEl.hidden) {
    toTopEl.hidden = false;
    // Restart the entrance animation cleanly.
    toTopEl.classList.remove("is-in");
    void toTopEl.offsetWidth;
    toTopEl.classList.add("is-in");
  }
}

function goToTop() {
  newSinceScroll = 0;
  pinnedToTop = true;
  updateToTopButton();
  listEl.scrollTo({ top: 0, behavior: prefersReducedMotion ? "auto" : "smooth" });
}

// Track whether the user is pinned to top. Throttle with rAF — scroll fires
// at high frequency (ux: debounce-throttle).
let scrollRaf = 0;
listEl.addEventListener("scroll", () => {
  if (scrollRaf) return;
  scrollRaf = requestAnimationFrame(() => {
    scrollRaf = 0;
    const atTop = listEl.scrollTop <= TOP_THRESHOLD;
    if (atTop && !pinnedToTop) {
      pinnedToTop = true;
      newSinceScroll = 0;
    } else if (!atTop && pinnedToTop) {
      pinnedToTop = false;
    }
    updateToTopButton();
  });
});

toTopEl?.addEventListener("click", goToTop);

function addQuestion(q) {
  count += 1;
  countEl.textContent = String(count);

  const li = buildItem(q);
  // Speaker grouping: compare against the current newest chip (which becomes
  // the one directly BELOW this one). Same speaker → continuation (chips hug,
  // repeated header dimmed); different → turn change (gap + full header). The
  // boundary is owned by the upper chip's bottom edge, so we only ever tag the
  // chip being inserted — no re-render of existing rows.
  const below = listEl.firstElementChild;
  if (below && below.dataset.speaker !== undefined) {
    if (below.dataset.speaker === String(q.speaker ?? 0)) {
      li.classList.add("speaker-cont");
    } else {
      li.classList.add("speaker-change");
    }
  }
  // Insert at the top so the newest is always at index 0. We never
  // re-render existing items — that's what made the previous version
  // re-fire entrance animations on stale rows.
  listEl.prepend(li);

  // Evict the oldest if we're over the cap. Keep DOM lean.
  while (listEl.children.length > MAX_KEPT) {
    listEl.lastElementChild?.remove();
  }

  if (pinnedToTop) {
    // User is at the top — keep them following the newest message.
    requestAnimationFrame(() => {
      listEl.scrollTop = 0;
    });
  } else {
    // User scrolled away to read something — DON'T hijack their position.
    // Count the arrival and let the button invite them back.
    newSinceScroll += 1;
    updateToTopButton();
  }
}

clearBtn.addEventListener("click", () => {
  invoke("clear_ai_input").catch((err) =>
    console.error("clear_ai_input failed", err),
  );
});

// Live line — the in-progress utterance, updated in place (not appended).
// Empty text means the utterance finalized: hide the line; its sentences
// arrive separately as committed question/block chips.
// The live caption box has a FIXED height (reserved in CSS), so it never
// resizes the list below — whether it shows the idle cue, one word, or an
// overflowing utterance. Empty text → idle ready-state (box stays reserved).
function setLive(text, speaker) {
  if (!liveEl) return;
  const t = (text || "").trim();
  liveEl.textContent = "";
  if (t.length === 0) {
    const idle = document.createElement("div");
    idle.className = "live-idle";
    idle.textContent = "escuchando…";
    liveEl.append(idle);
    return;
  }
  const live = document.createElement("span");
  live.className = "live-dot";
  const dot = document.createElement("span");
  dot.className = "spk-dot";
  dot.style.background = speakerColor(speaker ?? 0);
  const who = document.createElement("span");
  who.className = "spk-name";
  who.textContent = `Hablante ${(speaker ?? 0) + 1} · hablando…`;
  const body = document.createElement("div");
  body.className = "live-text";
  body.textContent = t;
  const head = document.createElement("div");
  head.className = "live-head";
  head.append(live, dot, who);
  liveEl.append(head, body);
}

listen("listen:event", (event) => {
  const ev = event.payload;
  if (!ev) return;
  if (ev.type === "live") {
    setLive(ev.text, ev.speaker);
    return;
  }
  if (ev.type !== "question" && ev.type !== "block") return;
  if (typeof ev.text !== "string" || ev.text.length === 0) return;
  // Dedupe across event types: if a question text matches a block (or vice
  // versa), surface only the first instance. Keeps the rail tidy when an
  // utterance is fully interrogative (both events would fire with same text).
  const dedupKey = ev.text.trim().toLowerCase();
  if (seenTexts.has(dedupKey)) return;
  seenTexts.add(dedupKey);
  addQuestion({
    id: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
    kind: ev.type,                            // "question" | "block"
    speaker: ev.speaker ?? 0,
    count: ev.count ?? count + 1,
    ts: Date.now(),
    text: ev.text,
  });
}).catch((err) => console.error("listen:event subscribe failed", err));

// Keep the relative-time labels honest. Every chip carries its creation
// timestamp in data-ts; this re-renders the visible "ahora / hace Ns" labels
// so the chronology stays readable without re-creating any DOM nodes.
function refreshTimes() {
  const now = Date.now();
  for (const li of listEl.children) {
    const ts = Number(li.dataset.ts);
    if (!ts) continue;
    const timeEl = li.querySelector(".time");
    if (timeEl) timeEl.textContent = relativeTime(ts);
    // Age fade: older messages dim slightly so the eye is drawn to the newest.
    const ageMin = (now - ts) / 60000;
    li.style.opacity = ageMin > 5 ? "0.55" : ageMin > 1 ? "0.78" : "1";
  }
}
setInterval(refreshTimes, 5000);

// Reset dedup set when Listen Mode toggles off so repeated runs can
// re-emit the same questions without being silenced.
listen("listen:state", (event) => {
  if (event.payload && event.payload.active === false) {
    seenTexts.clear();
    setFocused(null);
    setLive("");
    pinnedToTop = true;
    newSinceScroll = 0;
    updateToTopButton();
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

// Initialize the live caption to its reserved idle state so the fixed-height
// box is present from first paint (no shift when the first utterance lands).
setLive("");
