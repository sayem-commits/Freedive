//! In-process neural speech engines:
//! - `WhisperStt`: OpenAI Whisper for **Bangla and English** (`Whisper small Q8` multilingual GGUF by default,
//!   plus optional tiny English-only `tiny.en Q8` GGUF, and legacy FP32 `base.en` if already installed).
//! - `KokoroTts` (`local-ai`): Kokoro-82M TTS on Candle via `any-tts` (pure-Rust phonemizer, no espeak binary needed).

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

#[cfg(feature = "local-ai")]
use super::{TextToSpeech, TtsOutput};

#[cfg(feature = "local-brain")]
use super::SpeechToText;
#[cfg(feature = "local-brain")]
use crate::models::catalog::{stt_bundle, SttPreset};
#[cfg(feature = "local-brain")]
use crate::models::downloader::{bundle_ready, file_ready};

// ============================================================================
// Whisper STT (Candle)
// ============================================================================

#[cfg(feature = "local-brain")]
enum WhisperModel {
    Normal(candle_transformers::models::whisper::model::Whisper),
    Quantized(candle_transformers::models::whisper::quantized_model::Whisper),
}

#[cfg(feature = "local-brain")]
impl WhisperModel {
    fn encoder_forward(
        &mut self,
        mel: &candle_core::Tensor,
        flush_kv_cache: bool,
    ) -> candle_core::Result<candle_core::Tensor> {
        match self {
            Self::Normal(m) => m.encoder.forward(mel, flush_kv_cache),
            Self::Quantized(m) => m.encoder.forward(mel, flush_kv_cache),
        }
    }

    fn decoder_forward(
        &mut self,
        tokens: &candle_core::Tensor,
        audio_features: &candle_core::Tensor,
        flush_kv_cache: bool,
    ) -> candle_core::Result<candle_core::Tensor> {
        match self {
            Self::Normal(m) => m.decoder.forward(tokens, audio_features, flush_kv_cache),
            Self::Quantized(m) => m.decoder.forward(tokens, audio_features, flush_kv_cache),
        }
    }

    fn final_linear(&self, x: &candle_core::Tensor) -> candle_core::Result<candle_core::Tensor> {
        match self {
            Self::Normal(m) => m.decoder.final_linear(x),
            Self::Quantized(m) => m.decoder.final_linear(x),
        }
    }
}

#[cfg(feature = "local-brain")]
pub struct WhisperStt {
    dir: PathBuf,
    pub preset: SttPreset,
    inner: Option<WhisperSession>,
}

#[cfg(feature = "local-brain")]
struct WhisperSession {
    model: WhisperModel,
    cfg: candle_transformers::models::whisper::Config,
    tokenizer: tokenizers::Tokenizer,
    suppress_mask: candle_core::Tensor,
    sot: u32,
    transcribe_tok: u32,
    notimestamps: u32,
    eot: u32,
    device: candle_core::Device,
    mel_filters: Vec<f32>,
}

#[cfg(feature = "local-brain")]
impl WhisperStt {
    pub fn new(models_root: &Path, preset: SttPreset) -> Self {
        Self {
            dir: models_root.join(preset.dir_name()),
            preset,
            inner: None,
        }
    }

    pub fn is_ready(models_root: &Path, preset: SttPreset) -> bool {
        bundle_ready(models_root, &stt_bundle(preset))
    }

