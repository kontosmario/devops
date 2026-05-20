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

/// Number of post-voice buffers to keep sending. Tightened from 15 (~1.5s)
/// to 5 (~500ms) — the original 1.5s tail was a major source of perceived
/// latency: while the hangover keeps "silence" flowing, Deepgram's
/// `endpointing` clock can't fire to finalize the utterance. 500ms is still
/// long enough to capture trailing phonemes of slow speakers (a typical
/// English word tail is 200-300ms; Spanish is similar) without padding the
/// utterance into Deepgram's VAD blind spot.
pub const HANGOVER_BUFFERS: usize = 5;

pub struct Vad {
    hangover: usize,
}

/// Per-buffer VAD decision.
pub struct VadDecision {
    /// Send this buffer's audio to Deepgram.
    pub send: bool,
    /// This buffer is the voiced→silence edge (hangover just hit 0). The
    /// caller should send Deepgram a `{"type":"Finalize"}` so the pending
    /// interim is finalized immediately — otherwise, because we gate the
    /// trailing silence, Deepgram's `endpointing` clock never sees the pause
    /// and the utterance hangs forever (live line stuck, no chip committed).
    pub just_silenced: bool,
}

impl Vad {
    pub fn new() -> Self {
        Self { hangover: 0 }
    }

    /// Classify a buffer: whether to send it, and whether it's the trailing
    /// edge where we should force a Deepgram finalize.
    pub fn evaluate(&mut self, samples: &[f32]) -> VadDecision {
        let peak = samples.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
        let voiced = peak >= VAD_PEAK_THRESHOLD;
        if voiced {
            self.hangover = HANGOVER_BUFFERS;
            VadDecision { send: true, just_silenced: false }
        } else if self.hangover > 0 {
            self.hangover -= 1;
            // Edge fires exactly once per utterance: the last hangover buffer.
            VadDecision { send: true, just_silenced: self.hangover == 0 }
        } else {
            VadDecision { send: false, just_silenced: false }
        }
    }
}
