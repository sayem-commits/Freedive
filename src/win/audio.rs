//! Windows 10 microphone capture and speaker playback via cpal / WASAPI (in-process, no Python/audio servers).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream};

use crate::cancel::CancelToken;
use crate::speech::dsp::{mix_interleaved_to_mono, resample};
use crate::speech::vad::{VadConfig, VadSession};
use crate::speech::AudioDevice;
use crate::lock;

pub struct WinAudio;

impl Default for WinAudio {
    fn default() -> Self {
        WinAudio
    }
}

struct PlaybackShared {
    samples: Vec<f32>,
    pos: usize,
}

struct VadBuffer {
    raw: Vec<f32>,
}

impl AudioDevice for WinAudio {
    fn is_available(&self) -> bool {
        let host = cpal::default_host();
        host.default_input_device().is_some()
    }

    fn play(&self, samples: &[f32], sample_rate: u32, cancel: &CancelToken, on_progress: &dyn Fn() -> bool) -> Result<bool> {
        if samples.is_empty() {
            return Ok(true);
        }
        let host = cpal::default_host();
        let device = host.default_output_device().context("No default speaker / audio output device found on this PC")?;
        let supported = device.default_output_config().context("Query default speaker audio format")?;
        let fmt = supported.sample_format();
        let cfg = supported.config();
        let out_sr = cfg.sample_rate.0;
        let channels = cfg.channels as usize;

        let resampled = if out_sr != sample_rate {
            resample(samples, sample_rate, out_sr)
        } else {
            samples.to_vec()
        };
        let shared = Arc::new(Mutex::new(PlaybackShared { samples: resampled, pos: 0 }));
        let finished = Arc::new(AtomicBool::new(false));

        macro_rules! make_out_stream {
            ($sample_ty:ty, $convert:expr) => {{
                let state = shared.clone();
                let fin = finished.clone();
                let conv = $convert;
                device.build_output_stream(
                    &cfg,
                    move |out: &mut [$sample_ty], _: &cpal::OutputCallbackInfo| {
                        let mut s = lock(&state);
                        for frame in out.chunks_mut(channels.max(1)) {
                            let v = if s.pos < s.samples.len() {
                                let val = s.samples[s.pos];
                                s.pos += 1;
                                val
                            } else {
                                fin.store(true, Ordering::Release);
                                0.0
                            };
                            for ch in frame.iter_mut() {
                                *ch = conv(v);
                            }
                        }
                    },
                    move |err| {
                        eprintln!("[Freedive audio out] {err}");
                    },
                    None,
                )
            }};
        }

        let stream: Stream = match fmt {
            SampleFormat::F32 => make_out_stream!(f32, |v: f32| v)?,
            SampleFormat::I16 => make_out_stream!(i16, |v: f32| (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?,
            SampleFormat::U16 => make_out_stream!(u16, |v: f32| ((v.clamp(-1.0, 1.0) * 0.5 + 0.5) * u16::MAX as f32) as u16)?,
            other => {
                let _ = other;
                bail!("Unsupported default speaker sample format {other:?}");
            }
        };

        stream.play().context("Start speaker playback stream")?;
        let start = Instant::now();
        loop {
            if cancel.is_cancelled() || on_progress() || super::hotkeys::millis_since_physical_input() < 1500 {
                // Human touched keyboard/mouse while speaking: barge-in — yield speaker immediately.
                let _ = stream.pause();
                drop(stream);
                return Ok(false);
            }
            if finished.load(Ordering::Acquire) {
                // Let the final audio buffer flush briefly.
                std::thread::sleep(Duration::from_millis(60));
                let _ = stream.pause();
                drop(stream);
                return Ok(true);
            }
            // Safety bound: longest clip (say 1200 chars ~ 90 s) + margin.
            if start.elapsed() > Duration::from_secs(120) {
                let _ = stream.pause();
                drop(stream);
                return Ok(true);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn capture_utterance(&self, vad_cfg: VadConfig, _prompt_played: bool, cancel: &CancelToken) -> Result<Vec<f32>> {
        let host = cpal::default_host();
        let device = host.default_input_device().ok_or_else(|| {
            anyhow::anyhow!(
                "No microphone found. Connect a microphone and check Windows Settings → Privacy → Microphone (Microphone access must be On)."
            )
        })?;
        let supported = device.default_input_config().context("Query default microphone audio format (check Windows microphone privacy permission)")?;
        let fmt = supported.sample_format();
        let cfg = supported.config();
        let in_sr = cfg.sample_rate.0.max(8000);
        let channels = cfg.channels as usize;

        let shared = Arc::new(Mutex::new(VadBuffer { raw: Vec::with_capacity(8192) }));

        macro_rules! make_in_stream {
            ($sample_ty:ty, $conv:expr) => {{
                let buf = shared.clone();
                let conv = $conv;
                device.build_input_stream(
                    &cfg,
                    move |data: &[$sample_ty], _: &cpal::InputCallbackInfo| {
                        let mono_interleaved: Vec<f32> = data.iter().map(|&s| conv(s)).collect();
                        let mono = mix_interleaved_to_mono(&mono_interleaved, channels);
                        let mut b = lock(&buf);
                        b.raw.extend_from_slice(&mono);
                        // Never let callback-side memory grow unbounded (cap at ~10 seconds).
                        let cap = (in_sr as usize) * 10;
                        if b.raw.len() > cap {
                            let drop_n = b.raw.len() - cap;
                            b.raw.drain(..drop_n);
                        }
                    },
                    move |err| {
                        eprintln!("[Freedive microphone] {err}");
                    },
                    None,
                )
            }};
        }

        let stream: Stream = match fmt {
            SampleFormat::F32 => make_in_stream!(f32, |v: f32| v)?,
            SampleFormat::I16 => make_in_stream!(i16, |v: i16| (v as f32) / (i16::MAX as f32))?,
            SampleFormat::U16 => make_in_stream!(u16, |v: u16| ((v as f32) - 32768.0) / 32768.0)?,
            other => {
                let _ = other;
                bail!("Unsupported default microphone sample format {other:?}");
            }
        };

        stream.play().context("Start microphone stream (is Microphone privacy access enabled in Windows Settings?)")?;

        let mut vad = VadSession::new(vad_cfg);
        let started = Instant::now();
        let silence_timeout_ms: u64 = vad.cfg.max_utterance_ms + 20_000;
        // Overall listen window without speech: 25 seconds so user can take a breath after prompt.
        let mut heard_any = false;

        loop {
            if cancel.is_cancelled() {
                let _ = stream.pause();
                drop(stream);
                bail!("Voice input cancelled.");
            }
            std::thread::sleep(Duration::from_millis(20));

            let fresh: Vec<f32> = {
                let mut b = lock(&shared);
                std::mem::take(&mut b.raw)
            };
            if !fresh.is_empty() {
                let chunk_16k = if in_sr != vad_cfg.sample_rate {
                    resample(&fresh, in_sr, vad_cfg.sample_rate)
                } else {
                    fresh
                };
                let step = vad.push(&chunk_16k);
                if step.speech_active || vad.speech_duration_ms() > 0 {
                    heard_any = true;
                }
                if let Some(utt) = step.finished_utterance {
                    let _ = stream.pause();
                    drop(stream);
                    return Ok(utt);
                }
            }

            if !heard_any && started.elapsed() > Duration::from_secs(25) {
                let _ = stream.pause();
                drop(stream);
                bail!("No speech heard within 25 seconds (check Windows Settings → Privacy → Microphone).");
            }
            if heard_any && started.elapsed() > Duration::from_millis(silence_timeout_ms) {
                let utterance = vad.finish_now().unwrap_or_default();
                let _ = stream.pause();
                drop(stream);
                if utterance.is_empty() {
                    bail!("Didn't catch clear speech — please try again.");
                }
                return Ok(utterance);
            }
        }
    }
}