    fn ensure_loaded(&mut self) -> Result<()> {
        if self.inner.is_some() {
            return Ok(());
        }
        if !bundle_ready_from_dir(&self.dir, self.preset) {
            bail!(
                "Speech recognition model '{}' is not installed in {}.\nDownload it once with:\n  freedive models download\nOr just the Bangla+English ears (~261 MB):\n  freedive models download multilingual",
                self.preset.label(),
                self.dir.display()
            );
        }
        let cfg_json = std::fs::read_to_string(self.dir.join("config.json"))
            .context("read Whisper config.json")?;
        let cfg: candle_transformers::models::whisper::Config =
            serde_json::from_str(&cfg_json).context("parse Whisper config.json")?;
        let tokenizer = tokenizers::Tokenizer::from_file(self.dir.join("tokenizer.json"))
            .map_err(|e| anyhow::anyhow!("load Whisper tokenizer.json: {e}"))?;

        let mel_bytes: &[u8] = match cfg.num_mel_bins {
            80 => include_bytes!("../../assets/melfilters.bytes"),
            128 => include_bytes!("../../assets/melfilters128.bytes"),
            n => bail!("Unexpected Whisper mel bin count {n}"),
        };
        let mel_filters: Vec<f32> = mel_bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();

        let device = candle_core::Device::Cpu;
        let model = if self.preset.is_quantized() {
            // Weights on disk/download are compact Q8_0 GGUF (~261 MB for small, ~42 MB for tiny.en).
            // `QMatMul` caches `CANDLE_DEQUANTIZE_ALL` in a `thread_local!` on FIRST use in each thread.
            // Loading on a dedicated, short-lived thread with `CANDLE_DEQUANTIZE_ALL=1` dequantizes Whisper's
            // Q8_0 linear weights ONCE into F32 `Tensor` so inference runs via fast BLAS `gemm` (runtime AVX2/FMA
            // or SSE2 on any CPU — no `+avx2` RUSTFLAGS needed), WITHOUT touching `thread_local!` on our main/agent
            // thread (so Qwen's GGUF brain on that thread stays quantized in RAM!).
            let prev_env = std::env::var("CANDLE_DEQUANTIZE_ALL").ok();
            // scope.spawn runs on a REAL new thread (plain scope closure would run on the current thread!).
            let m_res = std::thread::scope(|scope| {
                let handle = scope.spawn(|| -> Result<_> {
                    std::env::set_var("CANDLE_DEQUANTIZE_ALL", "1");
                    let gguf_path = self.dir.join("model.gguf");
                    let vb = candle_transformers::quantized_var_builder::VarBuilder::from_gguf(&gguf_path, &device)
                        .map_err(|e| anyhow::anyhow!("load Whisper GGUF {}: {e}", gguf_path.display()))?;
                    let m = candle_transformers::models::whisper::quantized_model::Whisper::load(&vb, cfg.clone())
                        .map_err(|e| anyhow::anyhow!("load quantized Whisper network weights: {e}"))?;
                    Ok(m)
                });
                handle.join().unwrap_or_else(|_| Err(anyhow::anyhow!("Whisper GGUF loader thread panicked")))
            });
            match &prev_env {
                Some(v) => std::env::set_var("CANDLE_DEQUANTIZE_ALL", v),
                None => std::env::remove_var("CANDLE_DEQUANTIZE_ALL"),
            }
            WhisperModel::Quantized(m_res?)
        } else {
            let weights = self.dir.join("model.safetensors");
            // SAFETY: The file path is verified by SHA-256 against a pinned HF revision, mapped read-only
            // into memory and kept alive on disk for the duration of the process.
            let vb = unsafe {
                candle_nn::VarBuilder::from_mmaped_safetensors(&[weights], candle_core::DType::F32, &device)
            }
            .map_err(|e| anyhow::anyhow!("map Whisper weights {}: {e}", self.dir.display()))?;
            let model = candle_transformers::models::whisper::model::Whisper::load(&vb, cfg.clone())
                .map_err(|e| anyhow::anyhow!("load Whisper network weights: {e}"))?;
            WhisperModel::Normal(model)
        };

        let token = |s: &str| -> Result<u32> {
            tokenizer
                .token_to_id(s)
                .ok_or_else(|| anyhow::anyhow!("Whisper tokenizer missing special token {s}"))
        };
        let sot = token(candle_transformers::models::whisper::SOT_TOKEN)?;
        let transcribe_tok = token(candle_transformers::models::whisper::TRANSCRIBE_TOKEN)?;
        let notimestamps = token(candle_transformers::models::whisper::NO_TIMESTAMPS_TOKEN)?;
        let eot = token(candle_transformers::models::whisper::EOT_TOKEN)?;

        let mut suppress = vec![0f32; cfg.vocab_size];
        for &t in &cfg.suppress_tokens {
            if (t as usize) < suppress.len() {
                suppress[t as usize] = f32::NEG_INFINITY;
            }
        }
        for name in candle_transformers::models::whisper::NO_SPEECH_TOKENS {
            if let Some(tid) = tokenizer.token_to_id(name) {
                if (tid as usize) < suppress.len() {
                    suppress[tid as usize] = f32::NEG_INFINITY;
                }
            }
        }
        for id in [sot, transcribe_tok] {
            if (id as usize) < suppress.len() {
                suppress[id as usize] = f32::NEG_INFINITY;
            }
        }
        if self.preset.multilingual() {
            // Whisper's 99 language-tag tokens sit strictly between `<|startoftranscript|>` and `<|transcribe|>`.
            // We push the chosen `<|bn|>` or `<|en|>` directly in the prompt (input tokens are not masked by
            // `suppress_mask`), and mask language tags from OUTPUT logits so decoding never jumps into Hindi,
            // Urdu, Assamese, Chinese, etc. mid-sentence — only Bangla or English comes out.
            let end = transcribe_tok.saturating_sub(1).min(suppress.len() as u32);
            for tid in (sot + 1)..end {
                suppress[tid as usize] = f32::NEG_INFINITY;
            }
        }
        let suppress_mask = candle_core::Tensor::new(suppress.as_slice(), &device)?;

        self.inner = Some(WhisperSession {
            model,
            cfg,
            tokenizer,
            suppress_mask,
            sot,
            transcribe_tok,
            notimestamps,
            eot,
            device,
            mel_filters,
        });
        Ok(())
    }

