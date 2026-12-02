// deepgram-live: capture system audio output via ScreenCaptureKit and stream
// it to Deepgram's WebSocket API for real-time transcription. Unlike Groq
// (chunked HTTP), Deepgram emits interim word-by-word transcripts as you
// speak — that's the whole point of using it.
//
// Permission required: Screen Recording (TCC). macOS prompts on first run.
// Required env var: DEEPGRAM_API_KEY (https://console.deepgram.com — $200 free).

import Foundation
import ScreenCaptureKit
import AVFoundation
import CoreMedia
import CoreGraphics

// Force line-buffered output so transcripts appear in /tmp/deepgram-live.log
// as soon as they're printed.
setvbuf(stdout, nil, _IOLBF, 0)
setvbuf(stderr, nil, _IOLBF, 0)

// Emit a machine-readable JSON Lines event on stdout. Each call writes a single
// JSON object followed by `\n` — designed for the parent Tauri process to parse.
func emit(_ obj: [String: Any]) {
    guard let data = try? JSONSerialization.data(withJSONObject: obj),
          let s = String(data: data, encoding: .utf8) else { return }
    print(s)
}

// MARK: - Config

let sampleRate: Int = 16000
let language: String = {
    let args = CommandLine.arguments
    if let idx = args.firstIndex(of: "--language"), idx + 1 < args.count {
        return args[idx + 1]
    }
    return "multi"
}()
let model: String = "nova-3"         // current Deepgram flagship, multi-language

// Client-side voice activity detection. Audio below this peak is treated as
// silence and NOT sent to Deepgram. Trade-off: lower threshold = more audio
// sent (slightly higher Deepgram billing) but tighter capture of quiet
// onsets/tails. Hangover keeps sending after voice ends so trailing phonemes
// aren't clipped — but must be kept short (~500ms) because while audio is
// flowing, Deepgram's `endpointing` clock can't fire to finalize. With these
// tighter values the perceived "speaker stopped → question on screen" lag
// drops from ~1.7s to ~300-500ms.
let vadPeakThreshold: Float = 0.005   // -46 dBFS — capture quieter speech
// Hangover keeps streaming audio for a moment AFTER voice drops so trailing
// phonemes aren't clipped AND — critically — so Deepgram receives enough
// trailing silence (~800ms) for its `endpointing` clock (300ms) to fire
// speech_final on the pause. Must stay > endpointing or the gate cuts the
// silence before Deepgram can detect the sentence end. SCK ~100ms buffers.
let hangoverBuffers: Int = 8          // ~800ms tail > 300ms endpointing

// Keepalive cadence. Deepgram closes idle WS after ~10s without data. If our
// VAD is gating everything as silence, push `{"type":"KeepAlive"}` to keep the
// session warm without sending audio.
let keepAliveInterval: TimeInterval = 5.0

// Silence watchdog. After this many seconds without VOICED audio, force a
// Deepgram `Finalize` so any dangling interim commits to the teleprompter
// instead of hanging in the live box. endpointing (300ms) + UtteranceEnd (1s)
// handle normal pauses; this is the backstop for when we've gated the trailing
// silence and Deepgram never gets enough audio to fire them on the last words.
// 1.5s reads as "the speaker has clearly stopped" without cutting natural
// pauses, and only affects the trailing fragment (most text commits earlier
// via endpointing), so the latency is rarely felt.
let silenceFinalizeSeconds: TimeInterval = 1.5
// How often the watchdog/keepalive timer ticks. Must be finer than the silence
// threshold so the Finalize fires close to the 1.5s mark.
let watchdogTickInterval: TimeInterval = 0.5

let dgKey: String = {
    guard let v = ProcessInfo.processInfo.environment["DEEPGRAM_API_KEY"], !v.isEmpty else {
        fputs("ERROR: DEEPGRAM_API_KEY environment variable is not set.\n", stderr)
        fputs("Sign up at https://console.deepgram.com (free $200, no card) and export DEEPGRAM_API_KEY=...\n", stderr)
        exit(2)
    }
    return v
}()

