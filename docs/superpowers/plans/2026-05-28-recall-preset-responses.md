# RECALL — Preset Q&A matching tab — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add a new local "RECALL" tab to the DevOps Spike overlay that loads a Markdown Q&A bank and auto-surfaces the best-matching answer from the live LSTN transcript using offline weighted-keyword matching.

**Architecture:** Pure-logic ES modules (`parser.js`, `matcher.js`) unit-tested with Node's built-in test runner. A local `recall` child webview (`recall.html` + `recall.js` + `recall.css`) follows the existing teleprompter webview pattern, subscribes to the global `listen:event`, runs the matcher in the background, and renders match + alternatives. A small Rust command shows/hides the recall webview over the `ai` webview area on tab switch.

**Tech Stack:** Vanilla JS (ES modules), Node `node:test` for unit tests, Tauri v2 (Rust child webviews), existing brutalist CSS conventions.

**Reference spec:** `docs/superpowers/specs/2026-05-28-recall-preset-responses-design.md`

---

## File Structure

- `src/recall/parser.js` — pure: `parsePresetDoc(md) -> { items, skipped }`. No DOM, no Tauri.
- `src/recall/matcher.js` — pure: `normalize`, `extractKeywords`, `buildIndex`, `matchQuery`. No DOM, no Tauri.
- `src/recall/parser.test.js` — Node tests for the parser.
- `src/recall/matcher.test.js` — Node tests for the matcher.
- `src/recall/__fixtures__/sample-bank.md` — small Markdown fixture exercising topic/level changes, code blocks, and a cross-ref.
- `src/recall.html` — RECALL view shell (loaded as a Tauri App webview).
- `src/recall.css` — tactical styling + anti-leak rules.
- `src/recall.js` — DOM glue: load/paste UI, localStorage persistence, `listen:event` subscription, render. Imports `recall/parser.js` and `recall/matcher.js`.
- `src/index.html` — add 4th tab (modify the `.tabs` nav).
- `src/main.js` — extend tab-switch wiring for `recall` (modify).
- `src-tauri/src/lib.rs` — add `set_recall_visible` command + register it; add recall to the invoke handler (modify).

> **Note on file loading:** No `tauri-plugin-dialog` is installed and none is needed. Because `recall.html` is a local webview, file loading uses a standard `<input type="file">` + `FileReader.readAsText`. Pasting uses a textarea. Both feed `parsePresetDoc`.

> **Note on active-tab persistence:** v1 does NOT persist RECALL as the restored active tab (the Rust `service_info` allowlist is unchanged, so `write_last_service` only ever stores claude/gemini/gpt). On restart the app boots to the last AI tab; the loaded bank itself persists via `localStorage`.

---

## Task 1: MD parser — items, topics, levels, code blocks, cross-refs

**Files:**
- Create: `src/recall/__fixtures__/sample-bank.md`
- Create: `src/recall/parser.js`
- Test: `src/recall/parser.test.js`

- [ ] **Step 1: Create the fixture**

Create `src/recall/__fixtures__/sample-bank.md` with this exact content:

````markdown
# React — Guía

## 1. Hooks fundamentales

### Básico

**1. ¿Cuál es la diferencia entre `useState` y `useReducer`?**

`useState` es para estado simple. `useReducer` es para estado complejo.

```tsx
const [count, setCount] = useState(0);
```

---

**2. ¿Qué pasa si llamás un Hook dentro de un `if`?**

Rompe las Rules of Hooks.

---

### Senior

**14. ¿Cuándo usarías `useReducer` sobre `useState` en un form complejo?**

Cuando los campos tienen interdependencias.

---

## 7. Async / Data fetching

### Senior

**84. ¿Cómo implementás optimistic updates con React Query?**

Ver respuesta #53.
````

- [ ] **Step 2: Write the failing test**

Create `src/recall/parser.test.js`:

```js
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { parsePresetDoc } from './parser.js';

const __dirname = dirname(fileURLToPath(import.meta.url));
const md = readFileSync(join(__dirname, '__fixtures__', 'sample-bank.md'), 'utf8');

test('parses every item', () => {
  const { items } = parsePresetDoc(md);
  assert.deepEqual(items.map((i) => i.id), [1, 2, 14, 84]);
});

test('assigns topic and level by position', () => {
  const { items } = parsePresetDoc(md);
  const byId = Object.fromEntries(items.map((i) => [i.id, i]));
  assert.equal(byId[1].topic, '1. Hooks fundamentales');
  assert.equal(byId[1].level, 'Básico');
  assert.equal(byId[14].level, 'Senior');
  assert.equal(byId[84].topic, '7. Async / Data fetching');
});

test('captures question text including ¿?', () => {
  const { items } = parsePresetDoc(md);
  const q1 = parsePresetDoc(md).items.find((i) => i.id === 1).question;
  assert.match(q1, /^¿Cuál es la diferencia entre/);
  assert.match(q1, /\?$/);
});

test('extracts fenced code blocks out of the answer prose', () => {
  const { items } = parsePresetDoc(md);
  const item1 = items.find((i) => i.id === 1);
  assert.equal(item1.codeBlocks.length, 1);
  assert.match(item1.codeBlocks[0], /useState\(0\)/);
  assert.doesNotMatch(item1.answerText, /```/);
});

