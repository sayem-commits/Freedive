pub mod catalog;
pub mod downloader;
pub mod pins;

use catalog::{brain_bundle, stt_bundle, vision_bundle, voice_bundle, BrainPreset, ModelBundle, SttPreset};

/// Named download presets selectable from the HUD or CLI.
/// - `fast`: 0.5B brain + tiny.en ears + Kokoro voice (~1.05 GB download).
/// - `balanced` / `recommended` / `all`: Balanced 1.5B brain + base.en ears + Kokoro voice (~1.6 GB).
/// - `vision`: optional Moondream VLM (~1.5 GB) on top of whatever is configured.
/// - `multilingual`: Whisper small for 99 languages including Bangla (~967 MB weights).
pub fn resolve_bundle_selector(selector: &str, brain: BrainPreset, stt: SttPreset) -> Result<Vec<ModelBundle>, String> {
    let sel = selector.trim().to_ascii_lowercase();
    let mut out: Vec<ModelBundle> = Vec::new();
    let mut add = |b: ModelBundle| {
        if !out.iter().any(|existing| existing.id == b.id) {
            out.push(b);
        }
    };

    match sel.as_str() {
        "" | "balanced" | "recommended" | "all" | "setup" | "default" => {
            add(voice_bundle());
            add(stt_bundle(stt));
            add(brain_bundle(brain));
        }
        "fast" | "lite" | "turbo" => {
            add(voice_bundle());
            add(stt_bundle(SttPreset::TinyEn));
            add(brain_bundle(BrainPreset::Fast));
        }
        "brain" | "llm" => add(brain_bundle(brain)),
        "brain-fast" => add(brain_bundle(BrainPreset::Fast)),
        "brain-balanced" => add(brain_bundle(BrainPreset::Balanced)),
        "voice" | "tts" => add(voice_bundle()),
        "ears" | "stt" => add(stt_bundle(stt)),
        "multilingual" | "bangla" | "bangladeshi" => add(stt_bundle(SttPreset::SmallMulti)),
        "vision" | "vlm" => add(vision_bundle()),
        other => {
            return Err(format!(
                "Unknown model pack '{other}'. Use: fast, balanced, all, brain, voice, ears, multilingual, vision"
            ));
        }
    }
    Ok(out)
}

pub fn default_setup_bundles(brain: BrainPreset, stt: SttPreset) -> Vec<ModelBundle> {
    resolve_bundle_selector("balanced", brain, stt).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selectors_dedupe_and_build_expected_packs() {
        let b = resolve_bundle_selector("balanced", BrainPreset::Balanced, SttPreset::BaseEn).unwrap();
        assert_eq!(b.len(), 3);
        assert_eq!(b[0].id, "tts-kokoro");
        let f = resolve_bundle_selector("fast", BrainPreset::Balanced, SttPreset::BaseEn).unwrap();
        assert_eq!(f.len(), 3);
        assert!(resolve_bundle_selector("unknown-pack", BrainPreset::Fast, SttPreset::TinyEn).is_err());
    }
}
