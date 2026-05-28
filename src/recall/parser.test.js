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

test('attaches section "Palabras clave" to every item in that section', () => {
  const { items } = parsePresetDoc(md);
  const byId = Object.fromEntries(items.map((i) => [i.id, i]));
  assert.deepEqual(byId[1].sectionKeywords, ['snapshot', 'batching', 'event handler']);
  assert.deepEqual(byId[2].sectionKeywords, ['snapshot', 'batching', 'event handler']);
  assert.deepEqual(byId[84].sectionKeywords, []);
});
