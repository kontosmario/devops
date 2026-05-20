// deepgram-live-win: Windows port of the Swift sidecar at
// /Users/mario/apps/devops-spike/deepgram-live/main.swift.
//
// Captures system audio via WASAPI loopback (cpal) + mic input, streams them
// to Deepgram nova-3, and emits `{"type":"question",...}` JSON lines on stdout
// for the parent Tauri process to consume.
//
// Run:
//   DEEPGRAM_API_KEY=xxx ./DeepgramLive.exe --language multi

mod audio;
mod questions;
mod vad;
mod ws;

use tokio::sync::mpsc;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Parse args: --language <multi|es|en>, default "multi".
    let args: Vec<String> = std::env::args().collect();
    let language = args
        .iter()
        .position(|a| a == "--language")
        .and_then(|i| args.get(i + 1))
        .cloned()
        .unwrap_or_else(|| "multi".to_string());

    // Read API key from env (same contract as the Swift sidecar).
    let api_key = match std::env::var("DEEPGRAM_API_KEY") {
        Ok(k) if !k.is_empty() => k,
        _ => {
            eprintln!("ERROR: DEEPGRAM_API_KEY environment variable is not set.");
            eprintln!(
                "Sign up at https://console.deepgram.com (free $200, no card) and \
                 set DEEPGRAM_API_KEY=..."
            );
            std::process::exit(2);
        }
    };

    eprintln!(
        "[main] deepgram-live-win running. language={} (capture system audio + watch for questions)",
        language
    );

    // Audio → WS channels. system_tx is wired to the Deepgram WebSocket;
    // mic_tx is plumbed but not yet connected to a second WS (see TODO in
    // ws.rs).
    let (system_tx, system_rx) = mpsc::channel::<Vec<f32>>(64);
    let (mic_tx, _mic_rx) = mpsc::channel::<Vec<f32>>(64);

    let _capture = audio::start(system_tx, mic_tx)?;

    // Spawn a stub task that drains mic_rx so the channel doesn't back-pressure
    // the cpal callback once the mic device is open. When we add the second
    // WS, replace this with a real ws::run_deepgram_mic(...) call.
    // (No need — `_mic_rx` will simply not be polled, and audio.rs uses
    // `try_send`, so a full channel just drops mic buffers silently. That's
    // the intended spike behavior.)

    // Auto-reconnect loop. A single `run_deepgram` invocation exits on any
    // ws error, server-side close, or transient network blip — without a
    // retry the parent app sees `listen:state {active:false}` and LSTN turns
    // off silently. We loop with exponential backoff so a normal disconnect
    // (Deepgram session limits, residential ISP NAT timeout, brief wifi
    // drop) auto-recovers without user intervention.
    //
    // SIGTERM/Ctrl-C breaks the loop cleanly — the supervisor in the parent
    // Tauri app uses `child.kill()` to stop LSTN, which fires SIGTERM here.
    let mut audio_rx = system_rx;
    let mut attempt: u32 = 0;
    loop {
        let session_start = tokio::time::Instant::now();
        let ws_fut = ws::run_deepgram(api_key.clone(), language.clone(), &mut audio_rx);
        tokio::select! {
            res = ws_fut => {
                match res {
                    Ok(()) => eprintln!("[main] ws session ended"),
                    Err(e) => eprintln!("[main] ws session error: {e}"),
                }
            }
            _ = tokio::signal::ctrl_c() => {
                eprintln!("[main] Ctrl-C — stopping");
                break;
            }
        }
        // Reset backoff after a stable session — a successful long run means
        // the prior disconnect was transient, not a fast-loop misconfiguration.
        if session_start.elapsed().as_secs() >= 60 {
            attempt = 0;
        }
        // Exponential backoff: 1, 2, 4, 8, 16, 30s capped.
        let backoff_secs: u64 = match attempt {
            0 => 1,
            1 => 2,
            2 => 4,
            3 => 8,
            4 => 16,
            _ => 30,
        };
        attempt = attempt.saturating_add(1);
        eprintln!(
            "[main] reconnecting in {}s (attempt #{})…",
            backoff_secs, attempt
        );
        ws::emit_reconnect_status(backoff_secs, attempt);
        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_secs(backoff_secs)) => {}
            _ = tokio::signal::ctrl_c() => {
                eprintln!("[main] Ctrl-C during backoff — stopping");
                break;
            }
        }
    }

    Ok(())
}