test('resolves cross-references', () => {
  const { items } = parsePresetDoc(md);
  const item84 = items.find((i) => i.id === 84);
  assert.equal(item84.crossRef, 53);
});
```

- [ ] **Step 3: Run the test to verify it fails**

Run: `node --test src/recall/parser.test.js`
Expected: FAIL — `Cannot find module './parser.js'` / `parsePresetDoc is not a function`.

- [ ] **Step 4: Implement the parser**

Create `src/recall/parser.js`:

```js
// Pure Markdown parser for the preset Q&A bank. No DOM, no Tauri — importable
// by both the recall webview and node:test.

import { extractKeywords } from './matcher.js';

const RE_TOPIC = /^##\s+(?!#)(.+?)\s*$/;   // "## 1. Hooks..."
const RE_LEVEL = /^###\s+(.+?)\s*$/;        // "### Básico"
const RE_ITEM = /^\*\*(\d+)\.\s+(.+?)\*\*\s*$/; // "**1. ¿...?**"
const RE_SEP = /^---\s*$/;
const RE_CROSSREF = /ver\s+respuesta\s+#(\d+)/i;

export function parsePresetDoc(md) {
  const lines = (md || '').split(/\r?\n/);
  const items = [];
  let skipped = 0;

  let topic = '';
  let level = '';
  let current = null; // { id, topic, level, question, bodyLines: [] }

  const finish = () => {
    if (!current) return;
    const body = current.bodyLines.join('\n').trim();
    const codeBlocks = [];
    // Pull fenced blocks out; keep the rest as prose.
    const prose = body.replace(/```[\s\S]*?```/g, (block) => {
      codeBlocks.push(block.replace(/^```[^\n]*\n?/, '').replace(/```$/, '').trim());
      return '';
    }).replace(/\n{3,}/g, '\n\n').trim();

    const crossRefMatch = prose.match(RE_CROSSREF);
    const item = {
      id: current.id,
      topic: current.topic,
      level: current.level,
      question: current.question,
      answerText: prose,
      codeBlocks,
      rawAnswerMd: body,
      keywords: extractKeywords(current.question),
      crossRef: crossRefMatch ? Number(crossRefMatch[1]) : undefined,
    };
    items.push(item);
    current = null;
  };

  for (const line of lines) {
    const mTopic = line.match(RE_TOPIC);
    if (mTopic) { finish(); topic = mTopic[1].trim(); level = ''; continue; }

    const mLevel = line.match(RE_LEVEL);
    if (mLevel) { finish(); level = mLevel[1].trim(); continue; }

    const mItem = line.match(RE_ITEM);
    if (mItem) {
      finish();
      const id = Number(mItem[1]);
      const question = mItem[2].trim();
      if (!Number.isFinite(id) || question.length === 0) { skipped += 1; continue; }
      current = { id, topic, level, question, bodyLines: [] };
      continue;
    }

    if (RE_SEP.test(line)) { finish(); continue; }

    if (current) current.bodyLines.push(line);
  }
  finish();

  return { items, skipped };
}
```

> `parser.js` imports `extractKeywords` from `matcher.js`. Task 2 creates `matcher.js`. To run Task 1's test in isolation before Task 2 exists, temporarily stub by adding `export function extractKeywords() { return []; }` at the bottom of a throwaway `matcher.js`; Task 2 replaces it. (Or implement Task 2 first — order is flexible since they're co-dependent only via this one import.)

- [ ] **Step 5: Create a minimal matcher stub so the import resolves**

Create `src/recall/matcher.js` with a temporary stub (replaced fully in Task 2):

```js
export function extractKeywords() { return []; }
```

- [ ] **Step 6: Run the test to verify it passes**

Run: `node --test src/recall/parser.test.js`
Expected: PASS (5 tests).

- [ ] **Step 7: Commit**

```bash
git add src/recall/parser.js src/recall/parser.test.js src/recall/matcher.js src/recall/__fixtures__/sample-bank.md
git commit -m "feat(recall): markdown Q&A parser with topic/level/code/cross-ref"
```

---

## Task 2: Matcher — normalize, keywords, index, scoring

**Files:**
- Modify: `src/recall/matcher.js` (replace the stub)
- Test: `src/recall/matcher.test.js`

- [ ] **Step 1: Write the failing test**

Create `src/recall/matcher.test.js`:

```js
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { parsePresetDoc } from './parser.js';
import { normalize, extractKeywords, buildIndex, matchQuery } from './matcher.js';

