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
// backticks are recorded on the returned array's non-enumerable `.codeSet`.
export function extractKeywords(question) {
  const codeTokens = new Set();
  for (const m of (question || '').matchAll(/`([^`]+)`/g)) {
    for (const t of tokenize(m[1])) codeTokens.add(t);
  }
  const tokens = tokenize(question);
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
