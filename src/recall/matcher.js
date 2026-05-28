// Pure offline matcher: weighted keyword overlap (IDF) with a code-token boost,
// made robust to phrasing variation by canonicalizing every token through three
// layers — camelCase subword splitting, light ES/EN stemming, and an editable
// synonym/alias map. No DOM, no Tauri. Importable by the recall webview and
// node:test.

// ── Synonym / alias map ──────────────────────────────────────────────
// Each group relates terms that should match each other; group[0] is the
// canonical token they all collapse to. Terms MUST be normalized (lowercase,
// accent-free, no punctuation). EDIT THIS to grow recall for your own bank:
// add a group, or add a term to an existing group. Seeded for the React
// interview domain — cross-language (es↔en) and bare-vs-`use` prefix pairs.
const SYNONYM_GROUPS = [
  ['state', 'estado', 'estados', 'usestate'],
  ['reducer', 'usereducer', 'reducers'],
  ['effect', 'efecto', 'efectos', 'useeffect', 'efectosecundario'],
  ['memo', 'memoria', 'memoizacion', 'memoizar', 'memoiza', 'usememo', 'reactmemo'],
  ['callback', 'usecallback'],
  ['ref', 'referencia', 'referencias', 'useref'],
  ['context', 'contexto', 'usecontext'],
  ['layouteffect', 'uselayouteffect'],
  ['deferredvalue', 'usedeferredvalue'],
  ['transition', 'transicion', 'starttransition'],
  ['render', 'renderizado', 'renderizar', 'renderiza', 'renderizan', 'rerender', 'rerenderiza', 'repintar', 'pintar'],
  ['performance', 'rendimiento', 'optimizacion', 'optimizar', 'optimiza', 'performante', 'lento', 'rapido'],
  ['hook', 'gancho', 'hooks'],
  ['component', 'componente', 'componentes'],
  ['prop', 'props', 'propiedad', 'propiedades', 'propdrilling'],
  ['key', 'clave', 'claves', 'llave', 'keys'],
  ['fetch', 'peticion', 'peticiones', 'solicitud', 'pedido', 'request', 'fetching', 'traer', 'cargar', 'datos'],
  ['form', 'formulario', 'formularios'],
  ['route', 'router', 'ruta', 'rutas', 'enrutamiento', 'routing', 'navegacion', 'navegar'],
  ['test', 'testing', 'prueba', 'pruebas', 'testear', 'testeo', 'tests'],
  ['hydration', 'hidratacion', 'hidratar'],
  ['ssr', 'serverside', 'servidor'],
  ['reconciliation', 'reconciliacion', 'diffing', 'diff'],
  ['lazy', 'lazyloading', 'codesplitting', 'perezosa'],
  ['virtualization', 'virtualizacion', 'windowing', 'virtualizar'],
  ['batching', 'batch', 'agrupar', 'agrupamiento'],
  ['closure', 'clausura', 'staleclosure'],
  ['controlled', 'controlado', 'controlados', 'controlada'],
  ['uncontrolled', 'nocontrolado', 'descontrolado'],
  ['error', 'errores', 'errorboundary'],
  ['optimistic', 'optimista', 'optimistas'],
  ['concurrent', 'concurrente', 'concurrencia'],
  ['difference', 'diferencia', 'diferencias', 'diferenciar', 'distinto', 'distinguir'],
  ['accessibility', 'accesibilidad', 'a11y', 'aria'],
  ['suspense'],
];

const SYN = new Map();
for (const group of SYNONYM_GROUPS) {
  for (const term of group) if (!SYN.has(term)) SYN.set(term, group[0]);
}

const STOPWORDS = new Set([
  'que', 'cual', 'cuales', 'como', 'cuando', 'donde', 'adonde', 'quien', 'quienes',
  'por', 'para', 'con', 'sin', 'sobre', 'entre', 'es', 'son', 'la', 'el', 'los',
  'las', 'un', 'una', 'unos', 'unas', 'de', 'del', 'al', 'y', 'o', 'u', 'en', 'a',
  'se', 'su', 'sus', 'lo', 'le', 'mi', 'tu', 'vos', 'usarias', 'usarian', 'usar',
  'hace', 'haces', 'si', 'no', 'mas', 'pero', 'tan', 'tanto', 'me', 'te', 'nos',
  'pasa', 'sirve', 'sirven', 'tiene', 'tienen', 'hay', 'este', 'esta', 'eso', 'esa',
  'vez', 'conviene', 'deberia', 'debe', 'puede', 'puedo', 'sera', 'fue',
]);

const MATCH_THRESHOLD = 0.35; // fraction of query weight covered [0..1]
const ALT_FLOOR = 0.12;       // lower → more suggestions surface
const MAX_ALTERNATIVES = 5;

