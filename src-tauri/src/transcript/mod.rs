// Transcript types — shared between audio pipelines, segmenter, storage,
// and the frontend (serialized via Tauri events).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub mod segmenter;
pub mod storage;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "UPPERCASE")]
pub enum Speaker {
    Me,
    Them,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BlockKind {
    Statement,
    Question,
}

/// A finalized transcript block — what gets persisted to disk and emitted
/// to the chrome webview for rendering.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TranscriptBlock {
    pub id: Uuid,
    pub session_id: Uuid,
    pub speaker: Speaker,
    pub text: String,
    pub timestamp_ms: u64,
    pub wall_clock: DateTime<Utc>,
    pub kind: BlockKind,
    pub confidence: f32,
}

/// A finalized chunk from the speech recognizer. Smaller than a block — the
/// segmenter aggregates these into blocks based on speaker / silence / `?`.
#[derive(Clone, Debug)]
pub struct RecognizedChunk {
    pub speaker: Speaker,
    pub text: String,
    pub timestamp_ms: u64,
    pub confidence: f32,
    pub is_final: bool,
}