    fn transcribe_chunk(&mut self, pcm16k: &[f32], lang: &str) -> Result<String> {
        self.ensure_loaded()?;
        let s = self.inner.as_mut().unwrap();
        use candle_core::{IndexOp, Tensor};
        use candle_transformers::models::whisper as w;

        // Pad or slice to at most 30 seconds so positional embeddings are never exceeded.
        let max_samples = 30 * w::SAMPLE_RATE;
        let slice_pcm: &[f32] = if pcm16k.len() > max_samples { &pcm16k[..max_samples] } else { pcm16k };
        let mel = w::audio::pcm_to_mel(&s.cfg, slice_pcm, &s.mel_filters);
        let src_frames = mel.len() / s.cfg.num_mel_bins;
        let target_frames = s.cfg.max_source_positions * 2; // conv2 stride is 2 -> 1500 positions after conv
        let mut mel_buf = vec![0f32; s.cfg.num_mel_bins * target_frames];
        let copy_frames = src_frames.min(target_frames);
        for m in 0..s.cfg.num_mel_bins {
            let src_off = m * src_frames;
            let dst_off = m * target_frames;
            mel_buf[dst_off..dst_off + copy_frames]
                .copy_from_slice(&mel[src_off..src_off + copy_frames]);
        }
        let mel_tensor = Tensor::from_vec(mel_buf, (1, s.cfg.num_mel_bins, target_frames), &s.device)?;
        let audio_features = s
            .model
            .encoder_forward(&mel_tensor, true)
            .map_err(|e| anyhow::anyhow!("Whisper audio encoder error: {e}"))?;

        if !self.preset.multilingual() && crate::config::normalize_stt_language(lang) == Some("bn") {
            bail!(
                "English-only model '{}' cannot recognize Bangla speech (its vocabulary has only English tags). Use the Bangla+English Whisper small Q8 model (~261 MB total) with:
  freedive models download multilingual
  freedive config set speech_model multilingual",
                self.preset.label()
            );
        }
        let mut tokens = vec![s.sot];
        if self.preset.multilingual() {
            match crate::config::normalize_stt_language(lang).unwrap_or("auto") {
                "bn" => {
                    let lid = s.tokenizer.token_to_id("<|bn|>").ok_or_else(|| anyhow::anyhow!("Whisper tokenizer missing <|bn|>"))?;
                    tokens.push(lid);
                }
                "en" => {
                    let lid = s.tokenizer.token_to_id("<|en|>").ok_or_else(|| anyhow::anyhow!("Whisper tokenizer missing <|en|>"))?;
                    tokens.push(lid);
                }
                _ => {
                    // "auto": score ONLY Bangla (`<|bn|>`) and English (`<|en|>`) — faster and far less
                    // prone to misdetecting Bangla as another language than scanning ~99 tokens.
                    let lid = detect_language_token(s, &audio_features)?;
                    tokens.push(lid);
                }
            }
        }
        tokens.push(s.transcribe_tok);
        tokens.push(s.notimestamps);

        let max_tokens = (s.cfg.max_target_positions / 2).min(160);
        let mut generated = Vec::new();
        for step in 0..max_tokens {
            let tt = Tensor::new(tokens.as_slice(), &s.device)?.unsqueeze(0)?;
            let ys = s
                .model
                .decoder_forward(&tt, &audio_features, step == 0)
                .map_err(|e| anyhow::anyhow!("Whisper decoder error: {e}"))?;
            let (_, seq_len, _) = ys.dims3()?;
            let logits = s
                .model
                .final_linear(&ys.i((..1, seq_len - 1..))?)?
                .i(0)?
                .i(0)?
                .broadcast_add(&s.suppress_mask)?;

            // Mild repetition penalty against loops on quiet clips.
            let logits = if !tokens.is_empty() {
                candle_transformers::utils::apply_repeat_penalty(&logits, 1.1, &tokens)
                    .unwrap_or(logits)
            } else {
                logits
            };
            let vals: Vec<f32> = logits.to_vec1()?;
            let next_token = vals
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(i, _)| i as u32)
                .unwrap_or(s.eot);

            tokens.push(next_token);
            if next_token == s.eot {
                break;
            }
            if next_token > s.notimestamps {
                continue; // skip timestamp/special tokens in visible transcript
            }
            generated.push(next_token);
        }

