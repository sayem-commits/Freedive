//! Optional local vision-language model (`vision` bundle: Moondream 2 v2 Q4_0 GGUF via Candle `quantized_moondream`).
//! Only runs when the user enables Vision in config (`vision_enabled = true`) or downloads the vision pack.

use std::path::Path;
#[cfg(feature = "local-brain")]
use std::path::PathBuf;
#[cfg(feature = "local-brain")]
use std::sync::Mutex;

#[cfg(feature = "local-brain")]
use anyhow::{bail, Context, Result};

#[cfg(feature = "local-brain")]
use crate::cancel::CancelToken;
use crate::commands::executor::VisionDescriber;
use crate::models::catalog::vision_bundle;
use crate::models::downloader::bundle_ready;
#[cfg(feature = "local-brain")]
use crate::perception::frame::Frame;

pub fn vision_ready(models_root: &Path) -> bool {
    bundle_ready(models_root, &vision_bundle())
}

#[cfg(feature = "local-brain")]
pub struct MoondreamVision {
    dir: PathBuf,
    model: Mutex<Option<ModelSession>>,
}

#[cfg(feature = "local-brain")]
struct ModelSession {
    model: candle_transformers::models::quantized_moondream::Model,
    tokenizer: tokenizers::Tokenizer,
}

#[cfg(feature = "local-brain")]
impl MoondreamVision {
    pub fn new(models_root: &Path) -> Self {
        let b = vision_bundle();
        Self {
            dir: b.dir(models_root),
            model: Mutex::new(None),
        }
    }

    fn ensure_loaded<'a>(&self, guard: &'a mut Option<ModelSession>) -> Result<&'a mut ModelSession> {
        if guard.is_none() {
            let b = vision_bundle();
            if !b.files.iter().all(|f| crate::models::downloader::file_ready(&self.dir, f)) {
                bail!(
                    "Optional Moondream vision model isn't downloaded yet. Run `freedive models download vision` (~1.5 GB, Apache-2.0)."
                );
            }
            let device = candle_core::Device::Cpu;
            let gguf = self.dir.join("model.gguf");
            let vb = candle_transformers::quantized_var_builder::VarBuilder::from_gguf(&gguf, &device)
                .map_err(|e| anyhow::anyhow!("Load Moondream GGUF {}: {e}", gguf.display()))?;
            let cfg = candle_transformers::models::moondream::Config::v2();
            let model = candle_transformers::models::quantized_moondream::Model::new(&cfg, vb)
                .map_err(|e| anyhow::anyhow!("Build Moondream network: {e}"))?;
            let tokenizer = tokenizers::Tokenizer::from_file(self.dir.join("tokenizer.json"))
                .map_err(|e| anyhow::anyhow!("Load Moondream tokenizer: {e}"))?;
            *guard = Some(ModelSession { model, tokenizer });
        }
        Ok(guard.as_mut().unwrap())
    }
}

#[cfg(feature = "local-brain")]
impl VisionDescriber for MoondreamVision {
    fn describe(&self, frame: &Frame, question: &str, cancel: &CancelToken) -> Result<String> {
        if cancel.is_cancelled() {
            bail!("Vision request cancelled.");
        }
        use candle_core::{Device, Tensor};
        use candle_transformers::generation::{LogitsProcessor, Sampling};

        let mut guard = crate::lock(&self.model);
        let session = self.ensure_loaded(&mut guard)?;

        // Moondream expects 378x378 RGB in [-1, 1]. letterbox_for_vision gives square RGB with letterboxing.
        let (rgb, _map) = frame.letterbox_for_vision(378);
        let dev = Device::Cpu;
        let t = Tensor::from_vec(rgb, (378, 378, 3), &dev)?
            .permute((2, 0, 1))?
            .to_dtype(candle_core::DType::F32)?;
        let mean = Tensor::new(&[0.5f32, 0.5, 0.5], &dev)?.reshape((3, 1, 1))?;
        let std = Tensor::new(&[0.5f32, 0.5, 0.5], &dev)?.reshape((3, 1, 1))?;
        let img = ((t / 255f64)?.broadcast_sub(&mean)?.broadcast_div(&std)?).unsqueeze(0)?;

        let image_embeds = img.apply(session.model.vision_encoder())?;
        if cancel.is_cancelled() {
            bail!("Cancelled.");
        }

        let prompt = format!("\n\nQuestion: {question}\n\nAnswer:");
        let enc = session
            .tokenizer
            .encode(prompt.as_str(), true)
            .map_err(|e| anyhow::anyhow!("Vision tokenize: {e}"))?;
        let tokens_ids = enc.get_ids().to_vec();
        let special = session
            .tokenizer
            .token_to_id("<|endoftext|>")
            .context("Moondream tokenizer lacks <|endoftext|>")?;
        let bos = Tensor::new(&[special], &dev)?.unsqueeze(0)?;

        session.model.text_model.clear_kv_cache();
        let mut logits_proc = LogitsProcessor::from_sampling(1337, Sampling::ArgMax);
        let mut all_tokens = tokens_ids.clone();
        let mut generated = Vec::new();
        let max_len = 90;

        for index in 0..max_len {
            if cancel.is_cancelled() {
                bail!("Vision generation cancelled.");
            }
            let context_size = if index > 0 { 1 } else { all_tokens.len() };
            let ctxt = &all_tokens[all_tokens.len().saturating_sub(context_size)..];
            let input = Tensor::new(ctxt, &dev)?.unsqueeze(0)?;
            let logits = if index > 0 {
                session.model.text_model.forward(&input)?
            } else {
                session.model.text_model.forward_with_img(&bos, &input, &image_embeds)?
            };
            let logits = logits.squeeze(0)?.to_dtype(candle_core::DType::F32)?;
            let next = logits_proc
                .sample(&logits)
                .map_err(|e| anyhow::anyhow!("Vision sample: {e}"))?;
            generated.push(next);
            all_tokens.push(next);
            if next == special || all_tokens.ends_with(&[27, 10619, 29]) {
                break;
            }
        }

        let text = session
            .tokenizer
            .decode(&generated, true)
            .map_err(|e| anyhow::anyhow!("Vision decode: {e}"))?;
        let text = text.replace("<END>", "").replace("</s>", "").trim().to_string();
        if text.is_empty() {
            bail!("Vision model produced an empty answer.");
        }
        Ok(text)
    }
}

#[cfg(feature = "local-brain")]
pub fn build_vision_describer(models_root: &Path) -> Option<std::sync::Arc<dyn VisionDescriber>> {
    if vision_ready(models_root) {
        Some(std::sync::Arc::new(MoondreamVision::new(models_root)))
    } else {
        None
    }
}

#[cfg(not(feature = "local-brain"))]
pub fn build_vision_describer(_models_root: &Path) -> Option<std::sync::Arc<dyn VisionDescriber>> {
    None
}