const __dirname = dirname(fileURLToPath(import.meta.url));
const md = readFileSync(join(__dirname, '__fixtures__', 'sample-bank.md'), 'utf8');
const { items } = parsePresetDoc(md);
const index = buildIndex(items);

test('normalize strips accents, case, punctuation', () => {
  assert.equal(normalize('¿Cuál ES la Diferencia?'), 'cual es la diferencia');
});

test('extractKeywords keeps code tokens, drops stopwords', () => {
  const kws = extractKeywords('¿Cuál es la diferencia entre `useState` y `useReducer`?');
  assert.ok(kws.includes('usestate'));
  assert.ok(kws.includes('usereducer'));
  assert.ok(!kws.includes('es'));
  assert.ok(!kws.includes('la'));
});

test('matchQuery returns the obvious item as best', () => {
  const { best } = matchQuery('contame la diferencia entre useState y useReducer', index, items);
  assert.equal(best.item.id, 1);
});

test('distinctive token beats shared common words', () => {
  const { best } = matchQuery('cuándo usarías useReducer sobre useState en un form', index, items);
  assert.equal(best.item.id, 14);
});

test('below-threshold query yields no best match', () => {
  const { best } = matchQuery('hola buenos días cómo va todo', index, items);
  assert.equal(best, null);
});

test('alternatives are ranked and exclude the best', () => {
  const { best, alternatives } = matchQuery('useReducer useState diferencia estado', index, items);
  assert.ok(best);
  for (const alt of alternatives) assert.notEqual(alt.item.id, best.item.id);
  for (let i = 1; i < alternatives.length; i++) {
    assert.ok(alternatives[i - 1].score >= alternatives[i].score);
  }
});
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `node --test src/recall/matcher.test.js`
Expected: FAIL — `normalize`/`buildIndex`/`matchQuery` not exported.

- [ ] **Step 3: Implement the matcher**

Replace `src/recall/matcher.js` entirely:

```js
// Pure offline matcher: weighted keyword overlap (IDF) with a code-token boost.
// No DOM, no Tauri. Importable by the recall webview and node:test.

const STOPWORDS = new Set([
  'que', 'cual', 'cuales', 'como', 'cuando', 'donde', 'adonde', 'quien', 'quienes',
  'por', 'para', 'con', 'sin', 'sobre', 'entre', 'es', 'son', 'la', 'el', 'los',
  'las', 'un', 'una', 'unos', 'unas', 'de', 'del', 'al', 'y', 'o', 'u', 'en', 'a',
  'se', 'su', 'sus', 'lo', 'le', 'mi', 'tu', 'vos', 'usarias', 'usarian', 'hace',
  'haces', 'si', 'no', 'mas', 'pero', 'tan', 'tanto', 'me', 'te', 'nos', 'pasa',
  'sirve', 'sirven', 'tiene', 'tienen', 'hay', 'este', 'esta', 'eso', 'esa',
]);

const CODE_BOOST = 1.8;
const MATCH_THRESHOLD = 0.35; // normalized [0..1]
const ALT_FLOOR = 0.2;
const MAX_ALTERNATIVES = 3;

export function normalize(text) {
  return (text || '')
    .toLowerCase()
    .normalize('NFD')
    .replace(/[̀-ͯ]/g, '')   // strip diacritics
    .replace(/[^a-z0-9\s]/g, ' ')      // keep alphanumerics
    .replace(/\s+/g, ' ')
    .trim();
}

function tokenize(text) {
  return normalize(text).split(' ').filter((t) => t.length > 1 && !STOPWORDS.has(t));
}

// Returns normalized keyword tokens for a question. Tokens that appeared inside
// backticks are flagged by being recorded in the returned array's `.codeSet`.
export function extractKeywords(question) {
  const codeTokens = new Set();
  for (const m of (question || '').matchAll(/`([^`]+)`/g)) {
    for (const t of tokenize(m[1])) codeTokens.add(t);
  }
  const tokens = tokenize(question);
  // Attach the code set as a non-enumerable property for the index builder.
  const arr = Array.from(new Set(tokens));
  Object.defineProperty(arr, 'codeSet', { value: codeTokens, enumerable: false });
  return arr;
}

