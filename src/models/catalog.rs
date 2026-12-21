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
    /// Qwen2.5-0.5B-Instruct (Apache-2.0), Q4_K_M GGUF (~470 MB) — fastest on modest CPUs.
    Fast,
    /// Qwen2.5-1.5B-Instruct (Apache-2.0), Q4_K_M GGUF (~1 GB) — default balanced local brain.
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
            Self::Fast => "Fast brain (Qwen2.5 0.5B)",
            Self::Balanced => "Balanced brain (Qwen2.5 1.5B)",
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
            "fast" | "0.5b" | "0.5" => Ok(Self::Fast),
            "balanced" | "default" | "1.5b" | "1.5" => Ok(Self::Balanced),
            other => Err(format!("unknown brain preset '{other}' (use fast or balanced)")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SttPreset {
    /// Whisper tiny.en — ~151 MB, quickest speech recognition on slow CPUs.
    TinyEn,
    /// Whisper base.en — ~290 MB, default English recognition accuracy/speed balance.
    BaseEn,
    /// Whisper small (multilingual, 99 languages including Bangla and Hindi) — ~967 MB.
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
            Self::TinyEn => "Whisper tiny.en (fastest)",
            Self::BaseEn => "Whisper base.en (default)",
            Self::SmallMulti => "Whisper small multilingual",
        }
    }

    pub fn multilingual(&self) -> bool {
        matches!(self, Self::SmallMulti)
    }

    pub fn repo(&self) -> &'static str {
        match self {
            Self::TinyEn => "openai/whisper-tiny.en",
            Self::BaseEn => "openai/whisper-base.en",
            Self::SmallMulti => "openai/whisper-small",
        }
    }
}

impl FromStr for SttPreset {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "tiny" | "tiny.en" | "tiny-en" => Ok(Self::TinyEn),
            "base" | "base.en" | "base-en" | "default" => Ok(Self::BaseEn),
            "small" | "multi" | "multilingual" | "small-multi" | "bangla" | "bangladeshi" | "bn" => Ok(Self::SmallMulti),
            other => Err(format!(
                "unknown speech model '{other}' (use tiny-en, base-en, multilingual or bangla)"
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
    let repo = preset.repo();
    ModelBundle {
        id: preset.dir_name().to_string(),
        label: preset.label().to_string(),
        dir_name: preset.dir_name(),
        files: vec![
            ModelFileSpec::pinned(repo, "config.json", "config.json", FileKind::Json),
            ModelFileSpec::pinned(repo, "tokenizer.json", "tokenizer.json", FileKind::Json),
            ModelFileSpec::pinned(repo, "model.safetensors", "model.safetensors", FileKind::SafeTensors),
        ],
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
        label: "Voice (Kokoro 82M + 10 voices)".to_string(),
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
    fn bytes_format_is_readable() {
        assert!(human_bytes(290_401_888).contains("290 MB"));
        assert!(human_bytes(1_500_000_000).contains("GB"));
    }
}
