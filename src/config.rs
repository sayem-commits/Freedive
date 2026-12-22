use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::path::Path;
use std::str::FromStr;

use crate::models::catalog::{BrainPreset, SttPreset};
use crate::paths::{write_atomic, Paths};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpeedPreset {
    Deliberate,
    Balanced,
    Fast,
}

impl Default for SpeedPreset {
    fn default() -> Self {
        Self::Balanced
    }
}

impl SpeedPreset {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Deliberate => "Deliberate",
            Self::Balanced => "Balanced",
            Self::Fast => "Fast",
        }
    }

    /// Pause before sending an input action to the OS (lets the user see/intercept).
    pub fn pre_action_ms(&self) -> u64 {
        match self {
            Self::Deliberate => 950,
            Self::Balanced => 380,
            Self::Fast => 120,
        }
    }

    /// Pause after an input action for apps to react before observing again.
    pub fn settle_ms(&self) -> u64 {
        match self {
            Self::Deliberate => 1800,
            Self::Balanced => 950,
            Self::Fast => 420,
        }
    }

    /// Default duration of an animated mouse movement.
    pub fn base_mouse_move_ms(&self) -> u64 {
        match self {
            Self::Deliberate => 620,
            Self::Balanced => 320,
            Self::Fast => 130,
        }
    }

    pub fn max_steps(&self) -> u32 {
        match self {
            Self::Deliberate => 28,
            Self::Balanced => 20,
            Self::Fast => 14,
        }
    }

    pub fn pacing(&self, mouse_speed: f32) -> crate::desktop::Pacing {
        crate::desktop::Pacing {
            pre_ms: self.pre_action_ms(),
            settle_ms: self.settle_ms(),
            move_ms: ((self.base_mouse_move_ms() as f32) / mouse_speed.max(0.3)).round().max(40.0) as u64,
        }
    }

    /// Silence length after speech that ends a spoken utterance.
    pub fn speech_silence_ms(&self) -> u64 {
        match self {
            Self::Deliberate => 1050,
            Self::Balanced => 780,
            Self::Fast => 560,
        }
    }

    /// How long physical user input pauses automated actions ("user takes priority").
    pub fn user_priority_window_ms(&self) -> u64 {
        match self {
            Self::Deliberate => 3600,
            Self::Balanced => 2400,
            Self::Fast => 1500,
        }
    }
}

impl fmt::Display for SpeedPreset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Deliberate => "deliberate",
            Self::Balanced => "balanced",
            Self::Fast => "fast",
        })
    }
}

impl FromStr for SpeedPreset {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "deliberate" | "slow" | "careful" => Ok(Self::Deliberate),
            "balanced" | "normal" | "default" => Ok(Self::Balanced),
            "fast" | "quick" => Ok(Self::Fast),
            other => Err(format!("Unknown speed '{other}'. Use deliberate, balanced or fast")),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub speed: SpeedPreset,
    /// Mouse speed multiplier (1.0 = balanced default). Higher = faster cursor moves.
    pub mouse_speed: f32,
    /// Local LLM brain pack: "fast" (Qwen2.5 0.5B, default) or "balanced" (Qwen2.5 1.5B, optional).
    pub brain: String,
    /// Local Whisper pack: "multilingual" (Bangla + English, default) or "tiny-en" (English-only 44 MB). Legacy: "base-en".
    pub speech_model: String,
    /// Spoken language for listening: "auto" (Bangla or English), "bn" (Bangla), or "en" (English only).
    /// Ignored by English-only `.en` packs. Only these 2 languages are enabled.
    pub stt_language: String,
    /// Kokoro voice id (e.g. "af_heart", "am_michael", "bf_emma").
    pub voice: String,
    pub voice_speed: f32,
    /// Speak assistant responses and task results out loud.
    pub speak_responses: bool,
    /// Ctrl+Shift+Space triggers voice input when toggled on by HUD hotkey.
    pub hotkey_triggers_voice: bool,
    pub hotkey_combo: String,
    /// Download missing model weights automatically from Hugging Face on first use.
    pub auto_download_models: bool,
    pub confirm_risky_actions: bool,
    /// Try the zero-latency built-in command grammar before asking the local LLM.
    pub prefer_instant_commands: bool,
    pub overlay_enabled: bool,
    pub overlay_duration_ms: u64,
    pub overlay_color: String,
    pub max_task_steps: Option<u32>,
    /// Use optional local Moondream vision model on demand (off by default; uses UIA + OCR normally).
    pub vision_enabled: bool,
    pub llm_temperature: f32,
    pub enable_whole_word_typing: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            speed: SpeedPreset::Balanced,
            mouse_speed: 1.0,
            brain: "fast".into(),
            speech_model: "multilingual".into(),
            stt_language: "auto".into(),
            voice: "af_heart".into(),
            voice_speed: 1.05,
            speak_responses: true,
            hotkey_triggers_voice: true,
            hotkey_combo: "ctrl+shift+space".into(),
            auto_download_models: true,
            confirm_risky_actions: true,
            prefer_instant_commands: true,
            overlay_enabled: true,
            overlay_duration_ms: 2600,
            overlay_color: "#2DD4BF".into(),
            max_task_steps: None,
            vision_enabled: false,
            llm_temperature: 0.1,
            enable_whole_word_typing: true,
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(text) => match toml::from_str::<Config>(&text) {
                Ok(cfg) => cfg.sanitized(),
                Err(_) => {
                    let _ = fs::copy(path, path.with_extension("corrupt.bak"));
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        }
    }

