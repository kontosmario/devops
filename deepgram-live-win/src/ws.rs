// Deepgram WebSocket client. Connects to nova-3, streams 16 kHz mono PCM as
// linear16, parses Results frames, runs question extraction on every is_final
// transcript, and prints `{"type":"question",...}` JSON lines to stdout — the
// exact protocol the parent Tauri process consumes (see Swift sidecar
// deepgram-live/main.swift lines 234, 102-239).
//
// Simplification vs. the Swift sidecar: this spike uses a SINGLE WebSocket
// for system loopback audio. Mic capture has its channel plumbed through but
// is not connected to a second WS yet — see TODO in main.rs.

use crate::questions::QuestionExtractor;
use crate::vad::Vad;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use std::error::Error;
use std::io::Write;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);

// Silence watchdog: after this long without VOICED audio, force a Finalize so
// any dangling interim commits instead of hanging in the live box. endpointing
// (300ms) + UtteranceEnd (1s) handle normal pauses; this backstops the case
// where we've gated the trailing silence and Deepgram never gets enough audio
// to fire them on the last words.
const SILENCE_FINALIZE: Duration = Duration::from_millis(1500);
const WATCHDOG_TICK: Duration = Duration::from_millis(500);

#[derive(Debug, Deserialize)]
struct DgEnvelope {
    #[serde(default)]
    #[serde(rename = "type")]
    msg_type: Option<String>,
    #[serde(default)]
    is_final: bool,
    #[serde(default)]
    speech_final: bool,
    #[serde(default)]
    channel: Option<DgChannel>,
}

#[derive(Debug, Deserialize)]
struct DgChannel {
    #[serde(default)]
    alternatives: Vec<DgAlternative>,
}

#[derive(Debug, Deserialize)]
struct DgAlternative {
    #[serde(default)]
    transcript: String,
    #[serde(default)]
    words: Vec<DgWord>,
}

#[derive(Debug, Deserialize)]
struct DgWord {
    #[serde(default)]
    speaker: Option<i64>,
    #[serde(default)]
    word: String,
    #[serde(default)]
    punctuated_word: Option<String>,
}

