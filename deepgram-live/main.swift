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
// silence and NOT sent to Deepgram — that directly cuts cost (Deepgram bills
// by audio minutes received). HANGOVER_BUFFERS keeps sending after voice stops
// so word tails aren't clipped. 0.02 ≈ -34 dBFS, generous floor above ambient.
let vadPeakThreshold: Float = 0.02
let hangoverBuffers: Int = 15        // SCK emits ~100ms buffers → 1.5s tail

// Keepalive cadence. Deepgram closes idle WS after ~10s without data. If our
// VAD is gating everything as silence, push `{"type":"KeepAlive"}` to keep the
// session warm without sending audio.
let keepAliveInterval: TimeInterval = 5.0

let dgKey: String = {
    guard let v = ProcessInfo.processInfo.environment["DEEPGRAM_API_KEY"], !v.isEmpty else {
        fputs("ERROR: DEEPGRAM_API_KEY environment variable is not set.\n", stderr)
        fputs("Sign up at https://console.deepgram.com (free $200, no card) and export DEEPGRAM_API_KEY=...\n", stderr)
        exit(2)
    }
    return v
}()

// MARK: - Question extraction (within a completed speaker turn)

/// Splits a completed turn into sentences and returns the ones ending in `?`.
/// We can do this without state because diarization already gives us the full
/// turn from start to end — sentences inside it are bounded by `.`, `?`, `!`.
func extractQuestionSentences(from turn: String) -> [String] {
    var out: [String] = []
    var sentence = ""
    let terminators: Set<Character> = [".", "?", "!"]
    for ch in turn {
        sentence.append(ch)
        if terminators.contains(ch) {
            let trimmed = sentence.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.hasSuffix("?") && trimmed.count > 1 {
                out.append(trimmed)
            }
            sentence = ""
        }
    }
    // Trailing fragment without a terminator — if it looks interrogative
    // (starts with How/What/Why/Where/When/Who/Which/Can/Could/Do/Does/Is/Are/
    // Cómo/Cuál/Qué/Por/Cuándo/Dónde/Quién), still emit it as a likely question
    // even though punctuation is missing.
    let trimmed = sentence.trimmingCharacters(in: .whitespacesAndNewlines)
    if !trimmed.isEmpty {
        let interrogativeStarters = [
            "how ", "what ", "why ", "where ", "when ", "who ", "which ",
            "can ", "could ", "do ", "does ", "is ", "are ", "would ", "will ",
            "tell me", "explain",
            "cómo ", "cuál ", "qué ", "por qué", "cuándo ", "dónde ", "quién ",
        ]
        let lowered = trimmed.lowercased()
        if interrogativeStarters.contains(where: { lowered.hasPrefix($0) }) {
            out.append(trimmed + " (?)")
        }
    }
    return out
}

// MARK: - Deepgram WebSocket client

final class DeepgramClient: NSObject, URLSessionWebSocketDelegate {
    private var task: URLSessionWebSocketTask?
    private var session: URLSession?
    private var isOpen = false
    private var pendingAudio: [Data] = []
    private let queue = DispatchQueue(label: "deepgram.client")
    private var reconnectAttempts = 0
    // Sentence-level state. Words accumulate into a current sentence; when a
    // word ends with `.`/`?`/`!` we flush. With interim_results=true we'll see
    // the same `?` sentence in many consecutive interim updates, so we dedupe
    // by exact text — the first interim containing the question is the one
    // that emits; subsequent interims with the same text are dropped.
    private var currentSpeaker: Int? = nil
    private var currentSentence: [String] = []
    private var questionCountBySpeaker: [Int: Int] = [:]
    private var emittedQuestions: [String] = []  // FIFO, recent N
    private let emittedQuestionsCap = 50

    func connect() {
        var components = URLComponents(string: "wss://api.deepgram.com/v1/listen")!
        components.queryItems = [
            URLQueryItem(name: "model", value: model),
            URLQueryItem(name: "language", value: language),
            URLQueryItem(name: "encoding", value: "linear16"),
            URLQueryItem(name: "sample_rate", value: "\(sampleRate)"),
            URLQueryItem(name: "channels", value: "1"),
            URLQueryItem(name: "interim_results", value: "false"),  // finals only — clean, no growing-transcript spam
            URLQueryItem(name: "diarize", value: "true"),           // tag every word with a speaker ID
            URLQueryItem(name: "punctuate", value: "true"),
            URLQueryItem(name: "smart_format", value: "true"),
            URLQueryItem(name: "endpointing", value: "50"),   // ms of silence to finalize — aggressive for snappy interview-question detection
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

        if let t = obj["type"] as? String, t != "Results" { return }

        let isFinal = obj["is_final"] as? Bool ?? false
        guard isFinal else { return }

        let channel = obj["channel"] as? [String: Any]
        let alternatives = channel?["alternatives"] as? [[String: Any]]
        guard let alt = alternatives?.first else { return }
        let words = alt["words"] as? [[String: Any]] ?? []
        if words.isEmpty { return }

        // Walk the word list. As soon as a word ends with `.`, `?`, or `!`,
        // we have a complete sentence — flush it immediately. This is the
        // fastest path: questions appear the instant Deepgram emits the `?`,
        // with zero turn-level buffering.
        let terminators: Set<Character> = [".", "?", "!"]
        for w in words {
            let sp = w["speaker"] as? Int ?? -1
            let token = (w["punctuated_word"] as? String)
                ?? (w["word"] as? String)
                ?? ""
            if token.isEmpty { continue }

            // Speaker switch mid-sentence: drop the partial (it was the
            // previous speaker's tail, no terminator yet — not actionable).
            if let cur = currentSpeaker, cur != sp {
                currentSentence.removeAll()
            }
            currentSpeaker = sp
            currentSentence.append(token)

            if let last = token.last, terminators.contains(last) {
                let sentence = currentSentence
                    .joined(separator: " ")
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                currentSentence.removeAll()

                // Only surface questions, and only the first time we see them.
                // With interim_results=true the same `?` sentence reappears in
                // every refining interim — we'd spam unless we dedupe.
                if sentence.hasSuffix("?") && sentence.count > 1 {
                    if !emittedQuestions.contains(sentence) {
                        emittedQuestions.append(sentence)
                        if emittedQuestions.count > emittedQuestionsCap {
                            emittedQuestions.removeFirst()
                        }
                        questionCountBySpeaker[sp, default: 0] += 1
                        let count = questionCountBySpeaker[sp] ?? 0
                        emit(["type": "question", "speaker": sp, "count": count, "text": sentence])
                    }
                }
            }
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

        // Keepalive: when VAD gates a long silence (e.g., paused video), Deepgram
        // would close the WS in ~10s. Fire a KeepAlive message every
        // `keepAliveInterval` if we haven't sent audio recently.
        let timer = DispatchSource.makeTimerSource(queue: bufferQueue)
        timer.schedule(deadline: .now() + keepAliveInterval, repeating: keepAliveInterval)
        timer.setEventHandler { [weak self] in
            guard let self = self else { return }
            let idleFor = Date().timeIntervalSince(self.lastSentAt)
            if idleFor >= keepAliveInterval {
                dg.sendKeepAlive()
            }
        }
        timer.resume()
        keepAliveTimer = timer
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        emit(["type": "error", "message": "capture stopped: \(error.localizedDescription)"])
        exit(3)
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
        } else if hangoverRemaining > 0 {
            hangoverRemaining -= 1
        }
        guard voiced || hangoverRemaining > 0 else {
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
