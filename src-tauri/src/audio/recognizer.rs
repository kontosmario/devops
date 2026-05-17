// SFSpeechRecognizer wrapper — pure objc msg_send FFI.
//
// One instance per stream (ME or THEM). Buffers from the audio tap are
// pushed into `append_buffer`. Finalized segments are forwarded to the
// segmenter via a `crossbeam_channel`.

#![allow(unexpected_cfgs)]

use crate::audio::locale::Locale;
use crate::transcript::{RecognizedChunk, Speaker};
use block::ConcreteBlock;
use cocoa::base::{id, nil, BOOL, NO, YES};
use cocoa::foundation::{NSAutoreleasePool, NSString};
use crossbeam_channel::Sender;
use objc::{class, msg_send, sel, sel_impl};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

// SFSpeechRecognizerAuthorizationStatus — public enum values.
const SF_AUTH_NOT_DETERMINED: i64 = 0;
#[allow(dead_code)]
const SF_AUTH_DENIED: i64 = 1;
#[allow(dead_code)]
const SF_AUTH_RESTRICTED: i64 = 2;
const SF_AUTH_AUTHORIZED: i64 = 3;

// SFSpeechRecognitionTaskHint — `2` = `.dictation`.
const TASK_HINT_DICTATION: i64 = 2;

/// Synchronously requests Microphone (NSMicrophoneUsageDescription) auth via
/// AVCaptureDevice. AVAudioEngine silently captures silence if mic isn't
/// authorized — explicit prompt avoids that footgun.
pub fn request_microphone_blocking() -> bool {
    use block::ConcreteBlock;
    use std::sync::mpsc;
    use std::time::Duration;

    // AVAuthorizationStatus: 0=NotDetermined, 1=Restricted, 2=Denied, 3=Authorized
    const AV_MEDIA_TYPE_AUDIO: &str = "soun"; // AVMediaTypeAudio FourCC

    unsafe {
        let pool = NSAutoreleasePool::new(nil);
        let cls = class!(AVCaptureDevice);
        let media_type: id = NSString::alloc(nil).init_str(AV_MEDIA_TYPE_AUDIO);
        let current: i64 = msg_send![cls, authorizationStatusForMediaType: media_type];
        eprintln!("[mic] current auth status: {current}");
        if current == 3 {
            let _: () = msg_send![pool, drain];
            return true;
        }
        if current == 1 || current == 2 {
            eprintln!("[mic] previously denied/restricted — reset via System Settings or `tccutil reset Microphone com.devops.spike`");
            let _: () = msg_send![pool, drain];
            return false;
        }

        let (tx, rx) = mpsc::channel::<bool>();
        let block = ConcreteBlock::new(move |granted: bool| {
            eprintln!("[mic] auth callback: granted={granted}");
            let _ = tx.send(granted);
        });
        let block = block.copy();
        let _: () = msg_send![
            cls,
            requestAccessForMediaType: media_type
            completionHandler: &*block
        ];
        std::mem::forget(block);
        let _: () = msg_send![pool, drain];
        match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(g) => g,
            Err(_) => {
                eprintln!("[mic] auth timed out");
                false
            }
        }
    }
}

