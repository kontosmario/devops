// Client-side voice activity detection. Mirrors deepgram-live/main.swift
// lines 40-45 and 415-438. Audio below `VAD_PEAK_THRESHOLD` peak amplitude is
// gated and NOT sent to Deepgram — Deepgram bills by audio minutes received,
// so dropping silence directly cuts cost. `HANGOVER_BUFFERS` keeps the gate
// open for a tail of buffers after voice ends so word tails aren't clipped.

/// Peak amplitude threshold. 0.005 ≈ -46 dBFS — captures quieter onsets and
/// trailing phonemes than the previous 0.02 (-34 dBFS) floor. Costs slightly
/// more Deepgram billing minutes (~10-15% more audio sent during meetings
/// with quiet stretches) but eliminates "first word clipped" bugs in
/// interview-question detection.
pub const VAD_PEAK_THRESHOLD: f32 = 0.005;

/// Number of post-voice buffers to keep streaming. Set to ~800ms so Deepgram
/// receives enough trailing silence for its `endpointing` clock (300ms) to
/// fire `speech_final` on the pause — must stay > endpointing or the gate
/// cuts the silence before Deepgram can detect the sentence end. We no longer
/// force a Finalize; endpointing + UtteranceEnd handle the boundary natively.
pub const HANGOVER_BUFFERS: usize = 8;

pub struct Vad {
    hangover: usize,
}

/// Per-buffer VAD decision.
pub struct VadDecision {
    /// Send this buffer's audio to Deepgram (voiced or within hangover tail).
    pub send: bool,
    /// This buffer actually contains voice (peak >= threshold). Drives the
    /// silence watchdog independently of `send`.
    pub voiced: bool,
}

impl Vad {
    pub fn new() -> Self {
        Self { hangover: 0 }
    }

    /// Classify a buffer: whether to send it, and whether it's voiced.
    pub fn evaluate(&mut self, samples: &[f32]) -> VadDecision {
        let peak = samples.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
        let voiced = peak >= VAD_PEAK_THRESHOLD;
        if voiced {
            self.hangover = HANGOVER_BUFFERS;
            VadDecision { send: true, voiced: true }
        } else if self.hangover > 0 {
            self.hangover -= 1;
            VadDecision { send: true, voiced: false }
        } else {
            VadDecision { send: false, voiced: false }
        }
    }
}