// MARK: - Sentence splitting
//
// Question detection is no longer heuristic. A committed utterance is split
// into sentences and each is classified purely by Deepgram's own punctuation:
// a sentence is a question iff it contains `?` (smart_format + punctuate add
// it, including Spanish `¿…?`). The previous ~650-line WH/aux/indirect
// dictionary (EN/ES/voseo) was removed in favour of this native signal.

/// Split into sentences by `.`, `?`, `!`. Each sentence includes its
/// trailing terminator. Trailing fragment without terminator is returned
/// separately to the caller.
func splitSentences(_ turn: String) -> (sentences: [String], trailing: String) {
    var sentences: [String] = []
    var current = ""
    let terminators: Set<Character> = [".", "?", "!"]
    for ch in turn {
        current.append(ch)
        if terminators.contains(ch) {
            sentences.append(current)
            current = ""
        }
    }
    let trailing = current.trimmingCharacters(in: .whitespacesAndNewlines)
    return (sentences, trailing)
}

/// Normalize for dedupe: lowercase, strip trailing `(?)`, strip
/// leading/trailing whitespace AND punctuation (Spanish openers included),
/// collapse internal whitespace.
func dedupeKey(_ q: String) -> String {
    var lowered = q.lowercased()
    if lowered.hasSuffix(" (?)") {
        lowered.removeLast(4)
    }
    let punctSet: Set<Character> = ["?", "!", ".", "¿", "¡", ",", " ", "\t", "\n"]
    let trimmed = String(
        lowered.drop(while: { punctSet.contains($0) })
            .reversed()
            .drop(while: { punctSet.contains($0) })
            .reversed()
    )
    return trimmed.split(separator: " ", omittingEmptySubsequences: true)
        .joined(separator: " ")
}

// MARK: - Deepgram WebSocket client

final class DeepgramClient: NSObject, URLSessionWebSocketDelegate {
    private var task: URLSessionWebSocketTask?
    private var session: URLSession?
    private var isOpen = false
    private var pendingAudio: [Data] = []
    private let queue = DispatchQueue(label: "deepgram.client")
    private var reconnectAttempts = 0
    // Holds the unfinished trailing fragment of the current turn. Complete
    // sentences are emitted incrementally as is_final segments lock; only the
    // not-yet-terminated tail stays here until the next segment or end-of-turn.
    private var utteranceBuffer: String = ""
    // Last speaker seen on a Results message — used to attribute the turn on
    // UtteranceEnd, which carries no transcript/speaker of its own.
    private var lastSpeaker: Int = 0
    // Dedupe ring — guards against a turn committing twice (e.g. speech_final
    // and UtteranceEnd both firing). Case- and punctuation-insensitive via
    // `dedupeKey` so smart_format reformatting doesn't defeat it.
    private var questionCountBySpeaker: [Int: Int] = [:]
    private var emittedQuestions: [String] = []  // FIFO of dedupe keys, cap 50
    private let emittedQuestionsCap = 50

    func connect() {
        var components = URLComponents(string: "wss://api.deepgram.com/v1/listen")!
        components.queryItems = [
            URLQueryItem(name: "model", value: model),
            URLQueryItem(name: "language", value: language),
            URLQueryItem(name: "encoding", value: "linear16"),
            URLQueryItem(name: "sample_rate", value: "\(sampleRate)"),
            URLQueryItem(name: "channels", value: "1"),
            // interim_results=true drives the in-place live line AND is
            // required by utterance_end_ms. We no longer commit chips on
            // interims — they only update the live preview; chips commit once
            // the turn ends (speech_final / UtteranceEnd).
            URLQueryItem(name: "interim_results", value: "true"),
            URLQueryItem(name: "diarize", value: "true"),
            // smart_format + punctuate are now our ONLY question signal: a
            // sentence is a question iff Deepgram punctuated it with `?`.
            URLQueryItem(name: "punctuate", value: "true"),
            URLQueryItem(name: "smart_format", value: "true"),
            // 300ms = Deepgram's natural default. The previous 10ms finalized
            // on every micro-pause between words, which is what chopped the
            // transcript line-by-line. 300ms waits for a real sentence pause
            // before raising speech_final. Bump higher (400-500) if the
            // speaker pauses a lot mid-sentence.
            URLQueryItem(name: "endpointing", value: "300"),
            // Independent end-of-turn signal: after a 1s gap between words
            // Deepgram sends an {"type":"UtteranceEnd"} message. This is our
            // "speaker has stopped for a prudent moment" boundary and the
            // backstop that commits a turn if speech_final never fires.
            URLQueryItem(name: "utterance_end_ms", value: "1000"),
            // Native VAD onset — {"type":"SpeechStarted"} when the speaker
            // begins. Surfaced as a status event for debugging/telemetry.
            URLQueryItem(name: "vad_events", value: "true"),
        ]
        var req = URLRequest(url: components.url!)
        req.setValue("Token \(dgKey)", forHTTPHeaderField: "Authorization")

        let config = URLSessionConfiguration.default
        config.timeoutIntervalForRequest = 30
        session = URLSession(configuration: config, delegate: self, delegateQueue: nil)
        task = session?.webSocketTask(with: req)
        task?.resume()
        receiveLoop()
    }

