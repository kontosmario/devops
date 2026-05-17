// groq-live: capture system audio output (what you hear) via ScreenCaptureKit,
// chunk by VAD-aware fixed window, send each chunk to Groq's Whisper-large-v3,
// print transcripts as they come back.
//
// Permission required: Screen Recording (TCC). macOS prompts on first run.
// Required env var: GROQ_API_KEY (https://console.groq.com/keys).

import Foundation
import ScreenCaptureKit
import AVFoundation
import CoreMedia
import CoreGraphics

// Force line-buffered stdout/stderr so transcripts appear in the log file
// (piped through `open --stdout`) as soon as they're printed, not on app exit.
setvbuf(stdout, nil, _IOLBF, 0)
setvbuf(stderr, nil, _IOLBF, 0)

// MARK: - Config

let sampleRate: Int = 16000               // Whisper's native rate
let chunkSeconds: Double = 5.0            // chunk size sent to Groq; 5s = max 12 RPM, under Groq free-tier 20 RPM
let chunkSamples: Int = Int(Double(sampleRate) * chunkSeconds)
let vadPeakThreshold: Float = 0.05        // ~-26 dBFS; below this we skip the chunk (raised to reduce hallucinations on near-silence)
let language: String? = "es"              // hint Spanish; nil = autodetect

// Wrap in an immediately-invoked closure so the binding is a top-level `let`
// (closures inside Task.detached can't capture `guard let` bindings from
// script-mode top-level code).
let groqKey: String = {
    guard let v = ProcessInfo.processInfo.environment["GROQ_API_KEY"], !v.isEmpty else {
        fputs("ERROR: GROQ_API_KEY environment variable is not set.\n", stderr)
        fputs("Get a key at https://console.groq.com/keys and export GROQ_API_KEY=...\n", stderr)
        exit(2)
    }
    return v
}()

// MARK: - WAV encoding

func wavData(samples: [Float], sampleRate: Int) -> Data {
    // Convert Float32 [-1, 1] → Int16 PCM mono.
    var int16 = [Int16]()
    int16.reserveCapacity(samples.count)
    for s in samples {
        let clipped = max(-1.0, min(1.0, s))
        int16.append(Int16(clipped * 32767.0))
    }
    let pcmBytes = int16.count * 2
    var data = Data()

    func writeUInt32LE(_ v: UInt32) {
        var le = v.littleEndian
        withUnsafeBytes(of: &le) { data.append(contentsOf: $0) }
    }
    func writeUInt16LE(_ v: UInt16) {
        var le = v.littleEndian
        withUnsafeBytes(of: &le) { data.append(contentsOf: $0) }
    }

    data.append("RIFF".data(using: .ascii)!)
    writeUInt32LE(UInt32(36 + pcmBytes))
    data.append("WAVE".data(using: .ascii)!)
    data.append("fmt ".data(using: .ascii)!)
    writeUInt32LE(16)            // fmt chunk size
    writeUInt16LE(1)             // PCM
    writeUInt16LE(1)             // mono
    writeUInt32LE(UInt32(sampleRate))
    writeUInt32LE(UInt32(sampleRate * 2)) // byte rate (mono * 16-bit)
    writeUInt16LE(2)             // block align
    writeUInt16LE(16)            // bits per sample
    data.append("data".data(using: .ascii)!)
    writeUInt32LE(UInt32(pcmBytes))
    int16.withUnsafeBytes { rawBytes in
        data.append(contentsOf: rawBytes)
    }
    return data
}

// MARK: - Groq transcription

// Shared rate-limit gate. When Groq returns 429 it tells us "try again in N
// seconds" — we honor that across all in-flight chunks so we don't keep
// hammering the API during the cooldown.
actor RateGate {
    private var pausedUntil: Date = .distantPast

    func waitIfPaused() async {
        let now = Date()
        if pausedUntil > now {
            let s = pausedUntil.timeIntervalSince(now)
            try? await Task.sleep(nanoseconds: UInt64(s * 1_000_000_000))
        }
    }

    func pause(forSeconds seconds: Double) {
        let next = Date().addingTimeInterval(seconds)
        if next > pausedUntil { pausedUntil = next }
    }
}
let rateGate = RateGate()

