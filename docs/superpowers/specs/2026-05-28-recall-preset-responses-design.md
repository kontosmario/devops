# RECALL — Preset Q&A matching tab — Design

**Date:** 2026-05-28
**Status:** Approved (design), pending implementation plan
**App:** DevOps Spike overlay (`~/apps/devops-spike`)

## Problem

During a live call/interview the overlay already transcribes the other party
(LSTN, Deepgram pipeline). The user wants to pre-load a document of questions
and answers, and have the app surface the matching answer automatically when
the speaker asks something that matches the bank — so the user can read/speak
the prepared answer without searching.

## Goal

A new local tab, **RECALL**, alongside the AI-search tabs (CLAUDE / GEMINI /
GPT). It loads a Markdown Q&A document, matches the speaker's live transcript
against it offline, and auto-surfaces the best-matching question + answer (plus
ranked alternatives). It must be invisible to screen-share like the rest of the
overlay.

## Non-goals (YAGNI)

- No semantic/embedding matching, no remote API (offline-only by design).
- No injecting RECALL answers into the AI chat (that's the teleprompter chip
  flow; RECALL answers are read-only + copy).
- No multi-bank management UI in v1 (a single active bank; switchable later if
  needed). Persistence is `localStorage`.
- No editing of the bank inside the app beyond paste-to-replace.

## Input document format

GitHub-flavored Markdown. Structure observed in the reference doc (139 items):

- `# Title` — document title (ignored for matching).
- `## N. Topic` — topic section (e.g. `## 1. Hooks fundamentales`).
- `### Level` — level subsection (`Básico` / `Intermedio` / `Senior`).
- `**N. ¿Question?**` — a numbered, bold question line.
- One or more answer paragraphs (Markdown), with optional fenced code blocks
  (```tsx … ```).
- `---` separators between items.
- Cross-references appear as free text, e.g. "Ver respuesta #53".

## Data model

Parsing produces an ordered list of `PresetItem`:

```
PresetItem {
  id: number            // the N from "**N. ..."
  topic: string         // current "## N. Topic" (text after the number)
  level: string         // current "### Level"
  question: string      // text inside the bold question line, ¿…? included
  answerText: string    // answer prose with code fences stripped to plain refs
  codeBlocks: string[]  // fenced code blocks, in order
  rawAnswerMd: string   // full answer markdown (for faithful render)
  keywords: string[]    // normalized tokens extracted from `question`
  crossRef?: number     // resolved id if the answer is "Ver respuesta #N"
}
```

### Parsing rules

1. Walk the document line by line.
2. On `## ` update current topic; on `### ` update current level.
3. A new item starts at a line matching `**<number>. …**` (bold, leading
   number, the whole question is the bold span). The item body runs until the
   next `---`, the next item header, or the next `##`/`###`.
4. Within the body, fenced ```` ``` ```` blocks become `codeBlocks` entries;
   the rest is `answerText` / `rawAnswerMd`.
5. If `answerText` matches `Ver respuesta #(\d+)` (case-insensitive), set
   `crossRef` to that id. The UI shows the linked item's answer inline.
6. Keyword extraction from `question`:
   - lowercase, strip diacritics, strip punctuation and the `¿`/`?` markers;
   - split on whitespace;
   - drop Spanish + generic stopwords (qué, cuál, cómo, cuándo, dónde, es, en,
     un, una, de, la, el, y, o, para, con, etc.);
   - tokens that appeared inside backticks in the original question (e.g.
     `useState`) are kept verbatim and flagged as high-value (code tokens).

Parsing is tolerant: malformed items are skipped without aborting the whole
parse; a parse summary (items found, items skipped) is surfaced in the UI.

## Matching engine (local, weighted keyword overlap)

### Index (built once per loaded bank)

- For every token across all items, compute document frequency `df`.
- Token weight = inverse document frequency: `idf(t) = ln(N / df(t))`, where
  `N` = item count. Rare/distinctive tokens (API names) outweigh common ones.
- Code tokens (from backticks) get a fixed multiplier boost (e.g. ×1.8).

### Query → scores

On each **committed** LSTN sentence (the `question` and `block` events emitted
by the sidecar — not interims), and over a short rolling window (current
sentence + the previous one, to catch a question split across two sentences):