    private func receiveLoop() {
        task?.receive { [weak self] result in
            guard let self = self else { return }
            switch result {
            case .failure(let err):
                emit(["type": "error", "message": "ws receive: \(err.localizedDescription)"])
                self.scheduleReconnect()
            case .success(let msg):
                switch msg {
                case .string(let s):
                    self.handleMessage(s)
                case .data(let d):
                    if let s = String(data: d, encoding: .utf8) {
                        self.handleMessage(s)
                    }
                @unknown default:
                    break
                }
                self.receiveLoop()
            }
        }
    }

    private func scheduleReconnect() {
        queue.async {
            self.isOpen = false
            self.reconnectAttempts += 1
            let delay = min(Double(self.reconnectAttempts), 5.0)
            emit(["type": "status", "event": "ws_reconnecting",
                  "details": "delay=\(delay) attempt=\(self.reconnectAttempts)"])
            DispatchQueue.global().asyncAfter(deadline: .now() + delay) { [weak self] in
                self?.connect()
            }
        }
    }

    private func handleMessage(_ json: String) {
        guard let data = json.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { return }

        let msgType = obj["type"] as? String ?? ""

        // UtteranceEnd: Deepgram saw a gap > utterance_end_ms between words —
        // the speaker has paused long enough that the turn is complete. This
        // is our "speaker stopped for a prudent moment" boundary, and the
        // backstop that commits a turn if speech_final never fired (e.g. the
        // VAD gated the trailing silence before endpointing's clock could run).
        if msgType == "UtteranceEnd" {
            flushBuffer()
            return
        }
        // SpeechStarted: native VAD onset (vad_events=true). Surfaced for
        // telemetry; the live line already conveys "speaker is talking".
        if msgType == "SpeechStarted" {
            emit(["type": "status", "event": "speech_started"])
            return
        }
        if msgType != "Results" { return }

        // interim_results=true → we receive both refining interims (is_final
        // false) and locked segments (is_final true). speech_final marks the
        // segment where endpointing fired on a real pause = end of utterance.
        let isFinal = obj["is_final"] as? Bool ?? false
        let speechFinal = obj["speech_final"] as? Bool ?? false

        let channel = obj["channel"] as? [String: Any]
        let alternatives = channel?["alternatives"] as? [[String: Any]]
        guard let alt = alternatives?.first else { return }
        let transcript = (alt["transcript"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""

        // Segment speaker — first tagged word, falling back to the current
        // buffer's speaker so an untagged interim doesn't reset attribution.
        let words = alt["words"] as? [[String: Any]] ?? []
        let segSpeaker = words.compactMap { $0["speaker"] as? Int }.first ?? lastSpeaker

        if !isFinal {
            // Interim: live preview only (buffered fragment + refining tail).
            // No chips here — interims are unstable and would re-emit as they
            // refine.
            if !transcript.isEmpty {
                emit(["type": "live", "speaker": segSpeaker,
                      "text": joinTurn(utteranceBuffer, transcript)])
            }
            return
        }

        // is_final: this segment is locked. Diarization can place words from
        // MORE THAN ONE speaker in a single segment, so we split it into
        // per-speaker runs (consecutive same-speaker words) and process each as
        // its own turn. A speaker change flushes the prior speaker's buffer
        // before the new voice is mixed in — that's what cuts the paragraph at
        // the right place when two or more people talk.
        let runs = speakerRuns(words)
        if runs.isEmpty {
            // No word-level speaker tags (rare) — treat the whole segment as
            // one run under the segment speaker.
            if !transcript.isEmpty { appendRun(speaker: segSpeaker, text: transcript) }
        } else {
            for run in runs { appendRun(speaker: run.speaker, text: run.text) }
        }

        if speechFinal {
            // Natural end of utterance — flush everything, fragment included.
            flushBuffer()
            return
        }
        // Keep the live line reflecting the last speaker's trailing fragment.
        emit(["type": "live", "speaker": lastSpeaker, "text": utteranceBuffer])
    }

    /// Group a segment's words into consecutive same-speaker runs, rebuilding
    /// readable text from `punctuated_word` (falls back to `word`). This is how
    /// we recover per-speaker boundaries that the joined `transcript` string
    /// flattens away.
    private func speakerRuns(_ words: [[String: Any]]) -> [(speaker: Int, text: String)] {
        var runs: [(speaker: Int, text: String)] = []
        for w in words {
            let sp = w["speaker"] as? Int ?? lastSpeaker
            let token = (w["punctuated_word"] as? String) ?? (w["word"] as? String) ?? ""
            if token.isEmpty { continue }
            if !runs.isEmpty && runs[runs.count - 1].speaker == sp {
                runs[runs.count - 1].text += " " + token
            } else {
                runs.append((speaker: sp, text: token))
            }
        }
        return runs
    }

    /// Append one speaker's run to the buffer. If the speaker changed, flush
    /// the previous speaker's turn first, then commit any complete sentences
    /// for this speaker incrementally.
    private func appendRun(speaker sp: Int, text: String) {
        if sp != lastSpeaker && !utteranceBuffer.isEmpty {
            flushBuffer()
        }
        lastSpeaker = sp
        utteranceBuffer = joinTurn(utteranceBuffer, text)
        emitCompleteSentences(speaker: lastSpeaker)
    }

    /// Join two turn fragments with a single separating space.
    private func joinTurn(_ a: String, _ b: String) -> String {
        if a.isEmpty { return b }
        if b.isEmpty { return a }
        return a + " " + b
    }

    /// Emit every COMPLETE (terminator-ended) sentence in the buffer as a chip
    /// and retain the trailing unfinished fragment for the next segment.
    private func emitCompleteSentences(speaker sp: Int) {
        let (sentences, trailing) = splitSentences(utteranceBuffer)
        for raw in sentences { emitSentence(raw, speaker: sp) }
        utteranceBuffer = trailing
    }

    /// Flush the whole buffer (complete sentences + trailing fragment) as
    /// chips, clear the live line, and reset. Called at end-of-turn
    /// (speech_final / UtteranceEnd) and on speaker change.
    private func flushBuffer() {
        let sp = lastSpeaker
        let turn = utteranceBuffer
        utteranceBuffer = ""
        emit(["type": "live", "speaker": sp, "text": ""])
        let (sentences, trailing) = splitSentences(turn)
        for raw in sentences { emitSentence(raw, speaker: sp) }
        if !trailing.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            emitSentence(trailing, speaker: sp)
        }
    }

    /// Classify one sentence (question iff it contains `?`, else block),
    /// dedupe, and emit. Classification is purely Deepgram's punctuation.
    private func emitSentence(_ raw: String, speaker sp: Int) {
        let s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if s.count <= 1 { return }
        let key = dedupeKey(s)
        if key.isEmpty || emittedQuestions.contains(key) { return }
        emittedQuestions.append(key)
        if emittedQuestions.count > emittedQuestionsCap {
            emittedQuestions.removeFirst()
        }
        if s.contains("?") {
            questionCountBySpeaker[sp, default: 0] += 1
            let count = questionCountBySpeaker[sp] ?? 0
            emit(["type": "question", "speaker": sp, "count": count, "text": s])
        } else {
            emit(["type": "block", "speaker": sp, "text": s])
        }
    }

    func sendAudio(_ data: Data) {
        queue.async {
            if !self.isOpen {
                // Buffer until WS opens; cap at 200KB to avoid runaway memory.
                if self.pendingAudio.count < 200 {
                    self.pendingAudio.append(data)
                }
                return
            }
            self.task?.send(.data(data)) { err in
                if let e = err {
                    emit(["type": "error", "message": "ws send: \(e.localizedDescription)"])
                }
            }
        }
    }

    /// Send a Deepgram `KeepAlive` JSON message. Used when VAD is gating the
    /// audio stream — without it, the WS closes after ~10s of inactivity.
    func sendKeepAlive() {
        queue.async {
            guard self.isOpen, let task = self.task else { return }
            let msg = #"{"type":"KeepAlive"}"#
            task.send(.string(msg)) { err in
                if let e = err {
                    emit(["type": "error", "message": "ws keepalive: \(e.localizedDescription)"])
                }
            }
        }
    }

    /// Send a Deepgram `Finalize` message — forces Deepgram to finalize any
    /// pending interim immediately and return it as is_final + speech_final.
    /// Used by the silence watchdog: when the speaker goes quiet we stop
    /// feeding audio, so endpointing/UtteranceEnd may never fire on the last
    /// dangling interim and its text would otherwise hang in the live box.
    func sendFinalize() {
        queue.async {
            guard self.isOpen, let task = self.task else { return }
            let msg = #"{"type":"Finalize"}"#
            task.send(.string(msg)) { err in
                if let e = err {
                    emit(["type": "error", "message": "ws finalize: \(e.localizedDescription)"])
                }
            }
        }
    }

    // URLSessionWebSocketDelegate
    func urlSession(_ session: URLSession,
                    webSocketTask: URLSessionWebSocketTask,
                    didOpenWithProtocol protocol: String?) {
        queue.async {
            self.isOpen = true
            self.reconnectAttempts = 0
            emit(["type": "status", "event": "ws_open", "details": "model=\(model)"])
            let pending = self.pendingAudio
            self.pendingAudio.removeAll()
            for d in pending {
                self.task?.send(.data(d)) { _ in }
            }
        }
    }

    func urlSession(_ session: URLSession,
                    webSocketTask: URLSessionWebSocketTask,
                    didCloseWith closeCode: URLSessionWebSocketTask.CloseCode,
                    reason: Data?) {
        let reasonStr = reason.flatMap { String(data: $0, encoding: .utf8) } ?? ""
        emit(["type": "status", "event": "ws_closed",
              "details": "code=\(closeCode.rawValue) reason=\(reasonStr)"])
        scheduleReconnect()
    }
}

// We hold the client but defer connecting until capture actually starts —
// otherwise Deepgram closes the WS for "no data received" while we wait for
// the user to click Allow on the Screen Recording prompt.
let dg = DeepgramClient()

// MARK: - Audio capture

final class AudioCapture: NSObject, SCStreamOutput, SCStreamDelegate {
    var stream: SCStream?
    let bufferQueue = DispatchQueue(label: "deepgram.audio")
    // VAD state — touched only from bufferQueue, so no extra lock needed.
    var hangoverRemaining: Int = 0
    var lastSentAt: Date = Date()
    var keepAliveTimer: DispatchSourceTimer?
    var voicedBuffersSent: Int = 0
    var silencedBuffersDropped: Int = 0
    // Silence watchdog state. `lastVoicedAt` updates whenever a buffer actually
    // contains voice; `finalizedForSilence` ensures we send Finalize only once
    // per silent stretch (reset when voice resumes).
    var lastVoicedAt: Date = Date()
    var finalizedForSilence: Bool = false

