//! In-process neural speech engines:
//! - `WhisperStt` (`local-brain`): OpenAI Whisper (tiny.en / base.en / small multilingual incl. Bangla) on Candle.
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
use crate::models::downloader::bundle_ready;

// ============================================================================
// Whisper STT (Candle)
// ============================================================================

#[cfg(feature = "local-brain")]
pub struct WhisperStt {
    dir: PathBuf,
    pub preset: SttPreset,
    inner: Option<WhisperSession>,
}

#[cfg(feature = "local-brain")]
struct WhisperSession {
    model: candle_transformers::models::whisper::model::Whisper,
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
                "Speech recognition model '{}' is not installed in {}.\nDownload it with: freedive models download ears   (or `freedive models download multilingual` for Bangla / 99 languages, ~967 MB)",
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
        let weights = self.dir.join("model.safetensors");
        // SAFETY: The file path is verified by SHA-256 against a pinned HF revision, mapped read-only
        // into memory and kept alive on disk for the duration of the process.
        let vb = unsafe {
            candle_nn::VarBuilder::from_mmaped_safetensors(&[weights], candle_core::DType::F32, &device)
        }
        .map_err(|e| anyhow::anyhow!("map Whisper weights {}: {e}", self.dir.display()))?;
        let model = candle_transformers::models::whisper::model::Whisper::load(&vb, cfg.clone())
            .map_err(|e| anyhow::anyhow!("load Whisper network weights: {e}"))?;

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
            .encoder
            .forward(&mel_tensor, true)
            .map_err(|e| anyhow::anyhow!("Whisper audio encoder error: {e}"))?;

        let mut tokens = vec![s.sot];
        let multilingual = self.preset.multilingual();
        if multilingual {
            let mut chosen_lang = lang.trim().trim_matches('|').trim_matches('<').trim_matches('>').to_ascii_lowercase();
            if chosen_lang.is_empty() || chosen_lang == "default" {
                chosen_lang = "en".into();
            }
            if chosen_lang != "auto" {
                if let Some(lid) = s.tokenizer.token_to_id(&format!("<|{chosen_lang}|>")) {
                    tokens.push(lid);
                } else {
                    bail!("Whisper doesn't know language code '{chosen_lang}' (use en, bn, hi, ja, etc., or 'auto').");
                }
            } else {
                // Auto-detect language by scoring language tokens on initial prompt.
                let lid = detect_language_token(s, &audio_features)?;
                tokens.push(lid);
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
                .decoder
                .forward(&tt, &audio_features, step == 0)
                .map_err(|e| anyhow::anyhow!("Whisper decoder error: {e}"))?;
            let (_, seq_len, _) = ys.dims3()?;
            let logits = s
                .model
                .decoder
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
                continue; // skip timestamp tokens in visible transcript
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
    const LANG_CODES: &[&str] = &[
        "en", "zh", "de", "es", "ru", "ko", "fr", "ja", "pt", "tr", "pl", "ca", "nl", "ar", "sv",
        "it", "id", "hi", "fi", "vi", "he", "uk", "el", "ms", "cs", "ro", "da", "hu", "ta", "no",
        "th", "ur", "hr", "bg", "lt", "la", "mi", "ml", "cy", "sk", "te", "fa", "lv", "bn", "sr",
        "az", "sl", "kn", "et", "mk", "br", "eu", "is", "hy", "ne", "mn", "bs", "kk", "sq", "sw",
        "gl", "mr", "pa", "si", "km", "sn", "yo", "so", "af", "oc", "ka", "be", "tg", "sd", "gu",
        "am", "yi", "lo", "uz", "fo", "ht", "ps", "tk", "nn", "mt", "sa", "lb", "my", "bo", "tl",
        "mg", "as", "tt", "haw", "ln", "ha", "ba", "jw", "su",
    ];
    use candle_core::{IndexOp, Tensor};
    let tt = Tensor::new(&[s.sot], &s.device)?.unsqueeze(0)?;
    let ys = s
        .model
        .decoder
        .forward(&tt, audio_features, true)
        .map_err(|e| anyhow::anyhow!("Whisper language detection decoder: {e}"))?;
    let (_, seq_len, _) = ys.dims3()?;
    let logits = s
        .model
        .decoder
        .final_linear(&ys.i((..1, seq_len - 1..))?)?
        .i(0)?
        .i(0)?;
    let vals: Vec<f32> = logits.to_vec1()?;
    let mut best_id = s.tokenizer.token_to_id("<|en|>").unwrap_or(50259);
    let mut best_val = f32::MIN;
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
            // Slide forward 2s overlap to not cut a word at the boundary? Simpler non-overlapping windows.
            start = end;
        }
        Ok(crate::speech::clean_transcript(&full))
    }
}

#[cfg(feature = "local-brain")]
fn bundle_ready_from_dir(_dir: &Path, _preset: SttPreset) -> bool {
    _dir.join("model.safetensors").exists()
        && _dir.join("config.json").exists()
        && _dir.join("tokenizer.json").exists()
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