/// Synchronously requests SFSpeech authorization with a real ObjC block
/// (passing nil silently fails to show the TCC prompt). Polls
/// authorizationStatus rather than relying on the callback fire timing,
/// which avoids lifetime issues with the block + channel. MUST be called
/// from a non-main thread — TCC prompt drives the main queue.
pub fn request_authorization_blocking() -> bool {
    use block::ConcreteBlock;
    use std::time::Duration;

    unsafe {
        eprintln!("[recognizer] step 1: get class");
        let cls = class!(SFSpeechRecognizer);
        eprintln!("[recognizer] step 2: read status");
        let current: i64 = msg_send![cls, authorizationStatus];
        eprintln!("[recognizer] current auth status: {current}");

        if current == SF_AUTH_AUTHORIZED {
            return true;
        }
        if current == SF_AUTH_DENIED || current == SF_AUTH_RESTRICTED {
            eprintln!(
                "[recognizer] auth previously denied/restricted — reset via System Settings or `tccutil reset SpeechRecognition`"
            );
            return false;
        }

        eprintln!("[recognizer] step 3: build block");
        let block = ConcreteBlock::new(|status: i64| {
            eprintln!("[recognizer] auth callback fired: {status}");
        });
        eprintln!("[recognizer] step 4: copy block");
        let block = block.copy();
        eprintln!("[recognizer] step 5: requestAuthorization");
        let _: () = msg_send![cls, requestAuthorization: &*block];
        eprintln!("[recognizer] step 6: leak block");
        // Leak the block — Apple's API retains it but we want belt-and-braces
        // so the callback never lands on a freed allocation.
        std::mem::forget(block);

        eprintln!("[recognizer] step 7: poll for status change");
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            let status: i64 = msg_send![cls, authorizationStatus];
            if status != SF_AUTH_NOT_DETERMINED {
                eprintln!("[recognizer] auth resolved: {status}");
                return status == SF_AUTH_AUTHORIZED;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        eprintln!("[recognizer] auth timed out (no prompt response)");
        false
    }
}

pub struct SpeechRecognizer {
    speaker: Speaker,
    locale: Locale,
    recognizer: id, // SFSpeechRecognizer* (long-lived)
    // request + task are swapped in-place by the watchdog thread when SFSpeech
    // ends a session with "No speech detected" — that error kills the task and
    // any subsequent appended buffers are silently discarded. Restarting keeps
    // the mic_capture pipeline alive across silence gaps.
    request: Arc<Mutex<SendId>>, // SFSpeechAudioBufferRecognitionRequest*
    task: Arc<Mutex<SendId>>,    // SFSpeechRecognitionTask*
    started_at: Instant,
    stopped: Arc<AtomicBool>,
    restart_needed: Arc<AtomicBool>,
}

unsafe impl Send for SpeechRecognizer {}
unsafe impl Sync for SpeechRecognizer {}

// id is *mut Object — raw pointer, not Send by default. Wrap for the watchdog
// thread and for Mutex<id> slots that must cross the Send boundary.
#[derive(Clone, Copy)]
struct SendId(id);
unsafe impl Send for SendId {}
unsafe impl Sync for SendId {}

impl SpeechRecognizer {
    /// Creates an SFSpeechRecognizer for the locale and starts a recognition
    /// task. On-device only. Returns Err if the locale model isn't available
    /// after auth.
    pub fn start(
        speaker: Speaker,
        locale: Locale,
        sender: Sender<RecognizedChunk>,
    ) -> Result<Self, String> {
        unsafe {
            let pool = NSAutoreleasePool::new(nil);

            let locale_id: id =
                NSString::alloc(nil).init_str(locale.identifier());
            let nslocale: id = msg_send![class!(NSLocale), localeWithLocaleIdentifier: locale_id];

            let recognizer: id = msg_send![class!(SFSpeechRecognizer), alloc];
            let recognizer: id = msg_send![recognizer, initWithLocale: nslocale];
            if recognizer.is_null() {
                let _: () = msg_send![pool, drain];
                return Err(format!(
                    "SFSpeechRecognizer init failed for locale {}",
                    locale.identifier()
                ));
            }

            let supports_on_device: BOOL = msg_send![recognizer, supportsOnDeviceRecognition];
            if supports_on_device == NO {
                let _: () = msg_send![pool, drain];
                return Err(format!(
                    "on-device recognition not available for {}",
                    locale.identifier()
                ));
            }

            let started_at = Instant::now();
            let stopped = Arc::new(AtomicBool::new(false));
            let restart_needed = Arc::new(AtomicBool::new(false));

            let (request, task) = build_session(
                recognizer,
                speaker,
                sender.clone(),
                started_at,
                stopped.clone(),
                restart_needed.clone(),
            )?;

            // Retain the recognizer; build_session already retained request+task.
            let _: id = msg_send![recognizer, retain];

            let _: () = msg_send![pool, drain];

            let request_slot = Arc::new(Mutex::new(SendId(request)));
            let task_slot = Arc::new(Mutex::new(SendId(task)));

            // Watchdog thread: when the result handler sees "No speech detected",
            // it sets `restart_needed`. SFSpeech has cancelled the task at that
            // point, so any further audio is dropped. We re-create the
            // request+task pair so the same long-lived AVAudioEngine tap keeps
            // delivering speech.
            {
                let watch_recognizer_addr: usize = recognizer as usize;
                let watch_request = request_slot.clone();
                let watch_task = task_slot.clone();
                let watch_stopped = stopped.clone();
                let watch_restart = restart_needed.clone();
                let watch_sender = sender.clone();
                let watch_speaker = speaker;
                let watch_started_at = started_at;
                std::thread::spawn(move || {
                    use std::time::Duration;
                    // Throttle restarts to once per RESTART_COOLDOWN. Without this,
                    // SFSpeech's idle "no speech" timeout (~1s on-device) drives a
                    // tight restart loop that floods the log and churns CPU. We
                    // still want to restart so we don't lose voice that arrives
                    // between sessions, just not every iteration.
                    const RESTART_COOLDOWN: Duration = Duration::from_millis(800);
                    let mut last_restart = Instant::now() - RESTART_COOLDOWN;
                    let mut restart_count: u64 = 0;
                    while !watch_stopped.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(100));
                        if !watch_restart.swap(false, Ordering::Relaxed) {
                            continue;
                        }
                        if watch_stopped.load(Ordering::Relaxed) {
                            break;
                        }
                        let now = Instant::now();
                        if now.duration_since(last_restart) < RESTART_COOLDOWN {
                            continue;
                        }
                        last_restart = now;
                        unsafe {
                            let pool = NSAutoreleasePool::new(nil);
                            // Tear down the dead session. endAudio on the old
                            // request is a no-op once cancelled but is harmless.
                            let old_req = watch_request.lock().0;
                            let old_task = watch_task.lock().0;
                            if !old_task.is_null() {
                                let _: () = msg_send![old_task, cancel];
                                let _: () = msg_send![old_task, release];
                            }
                            if !old_req.is_null() {
                                let _: () = msg_send![old_req, endAudio];
                                let _: () = msg_send![old_req, release];
                            }
                            match build_session(
                                watch_recognizer_addr as id,
                                watch_speaker,
                                watch_sender.clone(),
                                watch_started_at,
                                watch_stopped.clone(),
                                watch_restart.clone(),
                            ) {
                                Ok((new_req, new_task)) => {
                                    *watch_request.lock() = SendId(new_req);
                                    *watch_task.lock() = SendId(new_task);
                                    restart_count += 1;
                                    if restart_count == 1 || restart_count % 10 == 0 {
                                        eprintln!(
                                            "[recog-block] session restarted (#{restart_count})"
                                        );
                                    }
                                }
                                Err(e) => {
                                    eprintln!("[recog-block] restart failed: {e}");
                                }
                            }
                            let _: () = msg_send![pool, drain];
                        }
                    }
                });
            }

            Ok(Self {
                speaker,
                locale,
                recognizer,
                request: request_slot,
                task: task_slot,
                started_at,
                stopped,
                restart_needed,
            })
        }
    }

    /// Push a PCM Float32 audio buffer (mono, sample rate-agnostic — SFSpeech
    /// handles resampling internally). Caller passes a CMSampleBuffer or
    /// AVAudioPCMBuffer pointer; we forward via the appropriate selector.
    pub fn append_pcm_buffer(&self, pcm_buffer: id) {
        if self.stopped.load(Ordering::Relaxed) {
            return;
        }
        let req = self.request.lock().0;
        if req.is_null() {
            return;
        }
        unsafe {
            let _: () = msg_send![req, appendAudioPCMBuffer: pcm_buffer];
        }
    }

    pub fn speaker(&self) -> Speaker {
        self.speaker
    }

    #[allow(dead_code)]
    pub fn locale(&self) -> Locale {
        self.locale
    }
}

