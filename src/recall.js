import { parsePresetDoc } from './recall/parser.js';
import { buildIndex, matchQuery } from './recall/matcher.js';

const { listen } = window.__TAURI__.event;
const { invoke } = window.__TAURI__.core;

const LIBRARY_KEY = 'devops:recall:library';
const ACTIVE_KEY = 'devops:recall:active';
const OLD_BANK_KEY = 'devops:recall:bank-md'; // pre-library single bank

const els = {
  bankInfo: document.getElementById('bankInfo'),
  lsnStatus: document.getElementById('lsnStatus'),
  bankBtn: document.getElementById('bankBtn'),
  libraryBtn: document.getElementById('libraryBtn'),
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
  pasteTitle: document.getElementById('pasteTitle'),
  pasteArea: document.getElementById('pasteArea'),
  pasteSave: document.getElementById('pasteSave'),
  pasteCancel: document.getElementById('pasteCancel'),
  library: document.getElementById('libraryPane'),
  libraryList: document.getElementById('libraryList'),
  libraryEmpty: document.getElementById('libraryEmpty'),
  libraryClose: document.getElementById('libraryClose'),
};

let library = []; // [{ id, title, md }]
let activeId = null;
let bank = { items: [], skipped: 0 };
let index = null;

// ── Library persistence ──────────────────────────────────────────
const newId = () => Date.now().toString(36) + Math.random().toString(36).slice(2, 7);

function persist() {
  localStorage.setItem(LIBRARY_KEY, JSON.stringify(library));
  if (activeId) localStorage.setItem(ACTIVE_KEY, activeId);
  else localStorage.removeItem(ACTIVE_KEY);
}

function loadLibrary() {
  try {
    const raw = JSON.parse(localStorage.getItem(LIBRARY_KEY) || '[]');
    library = Array.isArray(raw) ? raw.filter((b) => b && b.id && typeof b.md === 'string') : [];
  } catch (_) {
    library = [];
  }
  // Migrate the old single-bank key into the library.
  if (library.length === 0) {
    const old = localStorage.getItem(OLD_BANK_KEY);
    if (old) {
      library = [{ id: newId(), title: 'Banco guardado', md: old }];
      localStorage.removeItem(OLD_BANK_KEY);
      persist();
    }
  }
  activeId = localStorage.getItem(ACTIVE_KEY);
  if (!library.some((b) => b.id === activeId)) activeId = library[0] ? library[0].id : null;
}

const activeBank = () => library.find((b) => b.id === activeId) || null;

// ── Bank activation ──────────────────────────────────────────────
function activate(id) {
  activeId = id;
  persist();
  const b = activeBank();
  if (!b) {
    bank = { items: [], skipped: 0 };
    index = null;
    els.bankInfo.textContent = 'SIN BANCO CARGADO';
    els.browser.innerHTML = '';
    return;
  }
  bank = parsePresetDoc(b.md);
  index = buildIndex(bank.items);
  const skip = bank.skipped ? ` · ${bank.skipped} omitidos` : '';
  els.bankInfo.textContent = `${b.title} · ${bank.items.length} ítems${skip}`;
  renderBrowser();
}

function addBank(md, title) {
  const b = { id: newId(), title: (title || '').trim() || `Banco ${library.length + 1}`, md };
  library.push(b);
  activate(b.id);
  showBank();
}

function removeBank(id) {
  library = library.filter((b) => b.id !== id);
  if (activeId === id) activeId = library[0] ? library[0].id : null;
  persist();
  activate(activeId);
  renderLibrary();
}

function renameBank(id, title) {
  const b = library.find((x) => x.id === id);
  if (!b) return;
  b.title = (title || '').trim() || b.title;
  persist();
  if (id === activeId) activate(activeId); // refresh header title
  renderLibrary();
}

async function exportBank(b) {
  try {
    const path = await invoke('export_recall_bank', { title: b.title, md: b.md });
    flashHeader(`Exportado → ${path}`);
  } catch (e) {
    flashHeader(`Export falló: ${e}`);
  }
}

let flashTimer = null;
function flashHeader(msg) {
  const prev = els.bankInfo.textContent;
  els.bankInfo.textContent = msg;
  clearTimeout(flashTimer);
  flashTimer = setTimeout(() => { els.bankInfo.textContent = prev; }, 4000);
}

// ── Bank browser ─────────────────────────────────────────────────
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

// ── Library panel ────────────────────────────────────────────────
function openLibrary() { renderLibrary(); els.library.hidden = false; }
function closeLibrary() { els.library.hidden = true; }