pub async fn run_deepgram(
    api_key: String,
    language: String,
    audio_rx: &mut mpsc::Receiver<Vec<f32>>,
) -> Result<(), Box<dyn Error>> {
    // Natural-boundary profile. We let Deepgram decide turn boundaries
    // instead of forcing them client-side:
    //   - `interim_results=true` drives the in-place live line and is required
    //     by utterance_end_ms. We no longer commit chips on interims — they
    //     only update the live preview; chips commit when the turn ends.
    //   - `endpointing=300` (was 10ms) — Deepgram's natural default. 10ms
    //     finalized on every micro-pause between words, which chopped the
    //     transcript line-by-line. 300ms waits for a real sentence pause
    //     before raising speech_final.
    //   - `utterance_end_ms=1000` → {"type":"UtteranceEnd"} after a 1s gap
    //     between words = "speaker stopped for a prudent moment", and the
    //     backstop that commits a turn if speech_final never fired.
    //   - `vad_events=true` → {"type":"SpeechStarted"} native onset.
    let url = format!(
        "wss://api.deepgram.com/v1/listen\
         ?model=nova-3\
         &language={}\
         &smart_format=true\
         &punctuate=true\
         &diarize=true\
         &interim_results=true\
         &encoding=linear16\
         &sample_rate=16000\
         &channels=1\
         &endpointing=300\
         &utterance_end_ms=1000\
         &vad_events=true",
        urlencoding(&language)
    );

    emit_status("ws_connecting", &format!("url={}", url));

    let mut request = url.into_client_request()?;
    request
        .headers_mut()
        .insert("Authorization", format!("Token {}", api_key).parse()?);

    let (ws_stream, _resp) = tokio_tungstenite::connect_async(request).await?;
    emit_status("ws_open", "model=nova-3");
    let (mut writer, mut reader) = ws_stream.split();

    let mut vad = Vad::new();
    let mut state = TurnState::new();
    let mut keepalive = tokio::time::interval(KEEPALIVE_INTERVAL);
    keepalive.tick().await; // discard immediate first tick
    let mut watchdog = tokio::time::interval(WATCHDOG_TICK);
    watchdog.tick().await; // discard immediate first tick
    let mut last_sent = tokio::time::Instant::now();
    let mut last_voiced = tokio::time::Instant::now();
    let mut finalized_for_silence = false;

    loop {
        tokio::select! {
            // Outbound audio
            buf = audio_rx.recv() => {
                let Some(samples) = buf else {
                    eprintln!("[ws] audio channel closed");
                    break;
                };
                let decision = vad.evaluate(&samples);
                if decision.voiced {
                    // Voice resumed — reset the silence watchdog so it can fire
                    // again on the NEXT silent stretch.
                    last_voiced = tokio::time::Instant::now();
                    finalized_for_silence = false;
                }
                if decision.send {
                    let bytes = float_to_pcm16_le(&samples);
                    if let Err(e) = writer.send(Message::Binary(bytes)).await {
                        eprintln!("[ws] send error: {}", e);
                        break;
                    }
                    last_sent = tokio::time::Instant::now();
                }
            }

            // Inbound transcripts
            msg = reader.next() => {
                let Some(msg) = msg else {
                    eprintln!("[ws] reader closed");
                    break;
                };
                match msg {
                    Ok(Message::Text(s)) => handle_text(&s, &mut state),
                    Ok(Message::Binary(_)) => {}
                    Ok(Message::Close(c)) => {
                        emit_status("ws_closed", &format!("frame={:?}", c));
                        break;
                    }
                    Ok(_) => {}
                    Err(e) => {
                        eprintln!("[ws] receive error: {}", e);
                        break;
                    }
                }
            }

            // Silence watchdog — force a Finalize once per silent stretch so a
            // dangling interim commits to the teleprompter instead of hanging.
            _ = watchdog.tick() => {
                if !finalized_for_silence && last_voiced.elapsed() >= SILENCE_FINALIZE {
                    finalized_for_silence = true;
                    if let Err(e) = writer
                        .send(Message::Text(r#"{"type":"Finalize"}"#.into()))
                        .await
                    {
                        eprintln!("[ws] finalize error: {}", e);
                        break;
                    }
                }
            }

            // Keepalive — only if we haven't sent audio recently
            _ = keepalive.tick() => {
                if last_sent.elapsed() >= KEEPALIVE_INTERVAL {
                    let keepalive_msg = r#"{"type":"KeepAlive"}"#;
                    if let Err(e) = writer.send(Message::Text(keepalive_msg.into())).await {
                        eprintln!("[ws] keepalive error: {}", e);
                        break;
                    }
                }
            }
        }
    }

    Ok(())
}

/// Per-connection turn state: the accumulating buffer for the current
/// utterance, the last speaker seen (so UtteranceEnd — which carries no
/// transcript — can attribute the turn), and the dedupe-backed classifier.
struct TurnState {
    buffer: String,
    last_speaker: i64,
    extractor: QuestionExtractor,
}

impl TurnState {
    fn new() -> Self {
        Self {
            buffer: String::new(),
            last_speaker: 0,
            extractor: QuestionExtractor::new(),
        }
    }
}

/// Join the buffer with a new fragment using a single separating space.
fn join_turn(buffer: &str, fragment: &str) -> String {
    if buffer.is_empty() {
        fragment.to_string()
    } else if fragment.is_empty() {
        buffer.to_string()
    } else {
        format!("{} {}", buffer, fragment)
    }
}

fn handle_text(s: &str, state: &mut TurnState) {
    let env: DgEnvelope = match serde_json::from_str(s) {
        Ok(e) => e,
        Err(_) => return,
    };

    match env.msg_type.as_deref() {
        // UtteranceEnd: gap > utterance_end_ms between words — the speaker
        // paused long enough that the turn is complete. Our "speaker stopped
        // for a prudent moment" boundary and the backstop if speech_final
        // never fired (e.g. the VAD gated the trailing silence first).
        Some("UtteranceEnd") => {
            flush_turn(state);
            return;
        }
        // SpeechStarted: native VAD onset (vad_events=true). Telemetry only.
        Some("SpeechStarted") => {
            emit_status("speech_started", "");
            return;
        }
        Some("Results") | None => {}
        // Metadata and any other control frames.
        Some(_) => return,
    }

    // interim_results=true → both refining interims (is_final false) and
    // locked segments (is_final true). speech_final marks the segment where
    // endpointing fired on a real pause = end of utterance.
    let is_final = env.is_final;
    let speech_final = env.speech_final;
    let Some(channel) = env.channel else { return };
    let Some(alt) = channel.alternatives.into_iter().next() else {
        return;
    };
    let transcript = alt.transcript.trim().to_string();

    // Segment speaker — first tagged word, falling back to the current buffer's
    // speaker so an untagged interim doesn't reset attribution.
    let seg_speaker = alt
        .words
        .iter()
        .find_map(|w| w.speaker)
        .unwrap_or(state.last_speaker);

    if !is_final {
        // Interim: live preview only (buffered fragment + refining tail). No
        // chips here — interims are unstable and would re-emit as they refine.
        if !transcript.is_empty() {
            let preview = join_turn(&state.buffer, &transcript);
            emit_event(
                &json!({ "type": "live", "speaker": seg_speaker, "text": preview }),
            );
        }
        return;
    }

    // is_final: diarization can place words from MORE THAN ONE speaker in a
    // single segment, so split it into per-speaker runs (consecutive
    // same-speaker words) and process each as its own turn. A speaker change
    // flushes the prior speaker's buffer before the new voice is mixed in —
    // that's what cuts the paragraph at the right place when two+ people talk.
    let runs = speaker_runs(&alt.words, state.last_speaker);
    if runs.is_empty() {
        if !transcript.is_empty() {
            append_run(state, seg_speaker, &transcript);
        }
    } else {
        for (sp, text) in runs {
            append_run(state, sp, &text);
        }
    }

    if speech_final {
        // Natural end of utterance — flush everything, fragment included.
        flush_turn(state);
        return;
    }
    // Keep the live line reflecting the last speaker's trailing fragment.
    emit_event(&json!({ "type": "live", "speaker": state.last_speaker, "text": state.buffer }));
}

/// Group a segment's words into consecutive same-speaker runs, rebuilding
/// readable text from `punctuated_word` (falls back to `word`). Recovers the
/// per-speaker boundaries that the joined `transcript` string flattens away.
fn speaker_runs(words: &[DgWord], fallback_speaker: i64) -> Vec<(i64, String)> {
    let mut runs: Vec<(i64, String)> = Vec::new();
    for w in words {
        let sp = w.speaker.unwrap_or(fallback_speaker);
        let token = w.punctuated_word.as_deref().unwrap_or(&w.word);
        if token.is_empty() {
            continue;
        }
        if let Some(last) = runs.last_mut() {
            if last.0 == sp {
                last.1.push(' ');
                last.1.push_str(token);
                continue;
            }
        }
        runs.push((sp, token.to_string()));
    }
    runs
}

/// Append one speaker's run to the buffer. If the speaker changed, flush the
/// previous speaker's turn first, then commit any complete sentences for this
/// speaker incrementally.
fn append_run(state: &mut TurnState, sp: i64, text: &str) {
    if sp != state.last_speaker && !state.buffer.is_empty() {
        flush_turn(state);
    }
    state.last_speaker = sp;
    state.buffer = join_turn(&state.buffer, text);
    let speaker = state.last_speaker;
    let (items, trailing) = state.extractor.take_complete(&state.buffer);
    for item in items {
        let kind = if item.is_question { "question" } else { "block" };
        emit_event(&json!({ "type": kind, "speaker": speaker, "text": item.text }));
    }
    state.buffer = trailing;
}

/// Flush the whole buffer (complete sentences + trailing fragment) as chips,
/// clear the live line, and reset. Called at end-of-turn (speech_final /
/// UtteranceEnd) and on speaker change.
fn flush_turn(state: &mut TurnState) {
    let speaker = state.last_speaker;
    let turn = std::mem::take(&mut state.buffer);
    // Clear the live line — the committed sentences take over.
    emit_event(&json!({ "type": "live", "speaker": speaker, "text": "" }));
    for item in state.extractor.flush(&turn) {
        let kind = if item.is_question { "question" } else { "block" };
        emit_event(&json!({ "type": kind, "speaker": speaker, "text": item.text }));
    }
}

fn emit_event(value: &serde_json::Value) {
    if let Ok(s) = serde_json::to_string(value) {
        println!("{}", s);
        // Rust does NOT auto-flush stdout when it's a pipe child of the Tauri
        // parent — force a flush after every event.
        let _ = std::io::stdout().flush();
    }
}

fn emit_status(event: &str, details: &str) {
    let line = json!({ "type": "status", "event": event, "details": details });
    if let Ok(s) = serde_json::to_string(&line) {
        println!("{}", s);
        let _ = std::io::stdout().flush();
    }
}

/// Emits a structured reconnect notice the parent app can surface to the UI
/// (`{type: "status", event: "ws_reconnecting", ...}`). Separate from
/// `emit_status` because `main.rs` lives outside this module.
pub fn emit_reconnect_status(backoff_secs: u64, attempt: u32) {
    let line = json!({
        "type": "status",
        "event": "ws_reconnecting",
        "backoff_secs": backoff_secs,
        "attempt": attempt
    });
    if let Ok(s) = serde_json::to_string(&line) {
        println!("{}", s);
        let _ = std::io::stdout().flush();
    }
}

fn float_to_pcm16_le(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for s in samples {
        let clipped = s.clamp(-1.0, 1.0);
        let v = (clipped * 32767.0) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Minimal URL-encoder for the language query param (avoids pulling a crate
/// for one safe value like "multi" / "es" / "en"). Encodes anything outside
/// `[A-Za-z0-9._~-]` as %HH.
fn urlencoding(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '~' || c == '-' {
            out.push(c);
        } else {
            let mut buf = [0_u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{:02X}", b));
            }
        }
    }
    out
}
