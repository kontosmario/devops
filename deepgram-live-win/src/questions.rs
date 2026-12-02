// Question detection. No heuristic: a sentence is a question iff Deepgram
// punctuated it with `?` (smart_format + punctuate add it, including Spanish
// `¿…?`). The previous ~1000-line WH/aux/indirect dictionary (EN/ES/voseo)
// was removed in favour of this native signal — mirrors the Swift sidecar
// (deepgram-live/main.swift), which classifies committed turns the same way.

use std::collections::VecDeque;

const EMITTED_QUESTIONS_CAP: usize = 50;

pub struct QuestionExtractor {
    // Guards against a turn committing twice (e.g. speech_final and
    // UtteranceEnd both firing). Case- and punctuation-insensitive via
    // `dedupe_key`.
    emitted: VecDeque<String>,
}

/// One classified sentence: the text plus whether it reads as a question.
pub struct Classified {
    pub text: String,
    pub is_question: bool,
}

impl QuestionExtractor {
    pub fn new() -> Self {
        Self {
            emitted: VecDeque::with_capacity(EMITTED_QUESTIONS_CAP),
        }
    }

    /// Emit only COMPLETE (terminator-ended) sentences from `buffer`, and
    /// return the unfinished trailing fragment to keep buffered. Used for
    /// incremental commit on each is_final segment so paragraphs appear as the
    /// speaker talks, without cutting mid-sentence.
    pub fn take_complete(&mut self, buffer: &str) -> (Vec<Classified>, String) {
        let mut out = Vec::new();
        for sentence in split_sentences(buffer) {
            if let Some(c) = self.classify_one(&sentence) {
                out.push(c);
            }
        }
        (out, trailing_fragment(buffer).unwrap_or_default())
    }

    /// Flush the whole buffer (complete sentences + trailing fragment).
    /// Called at end-of-turn (speech_final / UtteranceEnd) and on speaker
    /// change. Classification is purely Deepgram's punctuation: question iff
    /// the sentence contains `?`.
    pub fn flush(&mut self, turn: &str) -> Vec<Classified> {
        let mut out = Vec::new();
        for sentence in split_sentences(turn) {
            if let Some(c) = self.classify_one(&sentence) {
                out.push(c);
            }
        }
        if let Some(t) = trailing_fragment(turn) {
            if let Some(c) = self.classify_one(&t) {
                out.push(c);
            }
        }
        out
    }

    fn classify_one(&mut self, raw: &str) -> Option<Classified> {
        let s = raw.trim();
        if s.chars().count() <= 1 || !self.dedup_ok(s) {
            return None;
        }
        Some(Classified {
            text: s.to_string(),
            is_question: s.contains('?'),
        })
    }

    fn dedup_ok(&mut self, s: &str) -> bool {
        let key = dedupe_key(s);
        if key.is_empty() || self.emitted.iter().any(|prev| prev == &key) {
            return false;
        }
        self.emitted.push_back(key);
        if self.emitted.len() > EMITTED_QUESTIONS_CAP {
            self.emitted.pop_front();
        }
        true
    }
}

/// Sentence splitter: yields each sentence WITH its trailing terminator
/// (`.`, `?`, `!`). Trailing fragment without terminator handled separately.
fn split_sentences(turn: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in turn.chars() {
        current.push(ch);
        if ch == '.' || ch == '?' || ch == '!' {
            out.push(current.clone());
            current.clear();
        }
    }
    out
}

/// Return the trailing fragment of the turn (text after the last terminator).
fn trailing_fragment(turn: &str) -> Option<String> {
    let mut current = String::new();
    for ch in turn.chars() {
        if ch == '.' || ch == '?' || ch == '!' {
            current.clear();
        } else {
            current.push(ch);
        }
    }
    let trimmed = current.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Normalize for dedupe: lowercase, strip leading/trailing whitespace AND
/// punctuation (including Spanish openers `¿` `¡`), collapse internal
/// whitespace.
fn dedupe_key(q: &str) -> String {
    q.to_lowercase()
        .trim_matches(|c: char| {
            c.is_whitespace()
                || c == '?'
                || c == '!'
                || c == '.'
                || c == '¿'
                || c == '¡'
                || c == ','
        })
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ext() -> QuestionExtractor {
        QuestionExtractor::new()
    }

    #[test]
    fn question_mark_sentence_is_question() {
        let items = ext().flush("How are you doing today?");
        assert_eq!(items.len(), 1);
        assert!(items[0].is_question);
    }

    #[test]
    fn statement_is_block_not_question() {
        let items = ext().flush("Tell me about your experience.");
        assert_eq!(items.len(), 1);
        assert!(!items[0].is_question, "no `?` => block, not question");
    }

    #[test]
    fn spanish_opener_classified_as_question() {
        let items = ext().flush("¿Cómo lo resolviste?");
        assert_eq!(items.len(), 1);
        assert!(items[0].is_question);
    }

    #[test]
    fn mixed_turn_splits_into_block_and_question() {
        let items = ext().flush("Trabajé en Stripe. ¿Qué stack usabas?");
        assert_eq!(items.len(), 2);
        assert!(!items[0].is_question);
        assert!(items[1].is_question);
    }

    #[test]
    fn dedupe_across_punctuation_and_case() {
        let mut e = ext();
        let first = e.flush("What time is it?");
        let second = e.flush("what time is it");
        assert_eq!(first.len(), 1);
        assert_eq!(second.len(), 0, "must dedupe across `?`/case");
    }

    #[test]
    fn trailing_fragment_without_terminator_is_kept() {
        let items = ext().flush("Done. How do you handle scale");
        assert_eq!(items.len(), 2);
        // No `?` on the fragment => block under the punctuation-only rule.
        assert!(!items[1].is_question);
    }

    #[test]
    fn pure_statement_emits_block() {
        let items = ext().flush("The system handles 10k RPS reliably.");
        assert_eq!(items.len(), 1);
        assert!(!items[0].is_question);
    }

    #[test]
    fn take_complete_keeps_unfinished_fragment() {
        let mut e = ext();
        // One complete sentence + an unfinished tail.
        let (items, trailing) = e.take_complete("Hello there. How are");
        assert_eq!(items.len(), 1, "only the terminated sentence commits");
        assert_eq!(items[0].text, "Hello there.");
        assert_eq!(trailing, "How are", "tail stays buffered");
    }

    #[test]
    fn take_complete_no_terminator_buffers_everything() {
        let mut e = ext();
        let (items, trailing) = e.take_complete("How are you doing");
        assert!(items.is_empty(), "no terminator => nothing commits yet");
        assert_eq!(trailing, "How are you doing");
    }
}
