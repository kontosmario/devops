// System audio capture via Core Audio Process Tap (macOS 14.4+).
//
// STAGE 2 — implementation deferred. This stub keeps the orchestrator
// API stable so Stage 1 can ship and be verified independently.
//
// When implemented, it will:
//   1. Enumerate audio-emitting processes via
//      AudioObjectGetPropertyData(kAudioHardwarePropertyProcessObjectList).
//   2. Build a CATapDescription targeting all processes EXCEPT our own PID
//      (so we capture everything else without prompts or indicators).
//   3. Call AudioHardwareCreateProcessTap → tap_id.
//   4. Create an aggregate device wrapping the tap.
//   5. Install an IOProc that converts buffers to PCM Float32 mono and
//      forwards to the recognizer.

use crate::audio::recognizer::SpeechRecognizer;
use std::sync::Arc;

pub struct SystemCapture {
    _recognizer: Arc<SpeechRecognizer>,
}

unsafe impl Send for SystemCapture {}
unsafe impl Sync for SystemCapture {}

impl SystemCapture {
    pub fn start(recognizer: Arc<SpeechRecognizer>) -> Result<Self, String> {
        // Stage 2: replace with real Process Tap. For now we accept the
        // recognizer ref (so the orchestrator signature is stable) but never
        // feed it. The frontend will see only ME blocks until Stage 2.
        Ok(Self { _recognizer: recognizer })
    }
}

impl Drop for SystemCapture {
    fn drop(&mut self) {
        // No-op until Stage 2.
    }
}