    func start() async throws {
        // NOTE: We intentionally do NOT use CGPreflightScreenCaptureAccess() — on
        // macOS Sequoia with ad-hoc-signed apps, that API returns `false` even
        // when the user has explicitly enabled the toggle in System Settings.
        // Instead, we just try the actual SCK API and trust its error to tell
        // us whether the grant is real. CGRequestScreenCaptureAccess() is still
        // called as a no-op-if-granted way to surface the first-time prompt.
        let preflight = CGRequestScreenCaptureAccess()
        emit(["type": "status", "event": "preflight", "details": "preflight=\(preflight)"])

        // Probe SCShareableContent — this is what truly fails if TCC denies us.
        let content: SCShareableContent
        do {
            content = try await SCShareableContent.excludingDesktopWindows(
                false, onScreenWindowsOnly: true
            )
        } catch {
            let ns = error as NSError
            // -3801 / TCC errors mean access is genuinely denied. Anything else
            // is unexpected and we surface it as-is.
            if ns.code == -3801 || ns.localizedDescription.contains("TCC") {
                let msg = "Screen Recording denied by macOS. Add DeepgramLive to System Settings → Privacy & Security → Screen Recording (path: ~/apps/devops-spike/deepgram-live/build/DeepgramLive.app), QUIT this process completely, then relaunch ./run.sh. Sequoia is strict — the toggle must be on BEFORE this process starts."
                emit(["type": "error", "message": msg])
                throw NSError(domain: "deepgramlive", code: 2, userInfo: [
                    NSLocalizedDescriptionKey: msg
                ])
            }
            emit(["type": "error", "message": "SCK probe: \(error.localizedDescription)"])
            throw error
        }
        guard let display = content.displays.first else {
            throw NSError(domain: "deepgramlive", code: 1,
                          userInfo: [NSLocalizedDescriptionKey: "no SCDisplay available"])
        }
        emit(["type": "status", "event": "display_picked",
              "details": "id=\(display.displayID) \(display.width)x\(display.height)"])

        let config = SCStreamConfiguration()
        config.capturesAudio = true
        config.sampleRate = sampleRate
        config.channelCount = 1
        if #available(macOS 14.4, *) {
            config.excludesCurrentProcessAudio = true
        }
        config.width = 2
        config.height = 2
        config.minimumFrameInterval = CMTime(value: 1, timescale: 1)
        config.showsCursor = false

