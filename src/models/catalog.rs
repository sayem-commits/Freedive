use super::pins;
use std::path::{Path, PathBuf};
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Gguf,
    SafeTensors,
    TorchPt,
    Json,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelFileSpec {
    pub repo: String,
    pub revision: String,
    pub remote: String,
    /// Path relative to the bundle folder (always forward-slash separated constants).
    pub local_rel: String,
    pub expected_size: u64,
    pub sha256: String,
    pub kind: FileKind,
}

impl ModelFileSpec {
    pub fn pinned(repo: &str, remote: &str, local_rel: &str, kind: FileKind) -> Self {
        let p = pins::find(repo, remote)
            .unwrap_or_else(|| panic!("missing pinned model asset {repo}/{remote}"));
        Self {
            repo: p.repo.to_string(),
            revision: p.revision.to_string(),
            remote: p.remote.to_string(),
            local_rel: local_rel.to_string(),
            expected_size: p.expected_size,
            sha256: p.sha256.to_string(),
            kind,
        }
    }

    pub fn download_url(&self) -> String {
        format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            self.repo, self.revision, self.remote
        )
    }

    pub fn path_in(&self, bundle_dir: &Path) -> PathBuf {
        bundle_dir.join(self.local_rel.replace('/', std::path::MAIN_SEPARATOR_STR))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrainPreset {
    /// Qwen2.5-0.5B-Instruct (Apache-2.0), Q4_K_M GGUF (~498 MB incl. tokenizer) — default light, fast local brain.
    Fast,
    /// Qwen2.5-1.5B-Instruct (Apache-2.0), Q4_K_M GGUF (~1.12 GB incl. tokenizer) — optional larger brain.
    Balanced,
}

impl BrainPreset {
    pub fn dir_name(&self) -> &'static str {
        match self {
            Self::Fast => "brain-fast",
            Self::Balanced => "brain-balanced",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Fast => "Fast brain (Qwen2.5 0.5B, default)",
            Self::Balanced => "Larger brain (Qwen2.5 1.5B, optional)",
        }
    }

    pub fn minimum_free_ram_gb(&self) -> u32 {
        match self {
            Self::Fast => 3,
            Self::Balanced => 5,
        }
    }
}

impl FromStr for BrainPreset {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "fast" | "default" | "0.5b" | "0.5" => Ok(Self::Fast),
            "balanced" | "large" | "1.5b" | "1.5" => Ok(Self::Balanced),
            other => Err(format!("unknown brain preset '{other}' (use fast or balanced)")),
        }
    }
}

/// Speech recognition presets (languages supported by this build: Bangla and English only).
///
/// - `SmallMulti` (default): ONE compact Whisper small Q8_0 model (~261 MB download, Bangla WER class ~18%)
///   that handles BOTH Bangla and English (`bn`, `en`, or `auto` between just those two).
/// - `TinyEn`: tiny English-only Q8_0 model (~44 MB total bundle) for users who never speak Bangla.
/// - `BaseEn`: legacy FP32 `base.en` (~293 MB) kept only so v0.1.0 installs keep working with files they
///   already downloaded. Never selected by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SttPreset {
    /// Whisper tiny.en Q8_0 GGUF — ~44 MB total, tiny & fast English-only recognition.
    TinyEn,
    /// Legacy Whisper base.en FP32 safetensors — ~293 MB, English-only (backwards compatibility).
    BaseEn,
    /// Whisper small multilingual Q8_0 GGUF — ~261 MB total; one shared model for Bangla (`bn`) and English (`en`).
    SmallMulti,
}