export function buildIndex(items) {
  const N = items.length || 1;
  const df = new Map();
  for (const item of items) {
    for (const t of new Set(item.keywords)) df.set(t, (df.get(t) || 0) + 1);
  }
  const idf = new Map();
  for (const [t, d] of df) idf.set(t, Math.log(N / d) + 1); // +1 so df===N isn't 0

  // Precompute each item's max achievable weight (for normalization).
  const perItem = items.map((item, i) => {
    const codeSet = item.keywords.codeSet || new Set();
    let weightSum = 0;
    const tokenWeights = new Map();
    for (const t of new Set(item.keywords)) {
      const w = (idf.get(t) || 0) * (codeSet.has(t) ? CODE_BOOST : 1);
      tokenWeights.set(t, w);
      weightSum += w;
    }
    return { index: i, tokenWeights, weightSum: weightSum || 1 };
  });

  return { idf, perItem };
}

// Returns { best: {item, score} | null, alternatives: [{item, score}] }.
export function matchQuery(query, index, items) {
  const qTokens = new Set(tokenize(query));
  if (qTokens.size === 0) return { best: null, alternatives: [] };

  const scored = index.perItem.map(({ index: i, tokenWeights, weightSum }) => {
    let hit = 0;
    for (const t of qTokens) if (tokenWeights.has(t)) hit += tokenWeights.get(t);
    return { item: items[i], score: hit / weightSum };
  }).filter((s) => s.score > 0)
    .sort((a, b) => b.score - a.score);

  const best = scored.length && scored[0].score >= MATCH_THRESHOLD ? scored[0] : null;
  const alternatives = scored
    .filter((s) => s !== best && s.score >= ALT_FLOOR)
    .slice(0, MAX_ALTERNATIVES);

  return { best, alternatives };
}

export const TUNING = { CODE_BOOST, MATCH_THRESHOLD, ALT_FLOOR, MAX_ALTERNATIVES };
```

- [ ] **Step 4: Run both test files to verify they pass**

Run: `node --test src/recall/`
Expected: PASS — parser (5) + matcher (6) tests green.

- [ ] **Step 5: Commit**

```bash
git add src/recall/matcher.js src/recall/matcher.test.js
git commit -m "feat(recall): weighted keyword matcher (IDF + code boost)"
```

---

## Task 3: RECALL view shell — recall.html + recall.css

**Files:**
- Create: `src/recall.html`
- Create: `src/recall.css`

- [ ] **Step 1: Create `src/recall.html`**

```html
<!DOCTYPE html>
<html lang="es">
  <head>
    <meta charset="UTF-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <link rel="stylesheet" href="/recall.css" />
    <script type="module" src="/recall.js" defer></script>
  </head>
  <body>
    <header class="rc-head">
      <span class="rc-bank" id="bankInfo">SIN BANCO CARGADO</span>
      <span class="rc-status" id="lsnStatus">○ LSTN inactivo</span>
      <span class="rc-actions">
        <button class="rc-btn" id="loadBtn">[ CARGAR .MD ]</button>
        <button class="rc-btn" id="pasteBtn">[ PEGAR ]</button>
        <input type="file" id="fileInput" accept=".md,.markdown,text/markdown" hidden />
      </span>
    </header>

    <section class="rc-match" id="matchPane" hidden>
      <div class="rc-match-meta" id="matchMeta"></div>
      <div class="rc-match-q" id="matchQ"></div>
      <div class="rc-match-a" id="matchA"></div>
      <button class="rc-btn rc-copy" id="copyBtn">[ COPIAR ]</button>
    </section>

    <section class="rc-alts" id="altsPane" hidden>
      <div class="rc-alts-label">ALTERNATIVAS</div>
      <ul id="altsList"></ul>
    </section>

    <section class="rc-browser" id="browserPane"></section>

    <div class="rc-paste" id="pastePane" hidden>
      <textarea id="pasteArea" placeholder="Pegá el Markdown del banco aquí…"></textarea>
      <div class="rc-paste-actions">
        <button class="rc-btn" id="pasteSave">[ GUARDAR ]</button>
        <button class="rc-btn" id="pasteCancel">[ CANCELAR ]</button>
      </div>
    </div>
  </body>