        let filter = SCContentFilter(display: display, excludingWindows: [])
        let stream = SCStream(filter: filter, configuration: config, delegate: self)
        try stream.addStreamOutput(self, type: .audio, sampleHandlerQueue: bufferQueue)
        try await stream.startCapture()
        self.stream = stream
        emit(["type": "status", "event": "capture_started",
              "details": "lang=\(language) sampleRate=\(sampleRate)"])
        // Connect to Deepgram only after capture is live, so the WS doesn't time
        // out for lack of audio while we wait for TCC / startCapture.
        dg.connect()

        // Watchdog timer — ticks every `watchdogTickInterval` and does two jobs:
        //   1. Silence finalize: if the speaker has been quiet longer than
        //      `silenceFinalizeSeconds`, send Deepgram a Finalize (once per
        //      silent stretch) so any dangling interim commits to the
        //      teleprompter instead of hanging in the live box.
        //   2. Keepalive: if no audio was sent for `keepAliveInterval`, push a
        //      KeepAlive so Deepgram doesn't close the idle WS (~10s).
        let timer = DispatchSource.makeTimerSource(queue: bufferQueue)
        timer.schedule(deadline: .now() + watchdogTickInterval, repeating: watchdogTickInterval)
        timer.setEventHandler { [weak self] in
            guard let self = self else { return }
            let now = Date()
            if !self.finalizedForSilence,
               now.timeIntervalSince(self.lastVoicedAt) >= silenceFinalizeSeconds {
                self.finalizedForSilence = true
                dg.sendFinalize()
            }
            if now.timeIntervalSince(self.lastSentAt) >= keepAliveInterval {
                dg.sendKeepAlive()
            }
        }
        timer.resume()
        keepAliveTimer = timer
    }