impl Drop for SpeechRecognizer {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        unsafe {
            let pool = NSAutoreleasePool::new(nil);
            let request = self.request.lock().0;
            let task = self.task.lock().0;
            if !task.is_null() {
                let _: () = msg_send![task, cancel];
                let _: () = msg_send![task, release];
            }
            if !request.is_null() {
                let _: () = msg_send![request, endAudio];
                let _: () = msg_send![request, release];
            }
            let _: () = msg_send![self.recognizer, release];
            let _: () = msg_send![pool, drain];
        }
    }
}

// ── Block-based result handler state ─────────────────────────────────────

struct HandlerState {
    speaker: Speaker,
    sender: Sender<RecognizedChunk>,
    started_at: Instant,
    #[allow(dead_code)]
    stopped: Arc<AtomicBool>,
    last_text_len: Mutex<usize>,
    restart_needed: Arc<AtomicBool>,
}

/// Build one recognition session (request + task + result handler block).
/// Returns the retained request and task; both must be released by the caller.
/// On "No speech detected" error inside the handler, sets `restart_needed` so
/// the watchdog can swap in a fresh pair without disturbing the audio engine.
unsafe fn build_session(
    recognizer: id,
    speaker: Speaker,
    sender: Sender<RecognizedChunk>,
    started_at: Instant,
    stopped: Arc<AtomicBool>,
    restart_needed: Arc<AtomicBool>,
) -> Result<(id, id), String> {
    let request_cls = class!(SFSpeechAudioBufferRecognitionRequest);
    let request: id = msg_send![request_cls, alloc];
    let request: id = msg_send![request, init];
    if request.is_null() {
        return Err("SFSpeechAudioBufferRecognitionRequest init failed".into());
    }
    let _: () = msg_send![request, setShouldReportPartialResults: YES];
    let _: () = msg_send![request, setRequiresOnDeviceRecognition: YES];
    let _: () = msg_send![request, setTaskHint: TASK_HINT_DICTATION];

    let state = Arc::new(HandlerState {
        speaker,
        sender,
        started_at,
        stopped,
        last_text_len: Mutex::new(0),
        restart_needed: restart_needed.clone(),
    });
    let state_clone = state.clone();
    let block = ConcreteBlock::new(move |result: id, error: id| {
        if !error.is_null() {
            let mut msg = String::new();
            let desc: id = msg_send![error, localizedDescription];
            if !desc.is_null() {
                let utf8: *const i8 = msg_send![desc, UTF8String];
                if !utf8.is_null() {
                    let cstr = std::ffi::CStr::from_ptr(utf8);
                    msg = cstr.to_string_lossy().into_owned();
                }
            }
            let is_idle = msg.contains("No speech detected");
            if msg.is_empty() {
                eprintln!("[recog-block] error (no description)");
            } else if !is_idle {
                eprintln!("[recog-block] error: {msg}");
            }
            // Apple cancels the task after this callback fires. Signal the
            // watchdog to recreate the session so the long-lived mic tap stays
            // connected. "No speech detected" is the normal silence timeout;
            // restart on any error keeps the pipeline self-healing.
            if !state_clone.stopped.load(Ordering::Relaxed) {
                state_clone
                    .restart_needed
                    .store(true, Ordering::Relaxed);
            }
            return;
        }
        if result.is_null() {
            return;
        }
        static FIRST_LOGGED: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        if !FIRST_LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            eprintln!("[recog-block] first result received");
        }
        let is_final: BOOL = msg_send![result, isFinal];
        let transcription: id = msg_send![result, bestTranscription];
        if !state_clone.stopped.load(Ordering::Relaxed) {
            emit_chunk(&state_clone, transcription, is_final == YES);
        }
    });
    let block = block.copy();

    let task: id = msg_send![
        recognizer,
        recognitionTaskWithRequest: request
        resultHandler: &*block
    ];
    if task.is_null() {
        let _: () = msg_send![request, release];
        return Err("recognitionTaskWithRequest returned nil".into());
    }

    let _: id = msg_send![request, retain];
    let _: id = msg_send![task, retain];
    std::mem::forget(block);
    std::mem::forget(state);

    Ok((request, task))
}