    pub fn sanitized(mut self) -> Self {
        if !self.mouse_speed.is_finite() {
            self.mouse_speed = 1.0;
        }
        self.mouse_speed = self.mouse_speed.clamp(0.3, 4.0);
        if !self.voice_speed.is_finite() {
            self.voice_speed = 1.0;
        }
        self.voice_speed = self.voice_speed.clamp(0.6, 1.8);
        self.overlay_duration_ms = self.overlay_duration_ms.clamp(300, 60_000);
        self.llm_temperature = self.llm_temperature.clamp(0.0, 1.2);
        self.voice = crate::models::catalog::find_voice(&self.voice).id.to_string();
        self.brain = match self.brain_preset() {
            BrainPreset::Fast => "fast".into(),
            BrainPreset::Balanced => "balanced".into(),
        };
        self.speech_model = match self.stt_preset() {
            SttPreset::TinyEn => "tiny-en".into(),
            SttPreset::BaseEn => "base-en".into(),
            SttPreset::SmallMulti => "multilingual".into(),
        };
        self.stt_language = if !self.stt_preset().multilingual() {
            // tiny.en / legacy base.en weights have only an English vocabulary (no <|bn|> token).
            "en".into()
        } else {
            normalize_stt_language(&self.stt_language).unwrap_or("auto").to_string()
        };
        self
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let clean = self.clone().sanitized();
        let text = toml::to_string_pretty(&clean).context("serialize config")?;
        write_atomic(path, text.as_bytes())
    }

    pub fn brain_preset(&self) -> BrainPreset {
        self.brain.parse().unwrap_or(BrainPreset::Fast)
    }

    pub fn stt_preset(&self) -> SttPreset {
        self.speech_model.parse().unwrap_or(SttPreset::SmallMulti)
    }

    pub fn load_from_paths(paths: &Paths) -> Self {
        Self::load(&paths.config_file())
    }

    pub fn save_to_paths(&self, paths: &Paths) -> Result<()> {
        paths.ensure_all()?;
        self.save(&paths.config_file())
    }

    pub fn max_steps(&self) -> u32 {
        self.max_task_steps.unwrap_or_else(|| self.speed.max_steps())
    }

    pub fn mouse_move_duration_ms(&self) -> u64 {
        let base = self.speed.base_mouse_move_ms() as f32;
        (base / self.mouse_speed).round().max(40.0) as u64
    }