    // Capture restart state. SCStream stops on a variety of OS-side conditions
    // (display sleep/wake, audio routing change, capture target gone, transient
    // CoreAudio glitch). Exiting on those events kills LSTN silently — instead
    // we backoff and re-init capture so the user doesn't have to toggle LSTN
    // back on. The WS auto-reconnect (scheduleReconnect) handles the network
    // side; this handles the audio source side.
    var captureRestartAttempts = 0
    let captureRestartCap = 5.0   // seconds, matches WS reconnect cap

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        emit(["type": "status", "event": "capture_stopped",
              "details": error.localizedDescription])
        // Tear down the dead stream + keepalive timer so we don't leak.
        self.stream = nil
        keepAliveTimer?.cancel()
        keepAliveTimer = nil

        captureRestartAttempts += 1
        let delay = min(Double(captureRestartAttempts), captureRestartCap)
        emit(["type": "status", "event": "capture_restarting",
              "details": "delay=\(delay) attempt=\(captureRestartAttempts)"])

        Task { [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(delay * 1_000_000_000))
            guard let self = self else { return }
            do {
                try await self.start()
                self.captureRestartAttempts = 0
            } catch {
                emit(["type": "error",
                      "message": "capture restart failed: \(error.localizedDescription)"])
                // Don't give up — schedule another attempt on the same backoff.
                // Pretend the OS just stopped us again so the same path retries.
                self.stream(stream, didStopWithError: error)
            }
        }
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .audio else { return }
        guard let block = CMSampleBufferGetDataBuffer(sampleBuffer) else { return }
        var len: Int = 0
        var total: Int = 0
        var ptr: UnsafeMutablePointer<Int8>?
        guard CMBlockBufferGetDataPointer(
            block, atOffset: 0,
            lengthAtOffsetOut: &len, totalLengthOut: &total,
            dataPointerOut: &ptr
        ) == kCMBlockBufferNoErr, let raw = ptr else { return }