impl SttPreset {
    pub fn dir_name(&self) -> &'static str {
        match self {
            Self::TinyEn => "stt-tiny-en",
            Self::BaseEn => "stt-base-en",
            Self::SmallMulti => "stt-small-multi",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::TinyEn => "Whisper tiny.en Q8 (English-only, tiny 44 MB)",
            Self::BaseEn => "Whisper base.en (legacy English FP32)",
            Self::SmallMulti => "Whisper small Q8 (Bangla + English, compact 261 MB)",
        }
    }

    pub fn multilingual(&self) -> bool {
        matches!(self, Self::SmallMulti)
    }

    /// Local weights filename inside the bundle directory.
    pub fn weights_file(&self) -> &'static str {
        match self {
            Self::TinyEn | Self::SmallMulti => "model.gguf",
            Self::BaseEn => "model.safetensors",
        }
    }

    /// Whether weights are Q8_0 GGUF (loaded with Candle's `quantized_model::Whisper`).
    pub fn is_quantized(&self) -> bool {
        self.weights_file().ends_with(".gguf")
    }
}

impl FromStr for SttPreset {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "tiny" | "tiny.en" | "tiny-en" | "stt-tiny-en" => Ok(Self::TinyEn),
            "base" | "base.en" | "base-en" | "stt-base-en" => Ok(Self::BaseEn),
            "small" | "multi" | "multilingual" | "small-multi" | "stt-small-multi" | "default"
            | "bangla" | "bangladeshi" | "bn" | "bengali" | "bangla+english" | "bangla-en" => Ok(Self::SmallMulti),
            other => Err(format!(
                "unknown speech model '{other}' (use multilingual for Bangla + English, tiny-en for tiny English-only, or legacy base-en)"
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceChoice {
    pub id: &'static str,
    pub label: &'static str,
    pub language: &'static str,
    pub note: &'static str,
}

pub const VOICE_CHOICES: &[VoiceChoice] = &[
    VoiceChoice { id: "af_heart", label: "Ava (US female, natural)", language: "en", note: "Default warm and clear" },
    VoiceChoice { id: "af_bella", label: "Bella (US female, expressive)", language: "en", note: "Expressive conversational tone" },
    VoiceChoice { id: "af_sky", label: "Sky (US female, bright)", language: "en", note: "Bright and energetic" },
    VoiceChoice { id: "am_michael", label: "Michael (US male, friendly)", language: "en", note: "Friendly male voice" },
    VoiceChoice { id: "am_onyx", label: "Onyx (US male, deep)", language: "en", note: "Deep, calm male voice" },
    VoiceChoice { id: "am_eric", label: "Eric (US male, crisp)", language: "en", note: "Crisp assistant voice" },
    VoiceChoice { id: "bf_emma", label: "Emma (UK female)", language: "en-gb", note: "British female voice" },
    VoiceChoice { id: "bf_isabella", label: "Isabella (UK female, soft)", language: "en-gb", note: "Softer British voice" },
    VoiceChoice { id: "bm_george", label: "George (UK male)", language: "en-gb", note: "British male voice" },
    VoiceChoice { id: "bm_lewis", label: "Lewis (UK male, deep)", language: "en-gb", note: "Deep British voice" },
];

pub fn find_voice(id: &str) -> VoiceChoice {
    VOICE_CHOICES
        .iter()
        .copied()
        .find(|v| v.id.eq_ignore_ascii_case(id.trim()))
        .unwrap_or(VOICE_CHOICES[0])
}

pub fn bundle_dir(models_root: &Path, dir_name: &str) -> PathBuf {
    models_root.join(dir_name)
}

pub fn brain_bundle(preset: BrainPreset) -> ModelBundle {
    let (repo_gguf, gguf_file, repo_tok) = match preset {
        BrainPreset::Fast => (
            "Qwen/Qwen2.5-0.5B-Instruct-GGUF",
            "qwen2.5-0.5b-instruct-q4_k_m.gguf",
            "Qwen/Qwen2.5-0.5B-Instruct",
        ),
        BrainPreset::Balanced => (
            "Qwen/Qwen2.5-1.5B-Instruct-GGUF",
            "qwen2.5-1.5b-instruct-q4_k_m.gguf",
            "Qwen/Qwen2.5-1.5B-Instruct",
        ),
    };
    ModelBundle {
        id: preset.dir_name().to_string(),
        label: preset.label().to_string(),
        dir_name: preset.dir_name(),
        files: vec![
            ModelFileSpec::pinned(repo_tok, "tokenizer.json", "tokenizer.json", FileKind::Json),
            ModelFileSpec::pinned(repo_gguf, gguf_file, "model.gguf", FileKind::Gguf),
        ],
    }
}

pub fn stt_bundle(preset: SttPreset) -> ModelBundle {
    let files = match preset {
        SttPreset::SmallMulti => vec![
            ModelFileSpec::pinned("openai/whisper-small", "config.json", "config.json", FileKind::Json),
            ModelFileSpec::pinned("openai/whisper-small", "tokenizer.json", "tokenizer.json", FileKind::Json),
            ModelFileSpec::pinned(
                "oxide-lab/whisper-small-GGUF",
                "whisper-small-q8_0.gguf",
                "model.gguf",
                FileKind::Gguf,
            ),
        ],
        SttPreset::TinyEn => vec![
            ModelFileSpec::pinned("openai/whisper-tiny.en", "config.json", "config.json", FileKind::Json),
            ModelFileSpec::pinned("openai/whisper-tiny.en", "tokenizer.json", "tokenizer.json", FileKind::Json),
            ModelFileSpec::pinned(
                "lmz/candle-whisper",
                "model-tiny-en-q80.gguf",
                "model.gguf",
                FileKind::Gguf,
            ),
        ],
        SttPreset::BaseEn => vec![
            ModelFileSpec::pinned("openai/whisper-base.en", "config.json", "config.json", FileKind::Json),
            ModelFileSpec::pinned("openai/whisper-base.en", "tokenizer.json", "tokenizer.json", FileKind::Json),
            ModelFileSpec::pinned("openai/whisper-base.en", "model.safetensors", "model.safetensors", FileKind::SafeTensors),
        ],
    };
    ModelBundle {
        id: preset.dir_name().to_string(),
        label: preset.label().to_string(),
        dir_name: preset.dir_name(),
        files,
    }
}

pub fn voice_bundle() -> ModelBundle {
    let repo = "hexgrad/Kokoro-82M";
    let mut files = vec![ModelFileSpec::pinned(
        repo,
        "config.json",
        "config.json",
        FileKind::Json,
    )];
    // Voice packs are tiny (~0.5 MB each); fetch them before the ~330 MB model weights.
    for v in VOICE_CHOICES {
        files.push(ModelFileSpec::pinned(
            repo,
            &format!("voices/{}.pt", v.id),
            &format!("voices/{}.pt", v.id),
            FileKind::TorchPt,
        ));
    }
    files.push(ModelFileSpec::pinned(
        repo,
        "kokoro-v1_0.pth",
        "kokoro-v1_0.pth",
        FileKind::TorchPt,
    ));
    ModelBundle {
        id: "tts-kokoro".to_string(),
        label: "Voice (Kokoro 82M — English voices)".to_string(),
        dir_name: "tts-kokoro",
        files,
    }
}

pub fn vision_bundle() -> ModelBundle {
    ModelBundle {
        id: "vision-moondream".to_string(),
        label: "Vision model (Moondream, optional)".to_string(),
        dir_name: "vision-moondream",
        files: vec![
            ModelFileSpec::pinned(
                "santiagomed/candle-moondream",
                "tokenizer.json",
                "tokenizer.json",
                FileKind::Json,
            ),
            ModelFileSpec::pinned(
                "santiagomed/candle-moondream",
                "model-q4_0.gguf",
                "model.gguf",
                FileKind::Gguf,
            ),
        ],
    }
}

#[derive(Clone, Debug)]
pub struct ModelBundle {
    pub id: String,
    pub label: String,
    pub dir_name: &'static str,
    pub files: Vec<ModelFileSpec>,
}

impl ModelBundle {
    pub fn dir(&self, models_root: &Path) -> PathBuf {
        bundle_dir(models_root, self.dir_name)
    }

    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.expected_size).sum()
    }
}

pub fn brain_gguf_path(models_root: &Path, preset: BrainPreset) -> PathBuf {
    models_root.join(preset.dir_name()).join("model.gguf")
}

pub fn brain_tokenizer_path(models_root: &Path, preset: BrainPreset) -> PathBuf {
    models_root
        .join(preset.dir_name())
        .join("tokenizer.json")
}

pub fn stt_path(models_root: &Path, preset: SttPreset, file: &str) -> PathBuf {
    models_root.join(preset.dir_name()).join(file)
}

pub fn tts_dir(models_root: &Path) -> PathBuf {
    models_root.join("tts-kokoro")
}

pub fn vision_path(models_root: &Path, file: &str) -> PathBuf {
    models_root.join("vision-moondream").join(file)
}

pub fn human_bytes(bytes: u64) -> String {
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    if bytes as f64 >= GB {
        format!("{:.2} GB", bytes as f64 / GB)
    } else {
        format!("{:.0} MB", bytes as f64 / MB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn all_pins_are_well_formed_and_local_paths_are_safe() {
        let bundles = [
            brain_bundle(BrainPreset::Fast),
            brain_bundle(BrainPreset::Balanced),
            stt_bundle(SttPreset::TinyEn),
            stt_bundle(SttPreset::BaseEn),
            stt_bundle(SttPreset::SmallMulti),
            voice_bundle(),
            vision_bundle(),
        ];
        let mut urls = HashSet::new();
        for b in &bundles {
            assert!(!b.files.is_empty());
            assert!(b.total_bytes() > 100_000);
            for f in &b.files {
                assert_eq!(f.sha256.len(), 64, "{} sha len", f.local_rel);
                assert!(f.sha256.chars().all(|c| c.is_ascii_hexdigit() && !c.is_uppercase()));
                assert!(f.expected_size > 0);
                assert!(f.revision.len() == 40);
                assert!(!f.local_rel.starts_with('/'));
                assert!(!f.local_rel.contains(".."));
                let key = format!("{}/{}", b.dir_name, f.local_rel);
                assert!(urls.insert(key), "duplicate local file in {} {}", b.id, f.local_rel);
            }
        }
    }

    #[test]
    fn voice_lookup_never_accepts_path_characters() {
        assert_eq!(find_voice("../../evil.pt").id, "af_heart");
        assert_eq!(find_voice("bf_emma").language, "en-gb");
    }

    #[test]
    fn default_and_english_packs_have_exact_non_overlapping_sizes() {
        let bi_stt = stt_bundle(SttPreset::SmallMulti);
        assert_eq!(bi_stt.total_bytes(), 261_264_033);
        assert_eq!(bi_stt.files.len(), 3);
        assert!(bi_stt.files.iter().any(|f| f.local_rel == "model.gguf" && f.kind == FileKind::Gguf));
        assert!(SttPreset::SmallMulti.multilingual());
        assert_eq!(SttPreset::SmallMulti.weights_file(), "model.gguf");

        let en_stt = stt_bundle(SttPreset::TinyEn);
        assert_eq!(en_stt.total_bytes(), 44_248_832);
        assert_eq!(en_stt.files.len(), 3);
        assert!(!SttPreset::TinyEn.multilingual());
        assert_eq!(SttPreset::TinyEn.weights_file(), "model.gguf");

        let b_def: u64 = crate::models::default_setup_bundles().iter().map(|b| b.total_bytes()).sum();
        assert_eq!(b_def, 1_092_144_478); // brain-fast 498,431,677 + small Q8 261,264,033 + voice 332,448,768
    }

    #[test]
    fn bytes_format_is_readable() {
        assert!(human_bytes(290_401_888).contains("290 MB"));
        assert!(human_bytes(1_500_000_000).contains("GB"));
    }
}