        let text = s
            .tokenizer
            .decode(&generated, true)
            .map_err(|e| anyhow::anyhow!("Whisper decode text: {e}"))?;
        Ok(super::clean_transcript(&text))
    }
}

#[cfg(feature = "local-brain")]
fn detect_language_token(
    s: &mut WhisperSession,
    audio_features: &candle_core::Tensor,
) -> anyhow::Result<u32> {
    // Restricted to the 2 supported spoken languages: English and Bangla.
    const LANG_CODES: &[&str] = &["en", "bn"];
    use candle_core::{IndexOp, Tensor};
    let tt = Tensor::new(&[s.sot], &s.device)?.unsqueeze(0)?;
    let ys = s
        .model
        .decoder_forward(&tt, audio_features, true)
        .map_err(|e| anyhow::anyhow!("Whisper language detection decoder: {e}"))?;
    let (_, seq_len, _) = ys.dims3()?;
    let logits = s
        .model
        .final_linear(&ys.i((..1, seq_len - 1..))?)?
        .i(0)?
        .i(0)?;
    let vals: Vec<f32> = logits.to_vec1()?;
    let mut best_id = s.tokenizer.token_to_id("<|en|>").unwrap_or(s.sot);
    let mut best_val = f32::NEG_INFINITY;
    for code in LANG_CODES {
        if let Some(id) = s.tokenizer.token_to_id(&format!("<|{code}|>")) {
            if let Some(&v) = vals.get(id as usize) {
                if v > best_val {
                    best_val = v;
                    best_id = id;
                }
            }
        }
    }
    Ok(best_id)
}