unsafe fn emit_chunk(state: &HandlerState, transcription: id, is_final: bool) {
    if transcription.is_null() {
        return;
    }
    let ns_text: id = msg_send![transcription, formattedString];
    if ns_text.is_null() {
        return;
    }
    let utf8: *const i8 = msg_send![ns_text, UTF8String];
    if utf8.is_null() {
        return;
    }
    let cstr = std::ffi::CStr::from_ptr(utf8);
    let full_text = match cstr.to_str() {
        Ok(s) => s.to_string(),
        Err(_) => return,
    };

    // Diff against the last emitted prefix so partial hypotheses only emit
    // their NEW tail, not the full running text. didFinishRecognition resets
    // the offset implicitly because by then the running text is the full
    // sentence and any tail is genuinely new.
    let mut last = state.last_text_len.lock();
    if full_text.len() <= *last {
        return;
    }
    let new_segment = full_text[*last..].trim().to_string();
    *last = full_text.len();
    drop(last);

    if new_segment.is_empty() {
        return;
    }

    let timestamp_ms = state.started_at.elapsed().as_millis() as u64;
    let chunk = RecognizedChunk {
        speaker: state.speaker,
        text: new_segment,
        timestamp_ms,
        confidence: if is_final { 0.95 } else { 0.7 },
        // Treat all chunks as "final" downstream so the segmenter ingests
        // them. Stage 3 will split on speaker / silence / `?`.
        is_final: true,
    };
    let _ = state.sender.try_send(chunk);
}