// Parse the "Please try again in 3s" / "in 1.2s" hint Groq embeds in 429.
func retryAfterSeconds(from message: String) -> Double {
    let pattern = #"try again in ([\d\.]+)s"#
    guard let re = try? NSRegularExpression(pattern: pattern),
          let m = re.firstMatch(in: message, range: NSRange(message.startIndex..., in: message)),
          m.numberOfRanges >= 2,
          let r = Range(m.range(at: 1), in: message),
          let v = Double(message[r])
    else { return 3.0 }
    return v
}

func transcribeChunk(idx: Int, samples: [Float]) async {
    await rateGate.waitIfPaused()
    let wav = wavData(samples: samples, sampleRate: sampleRate)

    let url = URL(string: "https://api.groq.com/openai/v1/audio/transcriptions")!
    let boundary = "----GroqLive-\(UUID().uuidString)"
    var req = URLRequest(url: url)
    req.httpMethod = "POST"
    req.setValue("Bearer \(groqKey)", forHTTPHeaderField: "Authorization")
    req.setValue("multipart/form-data; boundary=\(boundary)", forHTTPHeaderField: "Content-Type")

    var body = Data()
    func appendField(_ name: String, _ value: String) {
        body.append("--\(boundary)\r\n".data(using: .utf8)!)
        body.append("Content-Disposition: form-data; name=\"\(name)\"\r\n\r\n".data(using: .utf8)!)
        body.append("\(value)\r\n".data(using: .utf8)!)
    }
    appendField("model", "whisper-large-v3")
    appendField("response_format", "text")
    if let lang = language { appendField("language", lang) }
    appendField("temperature", "0")

    body.append("--\(boundary)\r\n".data(using: .utf8)!)
    body.append("Content-Disposition: form-data; name=\"file\"; filename=\"chunk.wav\"\r\n".data(using: .utf8)!)
    body.append("Content-Type: audio/wav\r\n\r\n".data(using: .utf8)!)
    body.append(wav)
    body.append("\r\n--\(boundary)--\r\n".data(using: .utf8)!)
    req.httpBody = body

    let start = Date()
    do {
        let (data, resp) = try await URLSession.shared.data(for: req)
        let elapsed = Date().timeIntervalSince(start)
        if let http = resp as? HTTPURLResponse, http.statusCode != 200 {
            let s = String(data: data, encoding: .utf8) ?? "<binary>"
            if http.statusCode == 429 {
                let wait = retryAfterSeconds(from: s)
                await rateGate.pause(forSeconds: wait + 0.3) // small safety margin
                print("[chunk #\(idx)] rate-limited — pausing for \(String(format: "%.1fs", wait))")
            } else {
                fputs("[chunk #\(idx)] Groq HTTP \(http.statusCode): \(s)\n", stderr)
            }
            return
        }
        let text = String(data: data, encoding: .utf8)?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let elapsedStr = String(format: "%.2fs", elapsed)
        if text.isEmpty {
            print("[chunk #\(idx)] (empty) — \(elapsedStr)")
        } else {
            print("[chunk #\(idx) — \(elapsedStr)] \(text)")
        }
    } catch {
        fputs("[chunk #\(idx)] request error: \(error)\n", stderr)
    }
}

// MARK: - Capture

final class AudioCapture: NSObject, SCStreamOutput, SCStreamDelegate {
    var stream: SCStream?
    var pcmBuffer: [Float] = []
    var chunkCounter: Int = 0
    let bufferQueue = DispatchQueue(label: "groqlive.buffer")