#[cfg(feature = "local-brain")]
impl SpeechToText for WhisperStt {
    fn transcribe(&mut self, samples: &[f32], sample_rate: u32, language: &str) -> Result<String> {
        if samples.is_empty() {
            return Ok(String::new());
        }
        let pcm16k = if sample_rate != 16_000 {
            crate::speech::dsp::resample(samples, sample_rate, 16_000)
        } else {
            samples.to_vec()
        };
        // Process in <=30s chunks so longer recordings still transcribe completely.
        let chunk_len = 30 * 16_000usize;
        if pcm16k.len() <= chunk_len {
            return self.transcribe_chunk(&pcm16k, language);
        }
        let mut full = String::new();
        let mut start = 0usize;
        while start < pcm16k.len() {
            let end = (start + chunk_len).min(pcm16k.len());
            let part = self.transcribe_chunk(&pcm16k[start..end], language)?;
            if !part.trim().is_empty() {
                if !full.is_empty() {
                    full.push(' ');
                }
                full.push_str(part.trim());
            }
            if end - start < chunk_len / 4 {
                break;
            }
            start = end;
        }
        Ok(crate::speech::clean_transcript(&full))
    }
}

#[cfg(feature = "local-brain")]
fn bundle_ready_from_dir(dir: &Path, preset: SttPreset) -> bool {
    stt_bundle(preset).files.iter().all(|f| file_ready(dir, f))
}

// ============================================================================
// Kokoro TTS (any-tts, pure Rust G2P — no external espeak binary)
// ============================================================================

#[cfg(feature = "local-ai")]
pub struct KokoroTts {
    dir: PathBuf,
    model: Option<any_tts::models::kokoro::KokoroModel>,
}

#[cfg(feature = "local-ai")]
impl KokoroTts {
    pub fn new(models_root: &Path) -> Self {
        Self {
            dir: crate::models::catalog::voice_bundle().dir(models_root),
            model: None,
        }
    }

    pub fn is_ready(models_root: &Path) -> bool {
        crate::models::downloader::bundle_ready(models_root, &crate::models::catalog::voice_bundle())
    }

    fn ensure_loaded(&mut self) -> Result<()> {
        if self.model.is_some() {
            return Ok(());
        }
        let b = crate::models::catalog::voice_bundle();
        if !crate::models::downloader::bundle_ready(&self.dir.parent().unwrap_or(&self.dir), &b) {
            // Check directly in dir too:
            if !b.files.iter().all(|f| crate::models::downloader::file_ready(&self.dir, f)) {
                bail!(
                    "Kokoro voice model isn't installed in {}. Run:\n  freedive models download voice\nOr choose a voice & press Download in the Freedive window.",
                    self.dir.display()
                );
            }
        }
        use any_tts::{DeviceSelection, ModelType, TtsConfig};
        let cfg = TtsConfig::new(ModelType::Kokoro)
            .with_device(DeviceSelection::Cpu)
            .with_dtype(any_tts::DType::F32)
            .with_model_path(self.dir.to_string_lossy().into_owned())
            .with_config_file(self.dir.join("config.json"))
            .with_weight_file(self.dir.join("kokoro-v1_0.pth"))
            .with_voices_dir(self.dir.join("voices"));
        let model = <any_tts::models::kokoro::KokoroModel as any_tts::traits::TtsModel>::load(cfg)
            .map_err(|e| anyhow::anyhow!("Failed to load Kokoro TTS model: {e}"))?;
        self.model = Some(model);
        Ok(())
    }
}

#[cfg(feature = "local-ai")]
impl TextToSpeech for KokoroTts {
    fn synthesize(&mut self, text: &str, voice: &str, speed: f32) -> Result<TtsOutput> {
        self.ensure_loaded()?;
        use any_tts::SynthesisRequest;
        use any_tts::traits::TtsModel;

        let voice_choice = crate::models::catalog::find_voice(voice);
        let lang = voice_choice.language;
        let request = SynthesisRequest::new(text.trim())
            .with_language(lang)
            .with_voice(voice_choice.id)
            .with_speed(speed.clamp(0.5, 2.0) as f64);

        let audio = self
            .model
            .as_ref()
            .unwrap()
            .synthesize(&request)
            .map_err(|e| anyhow::anyhow!("Kokoro synthesis failed: {e}"))?;
        Ok(TtsOutput {
            samples: audio.samples,
            sample_rate: audio.sample_rate,
        })
    }

    fn voices(&self) -> Vec<String> {
        crate::models::catalog::VOICE_CHOICES.iter().map(|v| v.id.to_string()).collect()
    }
}