</html>
```

- [ ] **Step 2: Create `src/recall.css`**

```css
/* Tactical/brutalist register, matching the overlay. Anti-leak rules baked in. */
:root {
  --bg0: #0a0a0a; --bg1: #121212; --bg2: #1a1a1a;
  --fg: #eaeaea; --fg-muted: #888; --fg-dim: #555;
  --accent: #e61919; --live: #4af626; --line: #222;
}
* { cursor: default !important; box-sizing: border-box; }
*::selection { background: transparent; }   /* no selection highlight leak */
:focus { outline: none; }                    /* no focus-ring leak */
html, body {
  margin: 0; height: 100%; background: var(--bg0); color: var(--fg);
  font-family: 'JetBrains Mono', ui-monospace, monospace; font-size: 12px;
  overflow: hidden;
}
body { display: flex; flex-direction: column; }

.rc-head {
  display: flex; align-items: center; gap: 12px;
  padding: 8px 12px; border-bottom: 1px solid var(--line);
  font-size: 10px; letter-spacing: 0.1em; color: var(--fg-muted);
}
.rc-status { color: var(--fg-dim); }
.rc-status.on { color: var(--live); }
.rc-actions { margin-left: auto; display: flex; gap: 8px; }
.rc-btn {
  background: transparent; border: 1px solid var(--line); color: var(--fg-muted);
  font-family: inherit; font-size: 10px; letter-spacing: 0.08em;
  padding: 3px 7px; border-radius: 0;
}
.rc-btn:hover { color: var(--fg); border-color: var(--fg-dim); }

.rc-match { padding: 12px; border-bottom: 1px solid var(--line); overflow-y: auto; }
.rc-match-meta { color: var(--fg-dim); font-size: 9px; letter-spacing: 0.14em; margin-bottom: 6px; }
.rc-match-q { color: var(--accent); font-weight: 700; margin-bottom: 8px; line-height: 1.4; }
.rc-match-a { color: var(--fg); line-height: 1.55; white-space: pre-wrap; }
.rc-match-a pre {
  background: var(--bg1); border: 1px solid var(--line); padding: 8px;
  color: #9cdcfe; font-size: 11px; overflow-x: auto; margin: 8px 0;
}
.rc-copy { margin-top: 8px; }

