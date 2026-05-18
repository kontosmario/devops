// Mic capture via AVAudioEngine.
//
// Standard pattern: input node → tap on bus 0 → block forwards each
// AVAudioPCMBuffer to the recognizer.

#![allow(unexpected_cfgs)]

use crate::audio::recognizer::SpeechRecognizer;
use block::ConcreteBlock;
use cocoa::base::{id, nil, BOOL, NO};
use cocoa::foundation::NSAutoreleasePool;
use objc::{class, msg_send, sel, sel_impl};
use std::sync::Arc;

const BUFFER_SIZE_FRAMES: u32 = 1024;

pub struct MicCapture {
    engine: id,                  // AVAudioEngine*
    input_node: id,              // AVAudioInputNode*
    _recognizer: Arc<SpeechRecognizer>,
    // The tap block is heap-allocated via Block_copy by AVAudioEngine; we keep
    // an owning copy ref alive for the session lifetime via Box::into_raw.
    _block_handle: *mut std::ffi::c_void,
    started: bool,
}

unsafe impl Send for MicCapture {}
unsafe impl Sync for MicCapture {}

impl MicCapture {
    pub fn start(recognizer: Arc<SpeechRecognizer>) -> Result<Self, String> {
        unsafe {
            let pool = NSAutoreleasePool::new(nil);

            let engine_cls = class!(AVAudioEngine);
            let engine: id = msg_send![engine_cls, alloc];
            let engine: id = msg_send![engine, init];
            if engine.is_null() {
                let _: () = msg_send![pool, drain];
                return Err("AVAudioEngine init failed".into());
            }

            let input_node: id = msg_send![engine, inputNode];
            if input_node.is_null() {
                let _: () = msg_send![pool, drain];
                return Err("AVAudioEngine inputNode is nil".into());
            }

            let input_format: id = msg_send![input_node, inputFormatForBus: 0u64];
            if input_format.is_null() {
                let _: () = msg_send![pool, drain];
                return Err("inputFormatForBus:0 returned nil".into());
            }

            // Build a block that forwards each PCM buffer to the recognizer.
            // Cloning the Arc into the closure keeps the recognizer alive.
            let rec = recognizer.clone();
            let counter = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let counter_b = counter.clone();
            // VAD state: keep pushing audio to the recognizer for HANGOVER_BUFFERS
            // after the last voice-energy buffer. Without the hangover the
            // recognizer would clip word tails as soon as the energy briefly
            // dips below threshold. Numbers chosen for 100ms buffers:
            //   PEAK_THRESHOLD = 0.05 (~-26 dBFS) — comfortably above ambient noise floor
            //   HANGOVER_BUFFERS = 15 (~1.5s of trailing audio kept alive)
            const PEAK_THRESHOLD: f32 = 0.05;
            const HANGOVER_BUFFERS: u32 = 15;
            let hangover = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
            let hangover_b = hangover.clone();
            let voiced_total = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let voiced_total_b = voiced_total.clone();
            let block = ConcreteBlock::new(move |pcm_buffer: id, _when: id| {
                if pcm_buffer.is_null() {
                    return;
                }
                let n = counter_b.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

                // Compute RMS + peak. AVAudioEngine emits buffers even when the
                // mic is muted or fed silence — they're just zero-filled.
                let frame_count: u32 = msg_send![pcm_buffer, frameLength];
                let chans: *const *const f32 = msg_send![pcm_buffer, floatChannelData];
                let (rms, peak) = if !chans.is_null() && frame_count > 0 {
                    let ch0 = *chans;
                    if ch0.is_null() {
                        (0.0_f32, 0.0_f32)
                    } else {
                        let slice = std::slice::from_raw_parts(ch0, frame_count as usize);
                        let mut sum_sq = 0.0_f64;
                        let mut peak = 0.0_f32;
                        for &s in slice {
                            sum_sq += (s as f64) * (s as f64);
                            let a = s.abs();
                            if a > peak { peak = a; }
                        }
                        let rms = (sum_sq / frame_count as f64).sqrt() as f32;
                        (rms, peak)
                    }
                } else {
                    (0.0_f32, 0.0_f32)
                };

                // VAD: refresh hangover when above threshold.
                let voiced = peak >= PEAK_THRESHOLD;
                let h = if voiced {
                    hangover_b.store(HANGOVER_BUFFERS, std::sync::atomic::Ordering::Relaxed);
                    HANGOVER_BUFFERS
                } else {
                    let cur = hangover_b.load(std::sync::atomic::Ordering::Relaxed);
                    if cur > 0 {
                        hangover_b.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    cur
                };
                let push = h > 0;

                if push {
                    let total = voiced_total_b.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    // Log first voiced buffer + every 25 voiced buffers (~2.5s of voiced audio).
                    if total == 0 || total % 25 == 0 {
                        let peak_db = if peak > 1e-6 { 20.0 * peak.log10() } else { -120.0 };
                        eprintln!(
                            "[mic-tap] voiced #{total} (buf #{n}) peak={peak:.4} ({peak_db:.1} dBFS) hangover={h}"
                        );
                    }
                    rec.append_pcm_buffer(pcm_buffer);
                } else if n == 0 || n % 250 == 0 {
                    // Periodic idle ping so we know the tap is alive.
                    let peak_db = if peak > 1e-6 { 20.0 * peak.log10() } else { -120.0 };
                    eprintln!(
                        "[mic-tap] idle #{n} peak={peak:.4} ({peak_db:.1} dBFS) — below VAD threshold, not pushed"
                    );
                }
            });
            // Move to heap so the block is retainable by AVAudioEngine.
            let block = block.copy();
            let block_ptr: *const block::Block<(id, id), ()> = &*block;
            // Leak the ConcreteBlock into a raw pointer so it survives past
            // this function — AVAudioEngine retains the block, but we want
            // a deterministic owner for cleanup on drop.
            let _block_handle =
                Box::into_raw(Box::new(block)) as *mut std::ffi::c_void;

            let _: () = msg_send![
                input_node,
                installTapOnBus: 0u64
                bufferSize: BUFFER_SIZE_FRAMES
                format: input_format
                block: block_ptr
            ];

            let _: () = msg_send![engine, prepare];
            let mut error: id = nil;
            let started: BOOL = msg_send![engine, startAndReturnError: &mut error];
            // BOOL is `bool` on arm64 but `i8` on x86_64. `bool::from(BOOL)`
            // only impls for the arm64 variant, breaking the Intel cross-
            // compile. `started == NO` is the portable check the rest of
            // the codebase (recognizer.rs) already uses — NO is typed as
            // BOOL so both sides match on either arch.
            if started == NO {
                let _: () = msg_send![input_node, removeTapOnBus: 0u64];
                let _: () = msg_send![pool, drain];
                return Err("AVAudioEngine startAndReturnError failed".into());
            }

            let _: id = msg_send![engine, retain];
            let _: id = msg_send![input_node, retain];

            let _: () = msg_send![pool, drain];

            Ok(Self {
                engine,
                input_node,
                _recognizer: recognizer,
                _block_handle,
                started: true,
            })
        }
    }
}

impl Drop for MicCapture {
    fn drop(&mut self) {
        if !self.started {
            return;
        }
        unsafe {
            let pool = NSAutoreleasePool::new(nil);
            let _: () = msg_send![self.input_node, removeTapOnBus: 0u64];
            let _: () = msg_send![self.engine, stop];
            let _: () = msg_send![self.engine, release];
            let _: () = msg_send![self.input_node, release];
            let _: () = msg_send![pool, drain];
            // Reclaim the leaked block box.
            if !self._block_handle.is_null() {
                let _ = Box::from_raw(
                    self._block_handle
                        as *mut block::RcBlock<(id, id), ()>,
                );
            }
        }
        // Silence unused-import warning on builds that don't reach the
        // NO comparison through a particular path. Numeric `started == 0`
        // is the actual portable check above.
        let _ = NO;
    }
}
