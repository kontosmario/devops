// Segmenter — Stage 3 implementation.
//
// Stage 1 stub: passes chunks through as one-block-per-chunk so we can verify
// end-to-end flow before adding the speaker/silence/? boundary logic.

use crate::transcript::{BlockKind, RecognizedChunk, TranscriptBlock, Speaker};
use chrono::Utc;
use uuid::Uuid;

pub struct Segmenter {
    session_id: Uuid,
}

impl Segmenter {
    pub fn new(session_id: Uuid) -> Self {
        Self { session_id }
    }

    /// Stage 1: every final chunk → one block. Boundary detection comes in
    /// Stage 3 (speaker change, silence > 1.2s, `?` split).
    pub fn ingest(&mut self, chunk: RecognizedChunk) -> Vec<TranscriptBlock> {
        if !chunk.is_final || chunk.text.trim().is_empty() {
            return Vec::new();
        }
        let trimmed = chunk.text.trim().to_string();
        let is_question = trimmed.ends_with('?') || trimmed.ends_with('¿');
        vec![TranscriptBlock {
            id: Uuid::new_v4(),
            session_id: self.session_id,
            speaker: chunk.speaker,
            text: trimmed,
            timestamp_ms: chunk.timestamp_ms,
            wall_clock: Utc::now(),
            kind: if is_question { BlockKind::Question } else { BlockKind::Statement },
            confidence: chunk.confidence,
        }]
    }

    /// Called by the silence-timer thread (Stage 3). Stage 1 no-op.
    pub fn tick(&mut self, _now_ms: u64) -> Vec<TranscriptBlock> {
        Vec::new()
    }

    pub fn flush(&mut self) -> Vec<TranscriptBlock> {
        Vec::new()
    }

    #[allow(dead_code)]
    pub fn session_id(&self) -> Uuid {
        self.session_id
    }

    #[allow(dead_code)]
    pub fn _last_speaker(&self) -> Option<Speaker> {
        None
    }
}