function renderLibrary() {
  els.libraryList.innerHTML = '';
  els.libraryEmpty.hidden = library.length > 0;
  for (const b of library) {
    const li = document.createElement('li');
    li.className = 'lib-row' + (b.id === activeId ? ' active' : '');

    const mark = document.createElement('span');
    mark.className = 'lib-mark';
    mark.textContent = b.id === activeId ? '▸' : '';

    const name = document.createElement('span');
    name.className = 'lib-name';
    name.textContent = b.title;
    name.addEventListener('click', () => { activate(b.id); closeLibrary(); });

    const actions = document.createElement('span');
    actions.className = 'lib-actions';
    actions.append(
      libBtn('✎', 'renombrar', () => startRename(li, b)),
      libBtn('↓ MD', 'exportar', () => exportBank(b)),
      libBtn('✕', 'eliminar', () => removeBank(b.id)),
    );

    li.append(mark, name, actions);
    els.libraryList.append(li);
  }
}

function libBtn(label, title, onClick) {
  const btn = document.createElement('button');
  btn.className = 'rc-btn';
  btn.textContent = label;
  btn.title = title;
  btn.addEventListener('click', (e) => { e.stopPropagation(); onClick(); });
  return btn;
}

function startRename(li, b) {
  const input = document.createElement('input');
  input.className = 'lib-rename';
  input.value = b.title;
  const commit = () => renameBank(b.id, input.value);
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') commit();
    if (e.key === 'Escape') renderLibrary();
  });
  input.addEventListener('blur', commit);
  li.replaceChildren(input);
  input.focus();
  input.select();
}

// ── Load actions (add a bank) ────────────────────────────────────
els.libraryBtn.addEventListener('click', openLibrary);
els.libraryClose.addEventListener('click', closeLibrary);

els.loadBtn.addEventListener('click', () => els.fileInput.click());
els.fileInput.addEventListener('change', () => {
  const file = els.fileInput.files && els.fileInput.files[0];
  if (!file) return;
  const reader = new FileReader();
  reader.onload = () => {
    const title = file.name.replace(/\.(md|markdown)$/i, '');
    addBank(String(reader.result), title);
    els.fileInput.value = '';
  };
  reader.readAsText(file);
});

els.pasteBtn.addEventListener('click', () => {
  els.pasteTitle.value = '';
  els.pasteArea.value = '';
  els.paste.hidden = false;
  els.pasteTitle.focus();
});
els.pasteCancel.addEventListener('click', () => { els.paste.hidden = true; });
els.pasteSave.addEventListener('click', () => {
  const md = els.pasteArea.value;
  if (md.trim()) addBank(md, els.pasteTitle.value);
  els.paste.hidden = true;
});

// ── Match rendering ──────────────────────────────────────────────
function showBank() {
  els.matchPane.hidden = true;
  els.altsPane.hidden = true;
  els.browser.hidden = false;
  els.bankBtn.hidden = true;
}
els.bankBtn.addEventListener('click', showBank);

let lastSentence = '';

function renderAnswer(item) {
  const metaParts = ['MATCH', item.topic, item.level].filter((p) => p && p.trim());
  els.matchMeta.textContent = metaParts.join(' · ');
  els.matchQ.textContent = item.question;
  els.matchA.innerHTML = '';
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
  els.browser.hidden = true;
  els.bankBtn.hidden = false;
  els.matchPane.hidden = false;
  renderAnswer(best.item);
  els.matchPane.classList.remove('is-flash');
  void els.matchPane.offsetWidth;
  els.matchPane.classList.add('is-flash');
  els.matchPane.scrollTop = 0;

  els.altsList.innerHTML = '';
  if (alternatives.length) {
    els.altsPane.hidden = false;
    for (const alt of alternatives) {
      const li = document.createElement('li');
      li.append(document.createTextNode(`· ${alt.score.toFixed(2)} ${alt.item.question} `));
      const idEl = document.createElement('span');
      idEl.className = 'alt-id';
      idEl.textContent = `(#${alt.item.id})`;
      li.append(idEl);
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
  const active = !!(event.payload && event.payload.active);
  els.lsnStatus.textContent = active ? '● LSTN escuchando' : '○ LSTN inactivo';
  els.lsnStatus.classList.toggle('on', active);
}).catch((err) => console.error('recall listen:state failed', err));

// ── Boot ─────────────────────────────────────────────────────────
loadLibrary();
activate(activeId);
