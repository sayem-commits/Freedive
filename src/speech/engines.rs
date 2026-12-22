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
    suppress_ids: Vec<u32>,
    sot: u32,
    transcribe_tok: u32,
    notimestamps: u32,
    timestamp_begin: u32,
    no_speech_id: Option<u32>,
    space_token: Option<u32>,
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

        let timestamp_begin = notimestamps + 1;
        let no_speech_id = candle_transformers::models::whisper::NO_SPEECH_TOKENS
            .iter()
            .find_map(|name| tokenizer.token_to_id(name));
        let space_token = tokenizer
            .encode(" ", false)
            .ok()
            .and_then(|enc| enc.get_ids().first().copied());

        // Output suppression (prompt input tokens are unaffected):
        // - `cfg.suppress_tokens` from HF config.json (non-speech symbols etc.)
        // - every control/language tag in `sot..timestamp_begin` (`<|startoftranscript|>`, all 99 language
        //   tags including Hindi `<|hi|>`, `<|translate|>`, `<|transcribe|>` when not in prompt,
        //   `<|startoflm|>`, `<|startofprev|>`, `<|nocaptions|>`, `<|notimestamps|>`).
        // Leaves ONLY plain text tokens (`t < eot`), `<|endoftext|>` (`eot`) and timestamps
        // (`>= timestamp_begin`), so decoding never jumps to Hindi, Urdu, Tamil, etc.
        let mut suppress = std::collections::BTreeSet::<u32>::new();
        for &t in &cfg.suppress_tokens {
            if (t as usize) < cfg.vocab_size {
                suppress.insert(t);
            }
        }
        for tid in sot..timestamp_begin {
            suppress.insert(tid);
        }
        suppress.remove(&eot);
        let suppress_ids: Vec<u32> = suppress.into_iter().collect();

        self.inner = Some(WhisperSession {
            model,
            cfg,
            tokenizer,
            suppress_ids,
            sot,
            transcribe_tok,
            notimestamps,
            timestamp_begin,
            no_speech_id,
            space_token,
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

        if !self.preset.multilingual() && crate::config::normalize_stt_language(lang) == Some("bn") {
            bail!(
                "English-only model '{}' cannot recognize Bangla speech (its vocabulary has only English tags). Use the Bangla+English Whisper small Q8 model (~261 MB total) with:\n  freedive models download multilingual\n  freedive config set speech_model multilingual",
                self.preset.label()
            );
        }

        // Slice to at most 30 seconds so positional embeddings are never exceeded.
        let max_samples = w::N_SAMPLES;
        let slice_pcm: &[f32] = if pcm16k.len() > max_samples { &pcm16k[..max_samples] } else { pcm16k };
        let mel = w::audio::pcm_to_mel(&s.cfg, slice_pcm, &s.mel_filters);
        let src_frames = mel.len() / s.cfg.num_mel_bins;
        let target_frames = s.cfg.max_source_positions * 2; // conv2 stride 2 -> 1500 encoder positions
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

        // Canonical OpenAI `model.transcribe()` mode keeps timestamps on; opt-in `FD_STT_NO_TIMESTAMPS`
        // switches to `<|notimestamps|>` decoding for diagnostics.
        let without_timestamps = std::env::var_os("FD_STT_NO_TIMESTAMPS").is_some();
        let mut prompt = vec![s.sot];
        // Bangla output path (multilingual model only): the Q8 GGUF + Candle decoder does not
        // reliably GENERATE Bengali script — free-running `<|bn|>` decoding collapses into
        // single-syllable repetition loops (greedy, byte-constrained greedy, and beam search all
        // degenerate on real Bengali speech, while teacher-forcing a reference transcript scores
        // well). The same decoder, prompted with `<|hi|>`, tracks Bengali audio phonetically and
        // emits coherent Devanagari. Devanagari and Bengali share the ISCII code layout (Bengali
        // codepoints = Devanagari + 0x80 for nearly every letter/sign), so Bangla speech is
        // decoded in Devanagari mode and transliterated back to Bengali script at the end.
        let mut bengali_output = false;
        if self.preset.multilingual() {
            match crate::config::normalize_stt_language(lang).unwrap_or("auto") {
                "bn" => {
                    bengali_output = true;
                    let lid = s.tokenizer.token_to_id("<|hi|>").ok_or_else(|| anyhow::anyhow!("Whisper tokenizer missing <|hi|>"))?;
                    prompt.push(lid);
                }
                "en" => {
                    let lid = s.tokenizer.token_to_id("<|en|>").ok_or_else(|| anyhow::anyhow!("Whisper tokenizer missing <|en|>"))?;
                    prompt.push(lid);
                }
                _ => {
                    // "auto": score ONLY Bangla (`<|bn|>`) and English (`<|en|>`) — fast and scoped
                    // to the two spoken languages Freedive supports. A Bangla detection takes the
                    // same Devanagari-decode + transliterate path as an explicit "bn" request.
                    let lid = detect_language_token(s, &audio_features)?;
                    if Some(lid) == s.tokenizer.token_to_id("<|bn|>") {
                        bengali_output = true;
                        let hi_lid = s.tokenizer.token_to_id("<|hi|>").ok_or_else(|| anyhow::anyhow!("Whisper tokenizer missing <|hi|>"))?;
                        prompt.push(hi_lid);
                    } else {
                        prompt.push(lid);
                    }
                }
            }
            prompt.push(s.transcribe_tok);
        }
        // The Bangla transliteration path always uses `<|notimestamps|>` decoding (the mode the
        // phonetic Devanagari output was validated in); English keeps canonical timestamp mode
        // unless the diagnostic env override is set.
        let notimestamps_mode = without_timestamps || bengali_output;
        if notimestamps_mode {
            prompt.push(s.notimestamps);
        }

        let sample_begin = prompt.len();
        let mut tokens = prompt;
        let max_tokens = (s.cfg.max_target_positions / 2).min(224);
        let ts_begin = s.timestamp_begin as usize;
        let eot_idx = s.eot as usize;
        let ts_begin_u32 = s.timestamp_begin;
        let mut sum_logprob = 0f64;
        let mut gen_count = 0usize;
        let mut no_speech_prob = 0f64;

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
                .i(0)?;
            let mut vals: Vec<f32> = logits.to_vec1()?;
            for v in vals.iter_mut() {
                if v.is_nan() {
                    *v = f32::NEG_INFINITY;
                }
            }

            // Measure no-speech probability on raw logits at position `sot` on step 0, BEFORE applying
            // suppression masks (mirrors OpenAI Whisper's silence check).
            if step == 0 {
                if let Some(ns_id) = s.no_speech_id {
                    if (ns_id as usize) < vals.len() {
                        let m = vals.iter().fold(f32::NEG_INFINITY, |acc, &v| acc.max(v));
                        let denom: f64 = vals.iter().map(|&v| ((v - m) as f64).exp()).sum();
                        no_speech_prob = ((vals[ns_id as usize] - m) as f64).exp() / denom.max(1e-30);
                    }
                }
            }

            for &id in &s.suppress_ids {
                if (id as usize) < vals.len() {
                    vals[id as usize] = f32::NEG_INFINITY;
                }
            }

            if notimestamps_mode {
                if ts_begin < vals.len() {
                    for v in vals[ts_begin..].iter_mut() {
                        *v = f32::NEG_INFINITY;
                    }
                }
                if tokens.len() == sample_begin {
                    // SuppressBlank at step 0: no leading lone space token or immediate EOT.
                    if let Some(sp) = s.space_token {
                        if (sp as usize) < vals.len() {
                            vals[sp as usize] = f32::NEG_INFINITY;
                        }
                    }
                    if eot_idx < vals.len() {
                        vals[eot_idx] = f32::NEG_INFINITY;
                    }
                }
            } else {
                apply_whisper_timestamp_rules(&mut vals, &tokens[sample_begin..], s.eot, ts_begin_u32);
            }

            let next_token = vals
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.total_cmp(b))
                .map(|(i, _)| i as u32)
                .unwrap_or(s.eot);
            let max_val = vals[next_token as usize];
            if !max_val.is_finite() {
                break;
            }
            let sum_exp: f64 = vals
                .iter()
                .map(|&v| if v.is_finite() { ((v - max_val) as f64).exp() } else { 0.0 })
                .sum();
            // log(exp(v_next - max) / sum_j exp(v_j - max)) == 0 - ln(sum_exp)
            let lp = -sum_exp.ln();
            tokens.push(next_token);
            if next_token == s.eot {
                break;
            }
            sum_logprob += lp;
            gen_count += 1;
            if tokens.len() >= s.cfg.max_target_positions {
                break;
            }
        }

        let avg_logprob = if gen_count > 0 { sum_logprob / gen_count as f64 } else { f64::NEG_INFINITY };
        if std::env::var_os("FD_STT_DEBUG").is_some() {
            eprintln!(
                "STT_DEBUG lang={lang} mode={} tokens_generated={} no_speech_prob={:.3} avg_logprob={:.3}",
                if notimestamps_mode { "notimestamps" } else { "timestamps" },
                gen_count,
                no_speech_prob,
                avg_logprob
            );
        }
        if no_speech_prob > w::NO_SPEECH_THRESHOLD && avg_logprob < w::LOGPROB_THRESHOLD {
            return Ok(String::new());
        }

        // Plain text tokens sit strictly below `eot` (`50257` on whisper-small, `50256` on tiny.en);
        // all special/language/timestamp tokens are `>= eot`.
        let text_ids: Vec<u32> = tokens[sample_begin..]
            .iter()
            .copied()
            .filter(|&t| t < s.eot)
            .collect();
        let text = s
            .tokenizer
            .decode(&text_ids, true)
            .map_err(|e| anyhow::anyhow!("Whisper decode text: {e}"))?;
        let cleaned = super::clean_transcript(&text);
        if bengali_output {
            Ok(transliterate_devanagari_to_bengali(&cleaned))
        } else {
            Ok(cleaned)
        }
    }
}