    func start() async throws {
        // Force the TCC prompt to surface. SCK's own startCapture path doesn't
        // always trigger the system prompt for LSUIElement / ad-hoc-signed apps;
        // CGRequestScreenCaptureAccess() is the canonical way to ask explicitly.
        if !CGPreflightScreenCaptureAccess() {
            print("[capture] requesting Screen Recording permission (will prompt)...")
            let granted = CGRequestScreenCaptureAccess()
            print("[capture] CGRequestScreenCaptureAccess returned: \(granted)")
            if !granted {
                throw NSError(domain: "groqlive", code: 2, userInfo: [
                    NSLocalizedDescriptionKey:
                        "Screen Recording permission denied. Open System Settings → Privacy & Security → Screen Recording → enable GroqLive, then relaunch."
                ])
            }
            // Some apps need a relaunch after first grant; warn the user.
            print("[capture] permission granted. If startCapture fails next, relaunch ./run.sh")
        }

        let content = try await SCShareableContent.excludingDesktopWindows(
            false, onScreenWindowsOnly: true
        )
        guard let display = content.displays.first else {
            throw NSError(domain: "groqlive", code: 1,
                          userInfo: [NSLocalizedDescriptionKey: "no SCDisplay available"])
        }
        print("[capture] using display \(display.displayID) \(display.width)x\(display.height)")

        let config = SCStreamConfiguration()
        config.capturesAudio = true
        config.sampleRate = sampleRate
        config.channelCount = 1
        if #available(macOS 14.4, *) {
            config.excludesCurrentProcessAudio = true
        }
        // We don't care about video; minimize it to keep CPU low.
        config.width = 2
        config.height = 2
        config.minimumFrameInterval = CMTime(value: 1, timescale: 1)
        config.showsCursor = false

        let filter = SCContentFilter(display: display, excludingWindows: [])
        let stream = SCStream(filter: filter, configuration: config, delegate: self)
        try stream.addStreamOutput(self, type: .audio, sampleHandlerQueue: bufferQueue)
        try await stream.startCapture()
        self.stream = stream
        print("[capture] started, expecting Float32 mono @ \(sampleRate)Hz, chunk=\(chunkSeconds)s")
    }

    func stop() async {
        guard let stream = stream else { return }
        try? await stream.stopCapture()
        self.stream = nil
        print("[capture] stopped")
    }

    // SCStreamDelegate
    func stream(_ stream: SCStream, didStopWithError error: Error) {
        fputs("[capture] stream stopped with error: \(error)\n", stderr)
        exit(3)
    }

    // SCStreamOutput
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
        pcmBuffer.append(contentsOf: UnsafeBufferPointer(start: floats, count: frameCount))

        // Slice off complete chunks.
        while pcmBuffer.count >= chunkSamples {
            let chunk = Array(pcmBuffer.prefix(chunkSamples))
            pcmBuffer.removeFirst(chunkSamples)
            chunkCounter += 1
            let idx = chunkCounter

            // VAD: skip near-silent chunks to save API calls and avoid hallucinations.
            var peak: Float = 0
            for s in chunk { let a = abs(s); if a > peak { peak = a } }
            let peakDb = peak > 1e-6 ? 20 * log10(peak) : -120
            if peak < vadPeakThreshold {
                print(String(format: "[chunk #%d] silence (peak=%.4f, %.1f dBFS) — skipped",
                             idx, peak, peakDb))
                continue
            }
            print(String(format: "[chunk #%d] voiced (peak=%.4f, %.1f dBFS) — sending to Groq",
                         idx, peak, peakDb))

            // Fire off the request without blocking the audio queue.
            Task.detached(priority: .userInitiated) {
                await transcribeChunk(idx: idx, samples: chunk)
            }
        }
    }
}

// MARK: - Entry point

let capture = AudioCapture()

// Graceful shutdown on Ctrl-C (so the .app exits cleanly under `open -W`).
let sigintSource = DispatchSource.makeSignalSource(signal: SIGINT, queue: .main)
signal(SIGINT, SIG_IGN)
sigintSource.setEventHandler {
    print("\n[main] SIGINT — stopping")
    Task {
        await capture.stop()
        exit(0)
    }
}
sigintSource.resume()

Task {
    do {
        try await capture.start()
    } catch {
        fputs("ERROR starting capture: \(error)\n", stderr)
        fputs("If this is the first run, accept the Screen Recording prompt and run again.\n", stderr)
        exit(1)
    }
}

print("[main] groq-live running. Play audio from a video call / browser tab / app.")
print("[main] Press Ctrl-C (or kill the .app) to stop.")
RunLoop.main.run()
