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
  assert.ok(alternatives.length > 0, 'expected at least one alternative');
  for (const alt of alternatives) assert.notEqual(alt.item.id, best.item.id);
  for (let i = 1; i < alternatives.length; i++) {
    assert.ok(alternatives[i - 1].score >= alternatives[i].score);
  }
});
