// Audio orchestrator — owns both pipelines, the segmenter, and the storage.

pub mod locale;
pub mod mic_capture;
pub mod recognizer;
pub mod system_capture;

use crate::audio::locale::{Locale, LocalePrefs};
use crate::audio::mic_capture::MicCapture;
use crate::audio::recognizer::SpeechRecognizer;
use crate::audio::system_capture::SystemCapture;
use crate::transcript::segmenter::Segmenter;
use crate::transcript::storage::TranscriptStorage;
use crate::transcript::{RecognizedChunk, Speaker};
use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tauri::{AppHandle, Emitter};
use uuid::Uuid;

pub struct MeetingSession {
    pub session_id: Uuid,
    pub started_at: Instant,
    pub me_locale: Locale,
    pub them_locale: Locale,

    // Order matters for Drop — captures must drop before recognizers so the
    // tap callbacks stop firing before we tear down the recognition request.
    _me_capture: MicCapture,
    _them_capture: SystemCapture,
    _me_recognizer: Arc<SpeechRecognizer>,
    _them_recognizer: Arc<SpeechRecognizer>,

    stopped: Arc<AtomicBool>,
    storage: Arc<Mutex<Option<TranscriptStorage>>>,
}

impl MeetingSession {
    pub fn start(prefs: LocalePrefs, app: AppHandle) -> Result<Self, String> {
        // 1a. Mic auth — AVAudioEngine silently captures silence if not
        //     authorized. Prompt explicitly.
        if !recognizer::request_microphone_blocking() {
            return Err("microphone not authorized".into());
        }
        // 1b. Speech recognition auth.
        if !recognizer::request_authorization_blocking() {
            return Err("speech recognition not authorized".into());
        }

        // 2. Set up channel from recognizers → segmenter thread.
        let (chunk_tx, chunk_rx): (Sender<RecognizedChunk>, Receiver<RecognizedChunk>) =
            crossbeam_channel::bounded(64);

        // 3. Two recognizers — one per stream.
        let me_recognizer = Arc::new(SpeechRecognizer::start(
            Speaker::Me,
            prefs.me,
            chunk_tx.clone(),
        )?);
        let them_recognizer = Arc::new(SpeechRecognizer::start(
            Speaker::Them,
            prefs.them,
            chunk_tx.clone(),
        )?);

        // 4. Captures wired to recognizers.
        let me_capture = MicCapture::start(me_recognizer.clone())?;
        let them_capture = SystemCapture::start(them_recognizer.clone())?;

        // 5. Storage + session bookkeeping.
        let session_id = Uuid::new_v4();
        let started_at = Instant::now();
        let storage = TranscriptStorage::open(session_id)
            .map_err(|e| format!("transcript storage open failed: {e}"))?;
        let storage = Arc::new(Mutex::new(Some(storage)));

        let stopped = Arc::new(AtomicBool::new(false));

        // 6. Segmenter thread — owns receiver, writes blocks to storage and
        //    emits to chrome.
        let app_handle = app.clone();
        let segmenter_storage = storage.clone();
        let segmenter_stopped = stopped.clone();
        std::thread::Builder::new()
            .name("segmenter".into())
            .spawn(move || {
                run_segmenter(
                    session_id,
                    chunk_rx,
                    app_handle,
                    segmenter_storage,
                    segmenter_stopped,
                );
            })
            .map_err(|e| format!("spawn segmenter: {e}"))?;

        Ok(Self {
            session_id,
            started_at,
            me_locale: prefs.me,
            them_locale: prefs.them,
            _me_capture: me_capture,
            _them_capture: them_capture,
            _me_recognizer: me_recognizer,
            _them_recognizer: them_recognizer,
            stopped,
            storage,
        })
    }

    pub fn duration_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }
}

impl Drop for MeetingSession {
    fn drop(&mut self) {
        // Signal the segmenter to exit on the next channel poll.
        self.stopped.store(true, Ordering::Relaxed);
        // Flush + close storage. The TranscriptStorage::drop also deletes the
        // file, which is what we want for ephemeral transcripts.
        let _ = self.storage.lock().take();
        // Captures + recognizers drop here via field order.
    }
}

fn run_segmenter(
    session_id: Uuid,
    chunk_rx: Receiver<RecognizedChunk>,
    app: AppHandle,
    storage: Arc<Mutex<Option<TranscriptStorage>>>,
    stopped: Arc<AtomicBool>,
) {
    let mut segmenter = Segmenter::new(session_id);
    while !stopped.load(Ordering::Relaxed) {
        let chunk = match chunk_rx.recv_timeout(std::time::Duration::from_millis(200)) {
            Ok(c) => c,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                // Future Stage 3: segmenter.tick(now_ms) for silence-gap close.
                continue;
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        };

        // Stage 1: console log so we can verify the pipeline before UI lands.
        eprintln!(
            "[{}][{}ms] {}",
            match chunk.speaker {
                Speaker::Me => "ME",
                Speaker::Them => "THEM",
            },
            chunk.timestamp_ms,
            chunk.text
        );

        let blocks = segmenter.ingest(chunk);
        for block in blocks {
            if let Some(storage) = storage.lock().as_mut() {
                let _ = storage.append(&block);
            }
            let _ = app.emit_to("chrome", "transcript_block", &block);
        }
    }
}
