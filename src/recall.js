import { parsePresetDoc } from './recall/parser.js';
import { buildIndex, matchQuery } from './recall/matcher.js';

const { listen } = window.__TAURI__.event;

const STORAGE_KEY = 'devops:recall:bank-md';

const els = {
  bankInfo: document.getElementById('bankInfo'),
  lsnStatus: document.getElementById('lsnStatus'),
  bankBtn: document.getElementById('bankBtn'),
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
  reader.onload = () => {
    loadBank(String(reader.result), file.name);
    els.fileInput.value = '';
  };
  reader.readAsText(file);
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

let lastSentence = '';

function renderAnswer(item) {
  const metaParts = ['MATCH', item.topic, item.level].filter((p) => p && p.trim());
  els.matchMeta.textContent = metaParts.join(' · ');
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

// Show the bank browser and dismiss the current match (content-priority: only
// one of [match] / [bank browser] occupies the reading area at a time).
function showBank() {
  els.matchPane.hidden = true;
  els.altsPane.hidden = true;
  els.browser.hidden = false;
  els.bankBtn.hidden = true;
}
els.bankBtn.addEventListener('click', showBank);

function surface(best, alternatives) {
  if (!best) return;
  // Match takes over the reading area; the bank browser steps aside, with a
  // [ BANCO ] affordance to go back.
  els.browser.hidden = true;
  els.bankBtn.hidden = false;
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
      // Build with textContent (not innerHTML) — alt.item.question is
      // user-supplied bank content and must not be parsed as HTML.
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