/// Canonical OpenAI Whisper timestamp rules on last-position logits (`timestamp_begin..` are 0.02s ticks):
/// - First token after `[sot, lang, transcribe]` must be a timestamp `<= 1.0s` (Whisper's natural speech prompt).
/// - Timestamps appear in pairs (`<|start|> text <|end|>`), non-decreasing by >= 0.02s for a new segment.
/// - After a closing timestamp, next token is another timestamp or `<|endoftext|>` (so it can stop!).
/// - If total probability mass of timestamps beats the best single text token, emit a timestamp.
#[cfg(feature = "local-brain")]
fn apply_whisper_timestamp_rules(vals: &mut [f32], sampled: &[u32], eot: u32, ts_begin: u32) {
    let ts = ts_begin as usize;
    let vocab = vals.len();
    if ts >= vocab {
        return;
    }
    let eot_i = (eot as usize).min(ts);

    if sampled.is_empty() {
        for v in vals[..ts].iter_mut() {
            *v = f32::NEG_INFINITY;
        }
        let last_allowed = ts + 50; // max_initial_timestamp = 1.0s (1.00s / 0.02s = 50 ticks)
        if last_allowed + 1 < vocab {
            for v in vals[last_allowed + 1..].iter_mut() {
                *v = f32::NEG_INFINITY;
            }
        }
        return;
    }

    let last_ts = sampled.last().map_or(false, |&t| (t as usize) >= ts);
    let penult_ts = sampled.len() < 2 || (sampled[sampled.len() - 2] as usize) >= ts;
    if last_ts {
        if penult_ts {
            // After opening timestamp (or two consecutive timestamps): non-timestamp (text or EOT).
            for v in vals[ts..].iter_mut() {
                *v = f32::NEG_INFINITY;
            }
        } else {
            // Just closed a timestamp pair: next is timestamp or EOT (`vals[..eot]` keeps `eot` unmasked).
            for v in vals[..eot_i].iter_mut() {
                *v = f32::NEG_INFINITY;
            }
        }
    }

    // Timestamps must not decrease (and a newly opened segment must advance at least one tick).
    if let Some(&last_seen) = sampled.iter().rev().find(|&&t| (t as usize) >= ts) {
        let min_next = if last_ts && !penult_ts { last_seen } else { last_seen + 1 };
        let end = (min_next as usize).max(ts).min(vocab);
        for v in vals[ts..end].iter_mut() {
            *v = f32::NEG_INFINITY;
        }
    }

    // Timestamp preference: sum(prob(timestamps)) > max(prob(single text token)) -> emit a timestamp.
    let m = vals.iter().fold(f32::NEG_INFINITY, |acc, &v| acc.max(v));
    if m.is_finite() {
        let ts_mass: f64 = vals[ts..]
            .iter()
            .map(|&v| if v.is_finite() { ((v - m) as f64).exp() } else { 0.0 })
            .sum();
        let max_text_val = vals[..ts]
            .iter()
            .filter(|v| v.is_finite())
            .fold(f32::NEG_INFINITY, |acc, &v| acc.max(v));
        let max_text_prob = if max_text_val.is_finite() { ((max_text_val - m) as f64).exp() } else { 0.0 };
        if ts_mass > max_text_prob {
            for v in vals[..ts].iter_mut() {
                *v = f32::NEG_INFINITY;
            }
        }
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

/// Transliterate Devanagari text into Bengali script via the shared ISCII layout: for nearly
/// every vowel, consonant, vowel sign, virama and digit, the Bengali codepoint is the
/// Devanagari codepoint + 0x80 (including precomposed nukta letters such as ड़ U+095C ->
/// ড় U+09DC and य़ U+095F -> য় U+09DF). Exceptions: Devanagari U+0931 (ॱ) maps to Bengali
/// U+09F1 (ৱ), and the danda codepoints U+0964/U+0965 are shared with Bengali text and kept
/// as-is. All non-Devanagari characters pass through unchanged. See the Bangla decode path in
/// `transcribe_chunk` for why Whisper is prompted with `<|hi|>` for Bangla speech.
#[cfg(feature = "local-brain")]
fn transliterate_devanagari_to_bengali(s: &str) -> String {
    s.chars()
        .map(|c| {
            let cp = c as u32;
            match cp {
                0x0931 => '\u{09f1}',
                0x0964 | 0x0965 => c,
                0x0900..=0x097f => char::from_u32(cp + 0x80).unwrap_or(c),
                _ => c,
            }
        })
        .collect()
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


#[cfg(all(test, feature = "local-brain"))]
mod whisper_decode_tests {
    use super::apply_whisper_timestamp_rules;

    const EOT: u32 = 50257;
    const TS: u32 = 50364;

    fn sparse_vals() -> Vec<f32> {
        vec![-20.0f32; 51865]
    }

    #[test]
    fn initial_step_requires_initial_timestamp_under_one_second() {
        let mut v = sparse_vals();
        v[10] = 15.0;
        v[TS as usize + 300] = 15.0; // high logit for <|6.00|> must still be capped at <=1.00s
        apply_whisper_timestamp_rules(&mut v, &[], EOT, TS);
        assert!(v[10].is_infinite() && v[10] < 0.0, "plain text masked at step 0");
        assert!(v[TS as usize].is_finite(), "<|0.00|> allowed at step 0");
        assert!(v[TS as usize + 50].is_finite(), "<|1.00|> allowed");
        assert!(v[TS as usize + 51].is_infinite(), ">1.00s disallowed at step 0");
    }

    #[test]
    fn timestamps_must_pair_with_text_and_never_decrease() {
        // After just opening <|0.00|>: timestamps suppressed (must emit text).
        let mut v = sparse_vals();
        v[TS as usize + 10] = 12.0;
        v[100] = 2.0;
        apply_whisper_timestamp_rules(&mut v, &[TS], EOT, TS);
        assert!(v[TS as usize + 10].is_infinite(), "closing ts cannot follow opening ts with no text");
        assert!(v[100].is_finite(), "plain text allowed after opening ts");

        // After <|0.00|> text <|1.50|> (closing ts=ts+75): text suppressed, non-decreasing enforced, EOT allowed.
        let mut v2 = sparse_vals();
        for t in 50258..(TS as usize) {
            v2[t] = f32::NEG_INFINITY;
        }
        v2[101] = 20.0; // high text logit must still be masked after a closing ts
        v2[EOT as usize] = 5.0; // model confident about ending
        v2[TS as usize + 75] = 4.0;
        v2[TS as usize + 74] = 12.0; // high logit, but earlier than last_ts -> masked by non-decreasing
        let seq = vec![TS, 100, TS + 75];
        apply_whisper_timestamp_rules(&mut v2, &seq, EOT, TS);
        assert!(v2[101].is_infinite(), "plain text masked right after closing timestamp");
        assert!(v2[TS as usize + 75].is_finite(), "equal boundary allowed for consecutive segments");
        assert!(v2[TS as usize + 74].is_infinite(), "earlier timestamp masked");
        assert!(v2[EOT as usize].is_finite(), "EOT allowed after closing timestamp");

        // After two consecutive timestamps: must emit text (timestamps suppressed, non-decreasing holds).
        let mut v3 = sparse_vals();
        v3[TS as usize + 80] = 12.0;
        v3[120] = 3.0;
        let seq3 = vec![TS, 100, TS + 75, TS + 75];
        apply_whisper_timestamp_rules(&mut v3, &seq3, EOT, TS);
        assert!(v3[TS as usize + 80].is_infinite(), "two consecutive timestamps force text");
        assert!(v3[120].is_finite(), "text allowed after two consecutive timestamps");
    }

    #[test]
    fn devanagari_transliterates_to_bengali() {
        use super::transliterate_devanagari_to_bengali;
        // পূর্ব ("east"): Devanagari प + ू + र + ् + ब -> Bengali প + ূ + র + ্ + ব
        assert_eq!(
            transliterate_devanagari_to_bengali("\u{092a}\u{0942}\u{0930}\u{094d}\u{092c}"),
            "\u{09aa}\u{09c2}\u{09b0}\u{09cd}\u{09ac}"
        );
        // Words used by the bundled Bangla smoke fixture after phonetic Devanagari decoding.
        assert_eq!(
            transliterate_devanagari_to_bengali("\u{0906}\u{092a}\u{094d}\u{0930}\u{093f}\u{0915}\u{093e}\u{0930}"),
            "\u{0986}\u{09aa}\u{09cd}\u{09b0}\u{09bf}\u{0995}\u{09be}\u{09b0}"
        );
        // Bengali digits: Devanagari १२३ -> Bengali ১২৩ (offset applies to the digit row too).
        assert_eq!(
            transliterate_devanagari_to_bengali("\u{0967}\u{0968}\u{0969}"),
            "\u{09e7}\u{09e8}\u{09e9}"
        );
        // Special case: Devanagari U+0931 (ॱ) -> Bengali U+09F1 (ৱ), NOT the +0x80 result U+09B1.
        assert_eq!(transliterate_devanagari_to_bengali("\u{0931}"), "\u{09f1}");
        // Precomposed nukta letters follow the offset: ड़ U+095C -> ড় U+09DC.
        assert_eq!(transliterate_devanagari_to_bengali("\u{095c}"), "\u{09dc}");
        // Danda (U+0964) is shared with Bengali orthography and kept unchanged.
        assert_eq!(transliterate_devanagari_to_bengali("\u{0964}"), "\u{0964}");
        // Non-Devanagari text (Latin, already-Bengali) passes through untouched.
        assert_eq!(transliterate_devanagari_to_bengali("abc 123"), "abc 123");
        assert_eq!(
            transliterate_devanagari_to_bengali("\u{09ac}\u{09be}\u{0982}\u{09b2}\u{09be}"),
            "\u{09ac}\u{09be}\u{0982}\u{09b2}\u{09be}"
        );
    }
}
