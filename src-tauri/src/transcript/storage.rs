// JSONL transcript storage — ephemeral, cleaned on app exit.
// Path: ~/Library/Caches/com.devops.spike/transcripts/{session_id}.jsonl

use crate::transcript::TranscriptBlock;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use uuid::Uuid;

const BUNDLE_ID: &str = "com.devops.spike";

fn transcripts_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home)
        .join("Library/Caches")
        .join(BUNDLE_ID)
        .join("transcripts")
}

pub struct TranscriptStorage {
    file: File,
    path: PathBuf,
}

impl TranscriptStorage {
    pub fn open(session_id: Uuid) -> std::io::Result<Self> {
        let dir = transcripts_dir();
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{}.jsonl", session_id));
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        Ok(Self { file, path })
    }

    pub fn append(&mut self, block: &TranscriptBlock) -> std::io::Result<()> {
        let line = serde_json::to_string(block)?;
        self.file.write_all(line.as_bytes())?;
        self.file.write_all(b"\n")?;
        self.file.flush()
    }

    #[allow(dead_code)]
    pub fn path(&self) -> &PathBuf {
        &self.path
    }
}

impl Drop for TranscriptStorage {
    fn drop(&mut self) {
        // Best-effort delete on drop; the session_close + RunEvent::Exit
        // sweeps are the primary cleanup paths.
        let _ = fs::remove_file(&self.path);
    }
}

/// Wipe any stale .jsonl files left over from a previous crashed session.
/// Called at app boot and at start_meeting.
pub fn wipe_stale_transcripts() {
    let dir = transcripts_dir();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) == Some("jsonl") {
                let _ = fs::remove_file(path);
            }
        }
    }
}

pub fn wipe_dir() {
    let _ = fs::remove_dir_all(transcripts_dir());
}
