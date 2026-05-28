// Pure Markdown parser for the preset Q&A bank. No DOM, no Tauri — importable
// by both the recall webview and node:test.

import { extractKeywords } from './matcher.js';

const RE_TOPIC = /^##\s+(?!#)(.+?)\s*$/;   // "## 1. Hooks..."
const RE_LEVEL = /^###\s+(.+?)\s*$/;        // "### Básico"
const RE_ITEM = /^\*\*(\d+)\.\s+(.+?)\*\*\s*$/; // "**1. ¿...?**"
const RE_SEP = /^---\s*$/;
const RE_CROSSREF = /ver\s+respuesta\s+#(\d+)/i;
// "**Palabras clave**: `a`, `b`, ..." — per-section author-curated keywords.
// Tolerates the colon inside or outside the bold span.
const RE_KEYWORDS = /^\*\*\s*palabras\s+clave\s*:?\s*\*\*\s*:?\s*(.+?)\s*$/i;

// Extract terms from a keyword line. Prefers backtick-wrapped terms (keeps
// multi-word terms like `event handler` intact); falls back to comma-split.
function parseKeywordTerms(rest) {
  const backtick = [...rest.matchAll(/`([^`]+)`/g)].map((m) => m[1].trim());
  if (backtick.length) return backtick.filter(Boolean);
  return rest.split(',').map((s) => s.replace(/[`"']/g, '').trim()).filter(Boolean);
}

export function parsePresetDoc(md) {
  const lines = (md || '').split(/\r?\n/);
  const items = [];
  let skipped = 0;

  let topic = '';
  let level = '';
  let sectionKeywords = []; // author-curated terms for the current ## section
  let current = null; // { id, topic, level, question, bodyLines, sectionKeywords }

  const finish = () => {
    if (!current) return;
    const body = current.bodyLines.join('\n').trim();
    const codeBlocks = [];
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
      sectionKeywords: current.sectionKeywords,
      keywords: extractKeywords(current.question, current.sectionKeywords),
      crossRef: crossRefMatch ? Number(crossRefMatch[1]) : undefined,
    };
    items.push(item);
    current = null;
  };

  for (const line of lines) {
    const mTopic = line.match(RE_TOPIC);
    if (mTopic) { finish(); topic = mTopic[1].trim(); level = ''; sectionKeywords = []; continue; }

    const mLevel = line.match(RE_LEVEL);
    if (mLevel) { finish(); level = mLevel[1].trim(); continue; }

    const mKw = line.match(RE_KEYWORDS);
    if (mKw) { sectionKeywords = parseKeywordTerms(mKw[1]); continue; }

    const mItem = line.match(RE_ITEM);
    if (mItem) {
      finish();
      const id = Number(mItem[1]);
      const question = mItem[2].trim();
      if (!Number.isFinite(id) || question.length === 0) { skipped += 1; continue; }
      current = { id, topic, level, question, bodyLines: [], sectionKeywords: sectionKeywords.slice() };
      continue;
    }

    if (RE_SEP.test(line)) { finish(); continue; }

    if (current) current.bodyLines.push(line);
  }
  finish();

  return { items, skipped };
}