export function normalize(text) {
  return (text || '')
    .toLowerCase()
    .normalize('NFD')
    .replace(/[̀-ͯ]/g, '') // strip diacritics
    .replace(/[^a-z0-9\s]/g, ' ')    // keep alphanumerics
    .replace(/\s+/g, ' ')
    .trim();
}

// 'useReducer' → ['useReducer', 'use', 'Reducer']. No-op when not camelCase.
function splitCamel(word) {
  const parts = word.split(/(?<=[a-z0-9])(?=[A-Z])/);
  return parts.length > 1 ? [word, ...parts] : [word];
}

// Light suffix stripper for ES/EN inflections. Conservative: only strips when
// the remaining root stays >= 4 chars, so short words and roots are protected.
function stem(t) {
  if (t.length < 6) return t;
  const suffixes = [
    'aciones', 'iciones', 'amientos', 'imientos',
    'acion', 'icion', 'amiento', 'imiento',
    'ando', 'iendo', 'adas', 'idas', 'ados', 'idos',
    'ada', 'ida', 'ado', 'ido', 'ndo',
    'ar', 'er', 'ir', 'an', 'en',
  ];
  for (const s of suffixes) {
    if (t.endsWith(s) && t.length - s.length >= 4) return t.slice(0, -s.length);
  }
  if ((t.endsWith('es') || t.endsWith('as') || t.endsWith('os')) && t.length >= 6) {
    return t.slice(0, -2);
  }
  if (t.endsWith('s') && t.length >= 5) return t.slice(0, -1);
  return t;
}

// Collapse a token to its canonical form: synonym wins, then synonym-of-stem,
// then the bare stem (so same-root inflections still meet).
function canon(token) {
  if (SYN.has(token)) return SYN.get(token);
  const s = stem(token);
  if (SYN.has(s)) return SYN.get(s);
  return s;
}

// Canonical token set for arbitrary text. Expands camelCase before normalizing
// (needs original case), drops stopwords, then canonicalizes each token.
function canonTokens(text) {
  const out = new Set();
  for (const word of (text || '').split(/\s+/)) {
    for (const part of splitCamel(word)) {
      for (const tok of normalize(part).split(' ')) {
        if (tok.length > 1 && !STOPWORDS.has(tok)) out.add(canon(tok));
      }
    }
  }
  return out;
}

// Canonical keyword tokens for a bank question, plus optional `extraTerms`
// (author-curated per-section "Palabras clave"). Section terms only add recall —
// they never penalize, because scoring normalizes by query coverage, not by the
// item's own vocabulary size.
export function extractKeywords(question, extraTerms = []) {
  const tokens = canonTokens(question);
  for (const term of extraTerms) {
    for (const t of canonTokens(term)) tokens.add(t);
  }
  return Array.from(tokens);
}

export function buildIndex(items) {
  const N = items.length || 1;
  const df = new Map();
  for (const item of items) {
    for (const t of new Set(item.keywords)) df.set(t, (df.get(t) || 0) + 1);
  }
  const idf = new Map();
  for (const [t, d] of df) idf.set(t, Math.log(N / d) + 1); // +1 so df===N isn't 0

  const perItem = items.map((item, i) => ({ index: i, tokens: new Set(item.keywords) }));
  return { idf, perItem };
}

// Score = weighted query coverage: of the rare-word weight (IDF) of what the
// speaker said, how much does this item contain. Normalizing by the QUERY (not
// the item) means enriching an item with section keywords only helps and never
// dilutes its score on a specific question.
// Returns { best: {item, score} | null, alternatives: [{item, score}] }.
export function matchQuery(query, index, items) {
  const qTokens = canonTokens(query);
  // Keep only query tokens the bank actually knows; weight each by IDF.
  const weighted = [];
  let queryWeight = 0;
  for (const t of qTokens) {
    const w = index.idf.get(t);
    if (w) { weighted.push([t, w]); queryWeight += w; }
  }
  if (queryWeight === 0) return { best: null, alternatives: [] };

  const scored = index.perItem.map(({ index: i, tokens }) => {
    let matched = 0;
    for (const [t, w] of weighted) if (tokens.has(t)) matched += w;
    return { item: items[i], score: matched / queryWeight };
  }).filter((s) => s.score > 0)
    .sort((a, b) => b.score - a.score);

  const best = scored.length && scored[0].score >= MATCH_THRESHOLD ? scored[0] : null;
  const alternatives = scored
    .filter((s) => s !== best && s.score >= ALT_FLOOR)
    .slice(0, MAX_ALTERNATIVES);

  return { best, alternatives };
}

export const TUNING = { MATCH_THRESHOLD, ALT_FLOOR, MAX_ALTERNATIVES };
