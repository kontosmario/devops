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

const idOf = (q) => matchQuery(q, index, items).best?.item.id;

test('normalize strips accents, case, punctuation', () => {
  assert.equal(normalize('¿Cuál ES la Diferencia?'), 'cual es la diferencia');
});

test('extractKeywords canonicalizes code terms + subwords, drops stopwords', () => {
  const kws = extractKeywords('¿Cuál es la diferencia entre `useState` y `useReducer`?');
  // useState → canonical 'state'; useReducer → canonical 'reducer'; camelCase
  // subword 'use' is kept; stopwords (es, la) are gone.
  assert.ok(kws.includes('state'), 'useState canonicalizes to state');
  assert.ok(kws.includes('reducer'), 'useReducer canonicalizes to reducer');
  assert.ok(kws.includes('use'), 'camelCase subword use is kept');
  assert.ok(!kws.includes('es'));
  assert.ok(!kws.includes('la'));
});

test('exact phrasing still matches', () => {
  assert.equal(idOf('contame la diferencia entre useState y useReducer'), 1);
});

test('synonym/alias phrasing matches (estado↔state, reducer↔useReducer)', () => {
  // Speaker never says "useState"/"useReducer" verbatim.
  assert.equal(idOf('cuál es la diferencia entre el estado y un reducer'), 1);
});

test('bare subword matches the use-prefixed code term', () => {
  // "reducer" alone should reach the items mentioning useReducer.
  const best = matchQuery('para qué sirve un reducer en un formulario complejo', index, items).best;
  assert.equal(best.item.id, 14); // form (formulario) + reducer + complejo
});

test('cross-language synonym: formulario → form', () => {
  assert.equal(idOf('cuándo usar un reducer en un formulario'), 14);
});

test('below-threshold query yields no best match', () => {
  assert.equal(matchQuery('hola buenos días cómo va todo', index, items).best, null);
});

test('section keywords contribute to matching the right topic', () => {
  // "snapshot"/"batching"/"event handler" are section-1 keywords, not in any
  // question; the match should still land in section 1.
  const best = matchQuery('snapshot batching event handler', index, items).best;
  assert.ok(best, 'section keywords should produce a match');
  assert.equal(best.item.topic, '1. Hooks fundamentales');
});

test('alternatives are ranked and exclude the best', () => {
  const { best, alternatives } = matchQuery('reducer estado diferencia', index, items);
  assert.ok(best);
  assert.ok(alternatives.length > 0, 'expected at least one alternative');
  for (const alt of alternatives) assert.notEqual(alt.item.id, best.item.id);
  for (let i = 1; i < alternatives.length; i++) {
    assert.ok(alternatives[i - 1].score >= alternatives[i].score);
  }
});