.rc-alts { padding: 8px 12px; border-bottom: 1px solid var(--line); }
.rc-alts-label { color: var(--fg-dim); font-size: 9px; letter-spacing: 0.14em; margin-bottom: 6px; }
.rc-alts ul { list-style: none; margin: 0; padding: 0; }
.rc-alts li { color: #aaa; padding: 4px 0; line-height: 1.4; }
.rc-alts li:hover { color: var(--fg); }
.rc-alts .alt-id { color: var(--fg-dim); }

.rc-browser { flex: 1 1 auto; overflow-y: auto; padding: 8px 12px; }
.rc-browser .b-topic { color: var(--fg-muted); font-size: 10px; letter-spacing: 0.12em; margin: 10px 0 4px; }
.rc-browser .b-item { color: #aaa; padding: 3px 0; line-height: 1.4; }
.rc-browser .b-item:hover { color: var(--fg); }

.rc-paste { position: absolute; inset: 0; background: var(--bg0); padding: 12px; display: flex; flex-direction: column; gap: 8px; }
.rc-paste textarea {
  flex: 1 1 auto; background: var(--bg1); color: var(--fg); border: 1px solid var(--line);
  font-family: inherit; font-size: 11px; padding: 8px; resize: none; cursor: text !important;
}
.rc-paste-actions { display: flex; gap: 8px; }

.is-flash { animation: rc-flash 480ms ease; }
@keyframes rc-flash { 0% { background: var(--bg0); } 20% { background: rgba(230,25,25,0.18); } 100% { background: var(--bg0); } }

::-webkit-scrollbar { width: 6px; }
::-webkit-scrollbar-thumb { background: var(--bg2); }
```

- [ ] **Step 3: Verify the assets are bundled**

Run: `ls src/recall.html src/recall.css`
Expected: both paths exist. (Tauri serves `src/` as the frontend dist; `WebviewUrl::App("recall.html")` will resolve.)

- [ ] **Step 4: Commit**

```bash
git add src/recall.html src/recall.css
git commit -m "feat(recall): tactical view shell + anti-leak styles"
```

---

## Task 4: recall.js — bank loading, persistence, browser render

**Files:**
- Create: `src/recall.js`

- [ ] **Step 1: Implement load/paste/persist + bank browser**

Create `src/recall.js`:

```js
import { parsePresetDoc } from './recall/parser.js';
import { buildIndex, matchQuery } from './recall/matcher.js';

const { listen } = window.__TAURI__.event;

const STORAGE_KEY = 'devops:recall:bank-md';

const els = {
  bankInfo: document.getElementById('bankInfo'),
  lsnStatus: document.getElementById('lsnStatus'),
  loadBtn: document.getElementById('loadBtn'),
  pasteBtn: document.getElementById('pasteBtn'),
  fileInput: document.getElementById('fileInput'),
  matchPane: document.getElementById('matchPane'),
  matchMeta: document.getElementById('matchMeta'),
  matchQ: document.getElementById('matchQ'),
  matchA: document.getElementById('matchA'),
  copyBtn: document.getElementById('copyBtn'),
  altsPane: document.getElementById('altsPane'),
  altsList: document.getElementById('altsList'),
  browser: document.getElementById('browserPane'),
  paste: document.getElementById('pastePane'),
  pasteArea: document.getElementById('pasteArea'),
  pasteSave: document.getElementById('pasteSave'),
  pasteCancel: document.getElementById('pasteCancel'),
};

let bank = { items: [], skipped: 0 };
let index = null;
let bankName = '';

function loadBank(md, name) {
  bank = parsePresetDoc(md);
  index = buildIndex(bank.items);
  bankName = name || 'pegado';
  localStorage.setItem(STORAGE_KEY, md);
  const skip = bank.skipped ? ` · ${bank.skipped} omitidos` : '';
  els.bankInfo.textContent = `BANCO: ${bankName} · ${bank.items.length} ítems${skip}`;
  renderBrowser();
}

function renderBrowser() {
  els.browser.innerHTML = '';
  let lastTopic = null;
  for (const item of bank.items) {
    if (item.topic !== lastTopic) {
      const t = document.createElement('div');
      t.className = 'b-topic';
      t.textContent = item.topic;
      els.browser.append(t);
      lastTopic = item.topic;
    }
    const row = document.createElement('div');
    row.className = 'b-item';
    row.textContent = `${item.id}. ${item.question}`;
    row.addEventListener('click', () => surface({ item, score: 1 }, []));
    els.browser.append(row);
  }
}

// File loading via standard <input type=file> + FileReader (no Tauri plugin).
els.loadBtn.addEventListener('click', () => els.fileInput.click());
els.fileInput.addEventListener('change', () => {
  const file = els.fileInput.files?.[0];
  if (!file) return;
  const reader = new FileReader();
  reader.onload = () => loadBank(String(reader.result), file.name);
  reader.readAsText(file);
  els.fileInput.value = '';
});

els.pasteBtn.addEventListener('click', () => { els.paste.hidden = false; els.pasteArea.focus(); });
els.pasteCancel.addEventListener('click', () => { els.paste.hidden = true; });
els.pasteSave.addEventListener('click', () => {
  const md = els.pasteArea.value;
  if (md.trim()) loadBank(md, 'pegado');
  els.paste.hidden = true;
});

// Restore persisted bank on boot.
const saved = localStorage.getItem(STORAGE_KEY);
if (saved) loadBank(saved, 'guardado');

// `surface` and the listen subscription are added in Task 5.
window.__recall = { loadBank, get bank() { return bank; }, get index() { return index; } };
```

- [ ] **Step 2: Manual smoke (deferred)**

`recall.js` references `surface()` (added in Task 5). It will not be wired into a live webview until Task 6 (Rust) + Task 7 (tab). No runtime check here — proceed to Task 5.

- [ ] **Step 3: Commit**

```bash
git add src/recall.js
git commit -m "feat(recall): bank loading (file+paste), persistence, browser render"
```

---

## Task 5: recall.js — live matching, match render, alternatives, copy

**Files:**
- Modify: `src/recall.js`

- [ ] **Step 1: Add the surface/render + LSTN subscription**

Replace the final two lines of `src/recall.js` (the `// surface ...` comment and the `window.__recall = ...` line) with:

```js
let lastSentence = '';

function renderAnswer(item) {
  els.matchMeta.textContent =
    `MATCH · ${item.topic} · ${item.level}`;
  els.matchQ.textContent = item.question;
  els.matchA.innerHTML = '';
  // If this is a cross-ref, show the linked item's answer instead.
  const target = item.crossRef
    ? (bank.items.find((i) => i.id === item.crossRef) || item)
    : item;
  const prose = document.createElement('div');
  prose.textContent = target.answerText;
  els.matchA.append(prose);
  for (const code of target.codeBlocks) {
    const pre = document.createElement('pre');
    pre.textContent = code;
    els.matchA.append(pre);
  }
  els.copyBtn.dataset.text =
    `${target.answerText}${target.codeBlocks.length ? '\n\n' + target.codeBlocks.join('\n\n') : ''}`;
}

function surface(best, alternatives) {
  if (!best) return;
  els.matchPane.hidden = false;
  renderAnswer(best.item);
  els.matchPane.classList.remove('is-flash');
  void els.matchPane.offsetWidth; // restart flash animation
  els.matchPane.classList.add('is-flash');
  els.matchPane.scrollTop = 0;

  els.altsList.innerHTML = '';
  if (alternatives.length) {
    els.altsPane.hidden = false;
    for (const alt of alternatives) {
      const li = document.createElement('li');
      li.innerHTML = `· ${alt.score.toFixed(2)} ${alt.item.question} ` +
        `<span class="alt-id">(#${alt.item.id})</span>`;
      li.addEventListener('click', () => surface(alt, alternatives.filter((a) => a !== alt)));
      els.altsList.append(li);
    }
  } else {
    els.altsPane.hidden = true;
  }
}

