# deepgram-live-win

Windows port of the Swift Deepgram sidecar in `../deepgram-live/`.

Captures Windows system audio via WASAPI loopback (cpal opens an INPUT stream
on the default OUTPUT device — that automatically uses loopback on Windows)
and streams it to Deepgram nova-3 over WebSocket. Detects sentences ending in
`?` and emits one JSON line per question on stdout for the Tauri parent to
parse.

## Run (dev)

```powershell
$env:DEEPGRAM_API_KEY = "your-key-here"
cargo run --release -- --language multi
```

Supported `--language` values: `multi` (default), `en`, `es`, etc. — anything
Deepgram nova-3 accepts.

## Output protocol

Stdout, one JSON object per line — matches the Swift sidecar so
`src-tauri/src/listen/mod.rs` consumes it unchanged:

```json
{"type":"status","event":"ws_open","details":"model=nova-3"}
{"type":"question","text":"How are you doing today?","speaker":0}
```

Stderr carries human-readable diagnostics (device names, sample rates,
WebSocket errors). The parent process can ignore stderr or pipe it to a log.

## Build artifact

The binary is named `DeepgramLive.exe` (not `deepgram-live-win.exe`) so the
Tauri sidecar resolver finds it as `binaries/DeepgramLive-{target-triple}.exe`.

## Status

Spike-1: only the system-audio (loopback) WebSocket is wired. Mic capture
opens the device but its samples are dropped — adding a second Deepgram WS
for the mic is a one-channel-plumbing change away (see TODO in `src/ws.rs`).