        let frameCount = total / MemoryLayout<Float>.size
        if frameCount == 0 { return }
        let floats = UnsafeRawPointer(raw).bindMemory(to: Float.self, capacity: frameCount)

        // VAD gate — compute peak in this buffer. Below threshold AND past
        // hangover ⇒ drop the buffer entirely (don't bill against Deepgram).
        var peak: Float = 0
        for i in 0..<frameCount {
            let a = abs(floats[i])
            if a > peak { peak = a }
        }
        let voiced = peak >= vadPeakThreshold
        if voiced {
            hangoverRemaining = hangoverBuffers
            // Voice resumed — reset the silence watchdog so it can fire again
            // on the NEXT silent stretch.
            lastVoicedAt = Date()
            finalizedForSilence = false
        } else if hangoverRemaining > 0 {
            hangoverRemaining -= 1
        }
        guard voiced || hangoverRemaining > 0 else {
            // Speaker stopped. We no longer force a Finalize here — the
            // hangover (see config) keeps sending trailing silence longer
            // than `endpointing`, so Deepgram raises speech_final on the
            // pause naturally, and UtteranceEnd is the backstop. KeepAlive
            // holds the socket open through the gated silence that follows.
            silencedBuffersDropped += 1
            // Periodic visibility into how much audio we're saving.
            if silencedBuffersDropped % 100 == 0 {
                let voicedPct = Double(voicedBuffersSent) /
                                max(1, Double(voicedBuffersSent + silencedBuffersDropped)) * 100
                emit(["type": "vad",
                      "dropped": silencedBuffersDropped,
                      "sent": voicedBuffersSent,
                      "voicedPct": voicedPct])
            }
            return
        }

        // Convert Float32 [-1, 1] → Int16 LE (linear16 — Deepgram's preferred encoding).
        var int16 = [Int16](repeating: 0, count: frameCount)
        for i in 0..<frameCount {
            let clipped = max(-1.0, min(1.0, floats[i]))
            int16[i] = Int16(clipped * 32767)
        }
        let bytes: Data = int16.withUnsafeBytes { Data($0) }
        dg.sendAudio(bytes)
        voicedBuffersSent += 1
        lastSentAt = Date()
    }
}

// MARK: - Entry point

let capture = AudioCapture()

let sigintSource = DispatchSource.makeSignalSource(signal: SIGINT, queue: .main)
signal(SIGINT, SIG_IGN)
sigintSource.setEventHandler {
    print("\n[main] SIGINT — stopping")
    exit(0)
}
sigintSource.resume()

Task {
    do {
        try await capture.start()
    } catch {
        emit(["type": "error", "message": "starting capture: \(error.localizedDescription)"])
        exit(1)
    }
}

print("[main] deepgram-live running. Play audio (call / video / app) and watch transcripts.")
print("[main] Showing finalized utterances only. Toggle showInterim=true in main.swift for per-word interim.")
RunLoop.main.run()