1. Normalize + tokenize the query the same way as keywords.
2. For each item, `score = Σ idf(t)·boost(t)` over tokens shared between query
   and the item's keywords, normalized by the query's total possible weight
   (so longer queries don't inflate scores).
3. Rank items by score.

### Surfacing rules

- If the top score ≥ `MATCH_THRESHOLD` (tunable constant, start ~0.35 of the
  normalized scale), the top item becomes the **current match** (auto-surfaced
  at the top, auto-scroll + highlight).
- Items scoring ≥ `ALT_FLOOR` (lower, e.g. ~0.2) and not the top become up to
  3 **alternatives** (ranked), each clickable to promote to current match.
- A newly arrived sentence that produces a higher top score replaces the
  current match. Matching only reacts to committed sentences, so it doesn't
  thrash on interim refinements.
- Optional light tiebreak: when two items are within a small score epsilon,
  prefer the higher trigram string similarity to the query.

### Runtime conditions

Matching runs whenever a bank is loaded AND LSTN is active. With no bank
loaded, the tab shows the load/paste UI. With LSTN off, the tab shows the bank
browser (all items) but no live matching.

## UI (RECALL tab)

Tactical/brutalist register consistent with the rest of the overlay (JetBrains
Mono, no border-radius, palette `#0A0A0A` / `#121212` / `#EAEAEA` / `#E61919`
red accent / `#4AF626` green only for the live indicator).

Tab bar: the three AI tabs grouped under an `AI SEARCH` label; a `PRESET` group
holds `04 RECALL`, visually separated by a `‖` divider.

RECALL content, top to bottom:

1. **Header strip:** loaded bank name + item count; LSTN status dot
   (green = listening); `[ CARGAR .MD ]` and `[ PEGAR ]` actions.
2. **MATCH ACTUAL:** score, `topic · level`, the question (red accent), the
   answer prose, and rendered code block(s). A copy-to-clipboard action. If the
   item is a cross-ref, the linked answer renders inline.
3. **ALTERNATIVAS:** up to 3 ranked rows (`· score  question  (#id)`),
   clickable to promote.
4. When no live match yet (LSTN on, nothing matched): show the full bank as a
   scrollable browser grouped by topic/level, so the user can navigate manually.

Empty/edge states: no bank loaded → load/paste prompt; bank loaded + LSTN off →
bank browser; parse errors → inline summary with skipped-item count.

## Architecture / integration

- **New local view:** `src/recall.html`, `src/recall.js`, `src/recall.css`,
  following the existing teleprompter pattern. All parsing, matching, and
  rendering live in `recall.js` (plain JS; 139 items is trivial in-memory).
- **Tab wiring:** add a 4th tab in `src/index.html` with `data-service="recall"`
  under the PRESET group. `switch_service` (Rust, `src-tauri/src/...`) maps the
  `recall` service to the bundled local asset URL for `recall.html` instead of a
  remote site. The existing tab switch / persisted-active-tab logic
  (`get_initial_service`, `SERVICE_LABEL`) is extended to include `recall`.
- **LSTN events:** `recall.js` subscribes to the same `listen:event` Tauri
  event the teleprompter uses, reading `question` and `block` payloads.
- **File loading:** a `[ CARGAR .MD ]` action invokes the Tauri dialog plugin to
  pick a `.md`, reads its contents, and feeds the parser. `[ PEGAR ]` opens a
  textarea to paste Markdown directly.
- **Persistence:** the raw Markdown is stored in the RECALL webview's
  `localStorage` (key e.g. `devops:recall:bank-md`) and re-parsed on load, so the
  bank survives app restarts.

## Anti-leak (invisible to screen share)

Same guarantees as the rest of the overlay:

- The window already has `setContentProtection(true)` app-wide; the RECALL
  webview inherits it.
- `recall.css` bakes in `* { cursor: default !important }` (no hand/pointer/
  I-beam) and suppresses focus rings, text-selection highlights, and hover
  transitions that could betray cursor activity.
- No scrollbar styling that differs from the existing chrome conventions.
- When adding any future interaction, audit for the same secondary leaks per
  the project's anti-leak principle.

## Testing

- **Parser unit tests:** feed the reference 139-item doc; assert item count,
  correct topic/level assignment, code-block extraction, cross-ref resolution,
  and keyword extraction (e.g. `useState`/`useReducer` present, stopwords
  absent). Include malformed-item tolerance cases.
- **Matcher unit tests:** given the parsed bank, assert that representative
  spoken queries map to the expected top item and that distinctive technical
  tokens dominate (e.g. "diferencia entre useState y useReducer" → item #1;
  "race condition en useEffect con fetch" → #17). Assert threshold behavior
  (below-threshold query yields no current match) and alternatives ordering.
- **Manual UI test:** load the bank, run LSTN against an audio source asking
  bank questions, confirm auto-surface + alternatives + copy, and confirm the
  tab is excluded from screen capture.

## Open/tunable parameters

- `MATCH_THRESHOLD`, `ALT_FLOOR`, code-token boost, rolling-window size — all
  constants in `recall.js`, tuned against the reference doc during manual
  testing.