    pub fn get_key(&self, key: &str) -> Option<String> {
        let v = match key.trim().to_ascii_lowercase().as_str() {
            "speed" => self.speed.to_string(),
            "mouse_speed" | "mouse-speed" => self.mouse_speed.to_string(),
            "brain" => self.brain.clone(),
            "speech_model" | "speech-model" | "stt" => self.speech_model.clone(),
            "stt_language" | "language" => self.stt_language.clone(),
            "voice" => self.voice.clone(),
            "voice_speed" | "voice-speed" => self.voice_speed.to_string(),
            "speak_responses" | "speak" => self.speak_responses.to_string(),
            "auto_download_models" | "auto_download" => self.auto_download_models.to_string(),
            "confirm_risky_actions" | "confirm" => self.confirm_risky_actions.to_string(),
            "prefer_instant_commands" => self.prefer_instant_commands.to_string(),
            "overlay_enabled" | "overlay" => self.overlay_enabled.to_string(),
            "overlay_color" => self.overlay_color.clone(),
            "vision_enabled" | "vision" => self.vision_enabled.to_string(),
            "hotkey_combo" => self.hotkey_combo.clone(),
            _ => return None,
        };
        Some(v)
    }

    pub fn set_key(&mut self, key: &str, value: &str) -> Result<()> {
        let k = key.trim().to_ascii_lowercase().replace('-', "_");
        let val_bool = |v: &str| -> Result<bool> {
            match v.trim().to_ascii_lowercase().as_str() {
                "true" | "yes" | "on" | "1" => Ok(true),
                "false" | "no" | "off" | "0" => Ok(false),
                _ => anyhow::bail!("Expected on/off or true/false, got '{v}'"),
            }
        };
        match k.as_str() {
            "speed" => self.speed = value.parse().map_err(anyhow::Error::msg)?,
            "mouse_speed" => self.mouse_speed = value.parse().context("mouse_speed number")?,
            "brain" => {
                let p: BrainPreset = value.parse().map_err(anyhow::Error::msg)?;
                self.brain = p.dir_name().strip_prefix("brain-").unwrap_or(p.dir_name()).to_string();
            }
            "speech_model" | "stt" => {
                let v = value.trim().to_ascii_lowercase();
                if matches!(v.as_str(), "english-only" | "english" | "en-only") {
                    self.speech_model = "tiny-en".into();
                    self.stt_language = "en".into();
                } else {
                    let p: SttPreset = value.parse().map_err(anyhow::Error::msg)?;
                    self.speech_model = match p {
                        SttPreset::TinyEn => "tiny-en".into(),
                        SttPreset::BaseEn => "base-en".into(),
                        SttPreset::SmallMulti => "multilingual".into(),
                    };
                    if p == SttPreset::SmallMulti {
                        if matches!(v.as_str(), "bangla" | "bangladeshi" | "bn" | "bengali") {
                            self.stt_language = "bn".into();
                        }
                    } else {
                        self.stt_language = "en".into();
                    }
                }
            }
            "stt_language" | "language" => {
                let l = normalize_stt_language(value).ok_or_else(|| {
                    anyhow::anyhow!(
                        "Unsupported stt_language '{}'. Freedive supports only Bangla ('bn'), English ('en'), or 'auto' (auto-detect between Bangla and English).",
                        value.trim()
                    )
                })?;
                if l != "en" && !self.stt_preset().multilingual() {
                    return Err(anyhow::anyhow!(
                        "stt_language='{}' needs the Bangla+English model (multilingual), not tiny.en English-only ears. Switch model first with: freedive config set speech_model multilingual (ears ~261 MB). Or keep English-only mode with: freedive config set stt_language en",
                        l
                    ));
                }
                self.stt_language = l.to_string();
            }
            "voice" => {
                let v = value.trim();
                anyhow::ensure!(
                    crate::models::catalog::VOICE_CHOICES.iter().any(|c| c.id.eq_ignore_ascii_case(v)),
                    "Unknown voice '{v}'"
                );
                self.voice = v.to_string();
            }
            "voice_speed" => self.voice_speed = value.parse().context("voice_speed number")?,
            "speak_responses" | "speak" => self.speak_responses = val_bool(value)?,
            "auto_download_models" | "auto_download" => self.auto_download_models = val_bool(value)?,
            "confirm_risky_actions" | "confirm" => self.confirm_risky_actions = val_bool(value)?,
            "prefer_instant_commands" => self.prefer_instant_commands = val_bool(value)?,
            "overlay_enabled" | "overlay" => self.overlay_enabled = val_bool(value)?,
            "overlay_color" => {
                crate::overlay::Color::from_hex(value)?;
                self.overlay_color = value.trim().to_string();
            }
            "vision_enabled" | "vision" => self.vision_enabled = val_bool(value)?,
            "hotkey_combo" => self.hotkey_combo = value.trim().to_string(),
            other => anyhow::bail!("Unknown config key '{other}'"),
        }
        let clean = self.clone().sanitized();
        *self = clean;
        Ok(())
    }
}

