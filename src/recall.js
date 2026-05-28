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
