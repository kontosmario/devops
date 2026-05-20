// Audio capture via cpal. On Windows, cpal exposes WASAPI loopback by opening
// an INPUT stream on the default OUTPUT device — no extra config needed. The
// same module also opens the default INPUT device for mic capture (currently
// unused — see spike note in main.rs).
//
// Each callback:
//   1. Downmix to mono (mean of channels).
//   2. Resample to 16 kHz (linear interpolation — STT doesn't need pristine).
//   3. Send the f32 mono 16k buffer via the mpsc channel to ws.rs.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use std::error::Error;
use tokio::sync::mpsc;

const TARGET_SAMPLE_RATE: u32 = 16_000;

pub struct AudioCapture {
    _system_stream: Stream,
    _mic_stream: Option<Stream>,
}

pub fn start(
    system_tx: mpsc::Sender<Vec<f32>>,
    _mic_tx: mpsc::Sender<Vec<f32>>,
) -> Result<AudioCapture, Box<dyn Error>> {
    let host = cpal::default_host();

    // ── System audio (WASAPI loopback on Windows) ─────────────────────────
    //
    // On Windows, cpal::Host::default_output_device() + an INPUT stream
    // automatically uses WASAPI loopback. On macOS/Linux this code path
    // would NOT capture system audio (cpal doesn't implement loopback there),
    // but this crate is Windows-only.
    let sys_device = host
        .default_output_device()
        .ok_or("no default output device for loopback")?;
    eprintln!(
        "[audio] system loopback device: {}",
        sys_device.name().unwrap_or_else(|_| "<unknown>".into())
    );

    let sys_config = sys_device.default_input_config().or_else(|_| {
        // Fallback: some drivers don't expose a default input config on the
        // output device; reuse the default output config instead — cpal will
        // still build an input stream against it for loopback.
        sys_device.default_output_config()
    })?;
    eprintln!(
        "[audio] system config: {} Hz, {} ch, {:?}",
        sys_config.sample_rate().0,
        sys_config.channels(),
        sys_config.sample_format()
    );

    let sys_stream = build_input_stream(
        &sys_device,
        sys_config.sample_format(),
        sys_config.into(),
        system_tx,
        "system",
    )?;
    sys_stream.play()?;

    // ── Mic input (unused for spike-1) ────────────────────────────────────
    //
    // TODO: second WebSocket for mic capture. For now we open the device so
    // that adding the second WS later only requires plumbing a tx through.
    let mic_stream = match host.default_input_device() {
        Some(mic_device) => {
            eprintln!(
                "[audio] mic device: {}",
                mic_device.name().unwrap_or_else(|_| "<unknown>".into())
            );
            let mic_config = mic_device.default_input_config()?;
            eprintln!(
                "[audio] mic config: {} Hz, {} ch, {:?}",
                mic_config.sample_rate().0,
                mic_config.channels(),
                mic_config.sample_format()
            );
            let s = build_input_stream(
                &mic_device,
                mic_config.sample_format(),
                mic_config.into(),
                _mic_tx,
                "mic",
            )?;
            s.play()?;
            Some(s)
        }
        None => {
            eprintln!("[audio] no default input device — mic capture disabled");
            None
        }
    };

    Ok(AudioCapture {
        _system_stream: sys_stream,
        _mic_stream: mic_stream,
    })
}

fn build_input_stream(
    device: &cpal::Device,
    sample_format: SampleFormat,
    config: StreamConfig,
    tx: mpsc::Sender<Vec<f32>>,
    label: &'static str,
) -> Result<Stream, Box<dyn Error>> {
    let channels = config.channels as usize;
    let sample_rate = config.sample_rate.0;

    let err_fn = move |err| {
        eprintln!("[audio:{}] stream error: {}", label, err);
    };

    let stream = match sample_format {
        SampleFormat::F32 => device.build_input_stream(
            &config,
            move |data: &[f32], _| {
                let mono16k = downmix_and_resample(data, channels, sample_rate);
                // Non-blocking; if the channel is full we drop this buffer
                // rather than blocking the cpal audio thread.
                let _ = tx.try_send(mono16k);
            },
            err_fn,
            None,
        )?,
        SampleFormat::I16 => device.build_input_stream(
            &config,
            move |data: &[i16], _| {
                let floats: Vec<f32> = data.iter().map(|s| *s as f32 / 32768.0).collect();
                let mono16k = downmix_and_resample(&floats, channels, sample_rate);
                let _ = tx.try_send(mono16k);
            },
            err_fn,
            None,
        )?,
        SampleFormat::U16 => device.build_input_stream(
            &config,
            move |data: &[u16], _| {
                let floats: Vec<f32> = data
                    .iter()
                    .map(|s| (*s as f32 - 32768.0) / 32768.0)
                    .collect();
                let mono16k = downmix_and_resample(&floats, channels, sample_rate);
                let _ = tx.try_send(mono16k);
            },
            err_fn,
            None,
        )?,
        other => return Err(format!("unsupported sample format: {:?}", other).into()),
    };

    Ok(stream)
}

/// Downmix interleaved multi-channel f32 to mono, then resample to 16 kHz.
/// Linear interpolation between adjacent input samples — adequate for STT.
fn downmix_and_resample(interleaved: &[f32], channels: usize, src_rate: u32) -> Vec<f32> {
    if interleaved.is_empty() || channels == 0 {
        return Vec::new();
    }
    // Mono mean.
    let frame_count = interleaved.len() / channels;
    let mut mono = Vec::with_capacity(frame_count);
    for i in 0..frame_count {
        let mut sum = 0.0_f32;
        for c in 0..channels {
            sum += interleaved[i * channels + c];
        }
        mono.push(sum / channels as f32);
    }

    if src_rate == TARGET_SAMPLE_RATE {
        return mono;
    }

    // Linear-interp resample.
    let ratio = src_rate as f32 / TARGET_SAMPLE_RATE as f32;
    let out_len = (frame_count as f32 / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = i as f32 * ratio;
        let idx = src_pos.floor() as usize;
        let frac = src_pos - idx as f32;
        let a = mono[idx];
        let b = if idx + 1 < mono.len() {
            mono[idx + 1]
        } else {
            a
        };
        out.push(a + (b - a) * frac);
    }
    out
}
