pub mod catalog;
pub mod downloader;
pub mod pins;

use catalog::{brain_bundle, stt_bundle, vision_bundle, voice_bundle, BrainPreset, ModelBundle, SttPreset};

/// Named download presets selectable from the HUD or CLI.
///
/// Language scope is deliberately small: **Bangla (`bn`) and English (`en`)** (or English-only).
/// One shared multilingual Whisper model understands BOTH Bangla and English, so switching
/// between Bangla and English-only mode never needs a second Whisper download.
///
/// - `default` (`""`, `recommended`, `balanced`, `all`, `bangla+english`): ONE one-time pack —
///   0.5B brain + Whisper small Q8 (Bangla + English) + Kokoro voice (~1.09 GB total).
/// - `english` (`english-only`, `fast`, `lite`): lightest English-only pack —
///   0.5B brain + tiny English Whisper Q8 (~44 MB) + Kokoro voice (~875 MB total).
/// - `bangla` / `multilingual` (single pack): just the Whisper small Q8 Bangla+English ears (~261 MB).
/// - `vision`: optional Moondream VLM (~1.52 GB) — opt-in only, never part of the default pack.
pub fn resolve_bundle_selector(selector: &str, brain: BrainPreset, stt: SttPreset) -> Result<Vec<ModelBundle>, String> {
    let sel = selector.trim().to_ascii_lowercase();
    let mut out: Vec<ModelBundle> = Vec::new();
    let mut add = |b: ModelBundle| {
        if !out.iter().any(|existing| existing.id == b.id) {
            out.push(b);
        }
    };

    match sel.as_str() {
        // One-time Bangla + English setup pack (non-overlapping: exactly 1 brain, 1 bilingual STT, 1 voice).
        "" | "default" | "recommended" | "balanced" | "all" | "everything" | "setup"
        | "bangla+english" | "bangla-en" | "bilingual" => {
            add(voice_bundle());
            add(stt_bundle(SttPreset::SmallMulti));
            add(brain_bundle(BrainPreset::Fast));
        }
        // One-time English-only pack (lightest ears: tiny.en Q8 is only ~44 MB total).
        "english" | "english-only" | "english_only" | "en" | "en-only" | "fast" | "lite" | "turbo" => {
            add(voice_bundle());
            add(stt_bundle(SttPreset::TinyEn));
            add(brain_bundle(BrainPreset::Fast));
        }
        "brain" | "llm" => add(brain_bundle(brain)),
        "brain-fast" => add(brain_bundle(BrainPreset::Fast)),
        "brain-balanced" => add(brain_bundle(BrainPreset::Balanced)),
        "voice" | "tts" => add(voice_bundle()),
        "ears" | "stt" => add(stt_bundle(stt)),
        // One bilingual Whisper model for both Bangla and English; mode chosen by stt_language (`bn`, `en`, `auto`).
        "multilingual" | "multi" | "bangla" | "bangladeshi" | "bengali" | "bn" | "small-multi" => {
            add(stt_bundle(SttPreset::SmallMulti));
        }
        "tiny-en" | "tiny" | "tiny.en" => add(stt_bundle(SttPreset::TinyEn)),
        "base-en" | "base" | "base.en" => add(stt_bundle(SttPreset::BaseEn)),
        "vision" | "vlm" => add(vision_bundle()),
        other => {
            return Err(format!(
                "Unknown model pack '{other}'. Use: default (Bangla+English one-time ~1.09 GB), english (~875 MB English-only), bangla/multilingual (ears ~261 MB), tiny-en (~44 MB), brain-fast, brain-balanced, voice, vision (optional)"
            ));
        }
    }
    Ok(out)
}

/// The canonical one-time Bangla + English pack: Qwen 0.5B + Whisper small Q8 (Bangla+English) + Kokoro.
pub fn default_setup_bundles() -> Vec<ModelBundle> {
    resolve_bundle_selector("default", BrainPreset::Fast, SttPreset::SmallMulti).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selectors_dedupe_and_build_expected_packs() {
        let b = default_setup_bundles();
        assert_eq!(b.len(), 3, "default pack must never contain overlapping brains or Whisper sizes");
        assert_eq!(b[0].id, "tts-kokoro");
        assert!(b.iter().any(|x| x.dir_name == "stt-small-multi"));
        assert!(b.iter().any(|x| x.dir_name == "brain-fast"));
        assert!(!b.iter().any(|x| x.dir_name == "vision-moondream"));

        let total: u64 = b.iter().map(|x| x.total_bytes()).sum();
        assert!(total < 1_200_000_000, "one-time pack should stay ~1.09 GB, got {total}");

        // Same 'all' selector maps to the lean default pack instead of downloading 5 GB of duplicates.
        let all = resolve_bundle_selector("all", BrainPreset::Balanced, SttPreset::BaseEn).unwrap();
        assert_eq!(all.len(), 3);
        assert!(all.iter().any(|x| x.id == "stt-small-multi"));

        let en = resolve_bundle_selector("english", BrainPreset::Balanced, SttPreset::SmallMulti).unwrap();
        assert_eq!(en.len(), 3);
        assert!(en.iter().any(|x| x.id == "stt-tiny-en"));
        let en_total: u64 = en.iter().map(|x| x.total_bytes()).sum();
        assert!(en_total < 900_000_000, "english pack should stay ~875 MB, got {en_total}");

        let bn_ears = resolve_bundle_selector("bangla", BrainPreset::Fast, SttPreset::TinyEn).unwrap();
        assert_eq!(bn_ears.len(), 1);
        assert!(bn_ears[0].id == "stt-small-multi" && bn_ears[0].files.len() == 3);
        assert!(bn_ears[0].files.iter().any(|f| f.local_rel == "model.gguf" && f.kind == crate::models::catalog::FileKind::Gguf));
        assert!(!bn_ears[0].files.iter().any(|f| f.local_rel == "model.safetensors"));

        assert!(resolve_bundle_selector("unknown-pack", BrainPreset::Fast, SttPreset::TinyEn).is_err());
    }
}
