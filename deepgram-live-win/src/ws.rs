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

#[derive(Debug, Deserialize)]
struct DgEnvelope {
    #[serde(default)]
    #[serde(rename = "type")]
    msg_type: Option<String>,
    #[serde(default)]
    is_final: bool,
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
}

pub async fn run_deepgram(
    api_key: String,
    language: String,
    audio_rx: &mut mpsc::Receiver<Vec<f32>>,
) -> Result<(), Box<dyn Error>> {
    // Low-latency profile. Two key levers vs. the original config:
    //   1. `interim_results=true` — Deepgram emits transcripts AS THEY'RE
    //      forming, not only after `endpointing` triggers a final. The `?`
    //      lands in our hands the instant Deepgram inserts it, often before
    //      the speaker has finished the next breath. The downside is we
    //      receive the same growing sentence in many consecutive messages —
    //      `QuestionExtractor` already dedupes by exact string so the user
    //      sees each question once.
    //   2. `endpointing=10` (was 50) — even tighter silence-to-final window.
    //      With interim_results=true the user-perceived latency is dominated
    //      by interim cadence, not by endpointing; but lowering it also
    //      tightens the `speech_final` arrival for any code that uses that
    //      signal downstream.
    //   3. `utterance_end_ms=1000` — secondary finalization safeguard:
    //      forces utterance end after 1s of silence even if endpointing
    //      hasn't yet fired. Caps the worst-case tail.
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
         &endpointing=10\
         &utterance_end_ms=1000",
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
    let mut extractor = QuestionExtractor::new();
    let mut keepalive = tokio::time::interval(KEEPALIVE_INTERVAL);
    keepalive.tick().await; // discard immediate first tick
    let mut last_sent = tokio::time::Instant::now();

    loop {
        tokio::select! {
            // Outbound audio
            buf = audio_rx.recv() => {
                let Some(samples) = buf else {
                    eprintln!("[ws] audio channel closed");
                    break;
                };
                let decision = vad.evaluate(&samples);
                if decision.send {
                    let bytes = float_to_pcm16_le(&samples);
                    if let Err(e) = writer.send(Message::Binary(bytes)).await {
                        eprintln!("[ws] send error: {}", e);
                        break;
                    }
                    last_sent = tokio::time::Instant::now();
                }
                if decision.just_silenced {
                    // Speaker stopped — force Deepgram to finalize the pending
                    // interim so the live line commits to chips instead of
                    // hanging (we gate trailing silence, so endpointing alone
                    // would never fire).
                    if let Err(e) = writer
                        .send(Message::Text(r#"{"type":"Finalize"}"#.into()))
                        .await
                    {
                        eprintln!("[ws] finalize error: {}", e);
                        break;
                    }
                }
            }

            // Inbound transcripts
            msg = reader.next() => {
                let Some(msg) = msg else {
                    eprintln!("[ws] reader closed");
                    break;
                };
                match msg {
                    Ok(Message::Text(s)) => handle_text(&s, &mut extractor),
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

fn handle_text(s: &str, extractor: &mut QuestionExtractor) {
    let env: DgEnvelope = match serde_json::from_str(s) {
        Ok(e) => e,
        Err(_) => return,
    };

    // Only act on Results frames (Deepgram also sends Metadata,
    // SpeechStarted, UtteranceEnd — we ignore those for question detection).
    if let Some(t) = &env.msg_type {
        if t != "Results" {
            return;
        }
    }

    // We process BOTH interim and final transcripts. Interims give us the
    // earliest possible look at a `?` Deepgram has inserted; the dedupe
    // ring inside `QuestionExtractor` prevents the same question from being
    // emitted multiple times as the transcript refines toward final.
    //
    // `is_final` controls the heuristic gating: on interims we only emit
    // strict `?`-terminated sentences (so a growing transcript doesn't
    // emit "tell me", "tell me about", "tell me about your" as N questions
    // before settling). On finals we additionally apply the expanded
    // EN/ES/ES-AR heuristic that catches indirect/intent-form questions.
    let is_final = env.is_final;
    let Some(channel) = env.channel else { return };
    let Some(alt) = channel.alternatives.into_iter().next() else {
        return;
    };
    let transcript = alt.transcript.trim();
    if transcript.is_empty() {
        return;
    }

    // Pick a speaker — first word with a speaker tag, else 0.
    let speaker = alt
        .words
        .iter()
        .find_map(|w| w.speaker)
        .unwrap_or(0);

    // Live line — instant feedback so a long monologue shows text immediately
    // instead of waiting for `is_final` (which Deepgram holds until a pause).
    // The UI renders this as an in-place updating line, then clears it when
    // the utterance finalizes and the sentences commit as chips.
    if !is_final {
        emit_event(&json!({ "type": "live", "speaker": speaker, "text": transcript }));
    } else {
        emit_event(&json!({ "type": "live", "speaker": speaker, "text": "" }));
    }

    // Per-sentence routing: each sentence goes to exactly one lane (question
    // or block) — shared dedup means the two streams never collide on the same
    // content. Interim only commits obvious `?` questions early; the rest is
    // covered by the live line until `is_final`.
    for item in extractor.classify_new(transcript, is_final) {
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