/// Normalize a spoken-language hint to the two languages this build listens in (`"en"`, `"bn"`) or `"auto"`.
/// Returns `None` for any other language so `config set` can give a clear error.
pub fn normalize_stt_language(s: &str) -> Option<&'static str> {
    match s.trim().trim_matches('"').to_ascii_lowercase().as_str() {
        "" | "auto" | "default" => Some("auto"),
        "en" | "eng" | "english" => Some("en"),
        "bn" | "ben" | "bangla" | "bengali" | "bangladeshi" => Some("bn"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_ordering_is_consistent() {
        assert!(SpeedPreset::Deliberate.settle_ms() > SpeedPreset::Balanced.settle_ms());
        assert!(SpeedPreset::Balanced.settle_ms() > SpeedPreset::Fast.settle_ms());
        assert!(SpeedPreset::Deliberate.max_steps() > SpeedPreset::Fast.max_steps());
    }

    #[test]
    fn config_roundtrip_and_sanitize() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("config.toml");
        let mut cfg = Config::default();
        cfg.speed = SpeedPreset::Fast;
        cfg.mouse_speed = 9.0; // must clamp
        cfg.voice = "not-a-voice".into(); // fallback to default voice
        cfg.save(&p).unwrap();
        let loaded = Config::load(&p);
        assert_eq!(loaded.speed, SpeedPreset::Fast);
        assert!(loaded.mouse_speed <= 4.0);
        assert_eq!(loaded.voice, "af_heart");
    }

    #[test]
    fn partial_toml_uses_defaults_for_missing_fields() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("config.toml");
        fs::write(&p, "speed = \"deliberate\"\nvoice = \"bm_george\"\n").unwrap();
        let cfg = Config::load(&p);
        assert_eq!(cfg.speed, SpeedPreset::Deliberate);
        assert_eq!(cfg.voice, "bm_george");
        assert_eq!(cfg.hotkey_combo, "ctrl+shift+space");
        assert!(cfg.auto_download_models);
    }

    #[test]
    fn config_keys_validate_values() {
        let mut cfg = Config::default();
        cfg.set_key("speed", "fast").unwrap();
        cfg.set_key("mouse-speed", "2.0").unwrap();
        cfg.set_key("voice", "bm_george").unwrap();
        assert!(cfg.set_key("voice", "../../../../tmp/x").is_err());
        assert!(cfg.set_key("speed", "ludicrous").is_err());
        assert_eq!(cfg.get_key("speed").as_deref(), Some("fast"));
        assert_eq!(cfg.get_key("mouse_speed").as_deref(), Some("2"));
    }

    #[test]
    fn language_scope_is_bangla_and_english_only() {
        let mut cfg = Config::default();
        assert_eq!(cfg.brain, "fast");
        assert_eq!(cfg.stt_preset(), SttPreset::SmallMulti);
        assert_eq!(cfg.stt_language, "auto");
        cfg.set_key("stt_language", "bn").unwrap();
        assert_eq!(cfg.stt_language, "bn");
        cfg.set_key("language", "english").unwrap();
        assert_eq!(cfg.stt_language, "en");
        cfg.set_key("stt_language", "auto").unwrap();
        assert_eq!(cfg.stt_language, "auto");
        assert!(cfg.set_key("stt_language", "hi").is_err());
        assert!(cfg.set_key("stt_language", "ja").is_err());
        // Old v0.1.0 config.toml values sanitize cleanly instead of failing.
        assert_eq!(normalize_stt_language("hi"), None);
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("config.toml");
        fs::write(&p, "stt_language = \"hi\"\n").unwrap();
        assert_eq!(Config::load(&p).stt_language, "auto");
    }
}