els.copyBtn.addEventListener('click', () => {
  const text = els.copyBtn.dataset.text || '';
  if (text) navigator.clipboard?.writeText(text).catch(() => {});
});

function runMatch(text) {
  if (!index || !text) return;
  // Rolling window: try current sentence joined with the previous one too.
  const queries = [text, `${lastSentence} ${text}`.trim()];
  let bestResult = { best: null, alternatives: [] };
  for (const q of queries) {
    const r = matchQuery(q, index, bank.items);
    if (r.best && (!bestResult.best || r.best.score > bestResult.best.score)) bestResult = r;
  }
  lastSentence = text;
  if (bestResult.best) surface(bestResult.best, bestResult.alternatives);
}

listen('listen:event', (event) => {
  const ev = event.payload;
  if (!ev) return;
  if (ev.type === 'question' || ev.type === 'block') {
    if (typeof ev.text === 'string' && ev.text.trim()) runMatch(ev.text.trim());
  }
}).catch((err) => console.error('recall listen:event failed', err));

listen('listen:state', (event) => {
  const active = !!event.payload?.active;
  els.lsnStatus.textContent = active ? '● LSTN escuchando' : '○ LSTN inactivo';
  els.lsnStatus.classList.toggle('on', active);
}).catch((err) => console.error('recall listen:state failed', err));
```

- [ ] **Step 2: Commit**

```bash
git add src/recall.js
git commit -m "feat(recall): live matching, match/alt render, copy, LSTN status"
```

---

## Task 6: Rust — recall child webview + set_recall_visible command

**Files:**
- Modify: `src-tauri/src/lib.rs`

- [ ] **Step 1: Add the command (place it next to `toggle_teleprompter`, after line ~263)**

```rust
/// Show (on=true) or hide (on=false) the RECALL webview, which occupies the
/// same area as the `ai` webview. Created lazily on first show and kept alive
/// in the background (offscreen when hidden) so its matcher keeps processing
/// `listen:event` even while an AI tab is active. MUST be `async` for the same
/// WebView2 reason documented on `toggle_teleprompter`.
#[tauri::command]
async fn set_recall_visible(on: bool, app: AppHandle) -> Result<(), String> {
    let on_rect = (LogicalPosition::new(0.0, CHROME_H), LogicalSize::new(WIN_W, WIN_H - CHROME_H));
    let off_pos = LogicalPosition::new(-100000.0, 0.0);

    if let Some(rc) = app.webviews().get("recall").cloned() {
        if on {
            rc.set_position(on_rect.0).map_err(|e| e.to_string())?;
            rc.set_size(on_rect.1).map_err(|e| e.to_string())?;
        } else {
            rc.set_position(off_pos).map_err(|e| e.to_string())?;
        }
        return Ok(());
    }

    if !on {
        return Ok(()); // nothing to hide
    }
    let win = app.windows().get("main").cloned()
        .ok_or_else(|| "main window gone".to_string())?;
    let rc = win
        .add_child(
            WebviewBuilder::new("recall", WebviewUrl::App("recall.html".into()))
                .background_color(SUBSTRATE),
            on_rect.0,
            on_rect.1,
        )
        .map_err(|e| e.to_string())?;
    platform::paint_webview_dark(&rc);
    Ok(())
}
```

- [ ] **Step 2: Register the command in BOTH invoke_handler lists**

In `src-tauri/src/lib.rs` there are two `tauri::generate_handler![...]` blocks (around lines 1278 and 1316 — macOS and Windows cfg variants). Add `set_recall_visible,` next to `toggle_teleprompter,` in BOTH.

- [ ] **Step 3: Build to verify it compiles**

Run: `cd src-tauri && cargo check`
Expected: compiles (warnings ok).

- [ ] **Step 4: Commit**

```bash
git add src-tauri/src/lib.rs
git commit -m "feat(recall): set_recall_visible command + lazy child webview"
```

---

## Task 7: index.html + main.js — 4th RECALL tab and switch wiring

**Files:**
- Modify: `src/index.html`
- Modify: `src/main.js`

- [ ] **Step 1: Add the RECALL tab markup**

In `src/index.html`, inside `<nav class="tabs" role="tablist">` after the GPT tab (`data-service="gpt"`), add:

```html
<span class="tabs__sep" aria-hidden="true">‖</span>
<button class="tab tab--recall" role="tab" data-service="recall" aria-selected="false">
  <span class="tab__id">04</span>
  <span class="tab__name">RECALL</span>
</button>
```

- [ ] **Step 2: Style the separator (append to `src/styles.css`)**

```css
.tabs__sep { color: #333; padding: 0 4px; align-self: center; }
```

- [ ] **Step 3: Wire the tab switch in `src/main.js`**

In the `tabs.forEach((tab) => { tab.addEventListener('click', async () => { ... }))` block (around line 194), replace the body so `recall` toggles the recall webview instead of navigating the `ai` webview. Find:

```js
      try {
        await invoke("switch_service", { service });
      } catch (err) {
        console.error("switch_service failed", err);
        document.body.classList.remove("linking");
      }
```

Replace with:

```js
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
```

- [ ] **Step 4: Add the RECALL label to `SERVICE_LABEL`**

In `src/main.js` near line 9, change the map to include recall:

```js
const SERVICE_LABEL = {
  claude: "CLAUDE",
  gemini: "GEMINI",
  gpt: "GPT",
  recall: "RECALL",
};
```

- [ ] **Step 5: Guard `get_initial_service` restore**

The boot restore loop (around line 182) sets `tab--active` by comparing `t.dataset.service === initial`. Since `initial` is never `recall` (not in the Rust allowlist), the RECALL tab simply starts inactive — no change needed. Verify by reading the loop; if it throws on the recall tab, it does not (the comparison is just false).

- [ ] **Step 6: Commit**

```bash
git add src/index.html src/styles.css src/main.js
git commit -m "feat(recall): 04 RECALL tab + show/hide wiring"
```

---

## Task 8: Manual integration test + threshold tuning

**Files:**
- Modify (if needed): `src/recall/matcher.js` (`TUNING` constants)

- [ ] **Step 1: Refresh sidecar + run the app**

```bash
cd ~/apps/devops-spike
xcrun swiftc -O -target arm64-apple-macos13.0 deepgram-live/main.swift \
  -o src-tauri/binaries/DeepgramLive-aarch64-apple-darwin \
  -framework ScreenCaptureKit -framework AVFoundation -framework CoreMedia -framework CoreGraphics
chmod +x src-tauri/binaries/DeepgramLive-aarch64-apple-darwin
npm run tauri dev
```

- [ ] **Step 2: Load the bank**

Click `04 RECALL` → `[ CARGAR .MD ]`, pick the full React interview `.md`. Confirm the header shows the item count and the bank browser lists items grouped by topic.

- [ ] **Step 3: Verify live matching**

Turn on LSTN, play audio asking bank questions (e.g. "¿cuál es la diferencia entre useState y useReducer?", "cómo manejás una race condition en useEffect"). Confirm: the matched Q&A auto-surfaces at top with a flash, alternatives appear and are clickable, copy works.

- [ ] **Step 4: Verify anti-leak**

With a screen-share preview open (QuickTime/Photo Booth or a Meet self-view), confirm the RECALL tab content is excluded from capture (black/absent) like the AI tabs, and the cursor stays the default arrow.

- [ ] **Step 5: Tune thresholds if needed**

If matches over- or under-fire, adjust `MATCH_THRESHOLD` / `ALT_FLOOR` / `CODE_BOOST` in `src/recall/matcher.js`, re-run `node --test src/recall/`, refresh the app, and re-test.

- [ ] **Step 6: Commit any tuning**

```bash
git add src/recall/matcher.js
git commit -m "tune(recall): matching thresholds from manual testing"
```

---

## Self-review notes (spec coverage)

- Document format / parsing → Task 1.
- Keyword extraction + weighted matching + threshold + alternatives + rolling window → Task 2 (logic) + Task 5 (window/surface).
- New RECALL tab + grouping + local webview + switch wiring → Tasks 6–7.
- Load via file + paste, localStorage persistence → Task 4.
- Best match + 3 alternatives, auto-surface + highlight, read-only + copy → Task 5.
- Anti-leak (cursor lock, no focus/selection leak, content protection inherited) → Task 3 (CSS) + inherited window protection.
- Bank browser / empty states → Task 4.
- Tests (parser + matcher) → Tasks 1–2; manual UI/anti-leak → Task 8.
