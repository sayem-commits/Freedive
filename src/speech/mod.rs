pub mod dsp;
pub mod vad;
pub mod wav;

#[cfg(feature = "local-brain")]
pub mod engines;

use crate::cancel::CancelToken;
use anyhow::{bail, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
#[cfg(test)]
use std::time::Instant;
use vad::VadConfig;

use crate::{lock, read, write};

#[derive(Clone, Debug)]
pub struct TtsOutput {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

/// In-process neural text-to-speech engine (implemented by Kokoro on Candle via any-tts).
pub trait TextToSpeech: Send {
    fn synthesize(&mut self, text: &str, voice: &str, speed: f32) -> Result<TtsOutput>;
    fn voices(&self) -> Vec<String> {
        Vec::new()
    }
}

/// In-process neural speech-to-text engine (implemented by Whisper on Candle).
pub trait SpeechToText: Send {
    /// Transcribe mono samples; the implementation resamples to 16 kHz if needed or expects `sample_rate`.
    fn transcribe(&mut self, samples: &[f32], sample_rate: u32, language: &str) -> Result<String>;
}

/// Speakers/microphone abstraction so speech orchestration is cross-platform and unit-testable.
pub trait AudioDevice: Send + Sync {
    fn is_available(&self) -> bool;
    /// Play samples until finished, cancelled, or a barge-in callback returns true.
    /// Return `Ok(true)` when playback finished, `Ok(false)` when cancelled or barged in.
    fn play(&self, samples: &[f32], sample_rate: u32, cancel: &CancelToken, on_progress: &dyn Fn() -> bool) -> Result<bool>;
    /// Record mono audio from the microphone and endpoint via VAD. Returns captured samples at `vad_cfg.sample_rate`.
    fn capture_utterance(&self, vad_cfg: VadConfig, prompt_played: bool, cancel: &CancelToken) -> Result<Vec<f32>>;
}

/// High-level voice interface used by the agent, HUD and CLI.
pub trait SpeechBridge: Send + Sync {
    fn speak(&self, text: &str, cancel: &CancelToken) -> Result<()>;
    fn listen(&self, prompt: Option<&str>, cancel: &CancelToken) -> Result<String>;
    fn is_enabled(&self) -> bool {
        true
    }
    /// Optional voice/STT preferences hook (implemented by SpeechManager).
    fn apply_speech_preferences(&self, _voice: &str, _speed: f32, _stt_lang: &str) {}
    /// Drop any cached STT model instance so the next `listen()` builds one from the current preset.
    fn invalidate_stt(&self) {}
}

/// Used in tests or when voice isn't enabled.
pub struct NullSpeechBridge {
    pub spoken: Mutex<Vec<String>>,
    pub fake_transcripts: Mutex<Vec<String>>,
    pub enabled: bool,
}

impl Default for NullSpeechBridge {
    fn default() -> Self {
        Self {
            spoken: Mutex::new(Vec::new()),
            fake_transcripts: Mutex::new(Vec::new()),
            enabled: true,
        }
    }
}

impl SpeechBridge for NullSpeechBridge {
    fn speak(&self, text: &str, _cancel: &CancelToken) -> Result<()> {
        lock(&self.spoken).push(text.to_string());
        Ok(())
    }

    fn listen(&self, _prompt: Option<&str>, _cancel: &CancelToken) -> Result<String> {
        let mut q = lock(&self.fake_transcripts);
        if q.is_empty() {
            bail!("No simulated speech input configured");
        }
        Ok(q.remove(0))
    }

    fn is_enabled(&self) -> bool {
        self.enabled
    }
}

/// Factory for TTS/STT instances (lazy construction on background worker or first use).
#[cfg(feature = "local-ai")]
pub trait VoiceModelFactory: Send + Sync {
    fn load_tts(&self) -> Result<Box<dyn TextToSpeech>>;
    fn load_stt(&self) -> Result<Box<dyn SpeechToText>>;
}

/// Cross-platform speech coordinator combining TTS, mic audio (with VAD), STT and barge-in logic.
pub struct SpeechManager {
    tts: Mutex<Option<Box<dyn TextToSpeech>>>,
    stt: Mutex<Option<Box<dyn SpeechToText>>>,
    tts_factory: Mutex<Option<Box<dyn Fn() -> Result<Box<dyn TextToSpeech>> + Send + Sync>>>,
    stt_factory: Mutex<Option<Box<dyn Fn() -> Result<Box<dyn SpeechToText>> + Send + Sync>>>,
    audio: Arc<dyn AudioDevice>,
    voice: RwLock<String>,
    voice_speed: Mutex<f32>,
    stt_language: RwLock<String>,
    pub enabled: AtomicBool,
}

impl SpeechManager {
    pub fn new(audio: Arc<dyn AudioDevice>) -> Self {
        Self {
            tts: Mutex::new(None),
            stt: Mutex::new(None),
            tts_factory: Mutex::new(None),
            stt_factory: Mutex::new(None),
            audio,
            voice: RwLock::new("af_heart".into()),
            voice_speed: Mutex::new(1.05),
            stt_language: RwLock::new("auto".into()),
            enabled: AtomicBool::new(true),
        }
    }

    pub fn set_tts_factory<F>(&self, f: F)
    where
        F: Fn() -> Result<Box<dyn TextToSpeech>> + Send + Sync + 'static,
    {
        *lock(&self.tts_factory) = Some(Box::new(f));
    }

    pub fn set_stt_factory<F>(&self, f: F)
    where
        F: Fn() -> Result<Box<dyn SpeechToText>> + Send + Sync + 'static,
    {
        *lock(&self.stt_factory) = Some(Box::new(f));
    }

    pub fn set_voice(&self, voice: &str, speed: f32) {
        *write(&self.voice) = voice.to_string();
        *lock(&self.voice_speed) = speed.clamp(0.6, 1.8);
    }

    pub fn set_stt_language(&self, lang: &str) {
        // Language scope is fixed to Bangla (`bn`) and English (`en`), plus `auto` between only those two.
        let l = crate::config::normalize_stt_language(lang).unwrap_or("auto").to_string();
        *write(&self.stt_language) = l;
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Release);
    }

    /// Unload the currently cached Whisper STT model (e.g. after switching speech_model or downloading new weights).
    pub fn invalidate_stt(&self) {
        *lock(&self.stt) = None;
    }

    pub fn speak(&self, text: &str, cancel: &CancelToken) -> Result<()> {
        let clean = crate::paths::truncate_utf8(text.trim(), 1200);
        if clean.is_empty() || cancel.is_cancelled() {
            return Ok(());
        }
        if !self.enabled.load(Ordering::Acquire) {
            bail!("Speech output is turned off");
        }
        self.ensure_tts_loaded()?;
        let mut guard = lock(&self.tts);
        let engine = guard.as_mut().expect("tts loaded");
        let voice = read(&self.voice).clone();
        let speed = *lock(&self.voice_speed);
        let out = engine.synthesize(clean, &voice, speed)?;
        if cancel.is_cancelled() {
            return Ok(());
        }
        let played = self.audio.play(&out.samples, out.sample_rate, cancel, &|| false)?;
        if !played && !cancel.is_cancelled() {
            // Playback interrupted (barge-in hook signal).
            return Ok(());
        }
        Ok(())
    }

    pub fn listen(&self, prompt: Option<&str>, cancel: &CancelToken, silence_ms: u64) -> Result<String> {
        if let Some(p) = prompt {
            // Prompt plays uninterruptibly by listen's cancel token.
            if !p.trim().is_empty() {
                let _ = self.speak(p, cancel);
            }
            if cancel.is_cancelled() {
                bail!("Cancelled");
            }
        }
        if !self.audio.is_available() {
            bail!("No working microphone is available on this computer");
        }
        let cfg = VadConfig {
            silence_end_ms: silence_ms,
            ..Default::default()
        };
        let samples = self.audio.capture_utterance(cfg, prompt.is_some(), cancel)?;
        if cancel.is_cancelled() {
            bail!("Listening cancelled");
        }
        if samples.is_empty() {
            bail!("I didn't hear anything. Please try speaking again.");
        }
        self.ensure_stt_loaded()?;
        let mut guard = lock(&self.stt);
        let stt = guard.as_mut().expect("stt loaded");
        let lang = read(&self.stt_language).clone();
        let text = stt.transcribe(&samples, cfg.sample_rate, &lang)?;
        let text = clean_transcript(&text);
        if text.is_empty() {
            bail!("Couldn't understand any words in that recording.");
        }
        Ok(text)
    }

    pub fn transcribe_audio(&self, samples: &[f32], sample_rate: u32, language: &str) -> Result<String> {
        self.ensure_stt_loaded()?;
        let mut guard = lock(&self.stt);
        let stt = guard.as_mut().expect("stt loaded");
        stt.transcribe(samples, sample_rate, language).map(|t| clean_transcript(&t))
    }

    pub fn synthesize_wav(&self, text: &str, voice: &str, speed: f32) -> Result<(Vec<f32>, u32)> {
        self.ensure_tts_loaded()?;
        let mut guard = lock(&self.tts);
        let out = guard
            .as_mut()
            .expect("tts loaded")
            .synthesize(text, voice, speed)?;
        Ok((out.samples, out.sample_rate))
    }

    fn ensure_tts_loaded(&self) -> Result<()> {
        if lock(&self.tts).is_some() {
            return Ok(());
        }
        let factory_guard = lock(&self.tts_factory);
        let factory = factory_guard
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Text-to-speech engine is not configured on this build"))?;
        let tts = factory()?;
        let mut guard = lock(&self.tts);
        if guard.is_none() {
            *guard = Some(tts);
        }
        Ok(())
    }

    pub fn clear_cached_stt(&self) {
        *lock(&self.stt) = None;
    }

    pub fn clear_cached_tts(&self) {
        *lock(&self.tts) = None;
    }

    fn ensure_stt_loaded(&self) -> Result<()> {
        if lock(&self.stt).is_some() {
            return Ok(());
        }
        let factory_guard = lock(&self.stt_factory);
        let factory = factory_guard
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Speech-to-text engine is not configured on this build"))?;
        let stt = factory()?;
        let mut guard = lock(&self.stt);
        if guard.is_none() {
            *guard = Some(stt);
        }
        Ok(())
    }
}

impl SpeechBridge for SpeechManager {
    fn invalidate_stt(&self) {
        SpeechManager::invalidate_stt(self);
    }

    fn speak(&self, text: &str, cancel: &CancelToken) -> Result<()> {
        SpeechManager::speak(self, text, cancel)
    }

    fn listen(&self, prompt: Option<&str>, cancel: &CancelToken) -> Result<String> {
        self.listen(prompt, cancel, 800)
    }

    fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    fn apply_speech_preferences(&self, voice: &str, speed: f32, stt_lang: &str) {
        self.set_voice(voice, speed);
        self.set_stt_language(stt_lang);
    }
}

/// Remove Whisper hallucinations on silence and common non-word markers.
pub fn clean_transcript(raw: &str) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    for bad in [
        "[blank_audio]", "[silence]", "(silence)", "(blank)", "you", "thank you.", "thanks for watching.",
        "thanks for watching!", "subtitles by the amara.org community",
    ] {
        if lower == bad {
            // "thank you" is legitimate on its own? Keep only non-word tags out; for silence hallucinations only strip bracketed ones.
            if bad.starts_with('[') || bad.starts_with('(') {
                return String::new();
            }
        }
    }
    trimmed
        .replace("<|notimestamps|>", "")
        .replace("<|endoftext|>", "")
        .trim()
        .to_string()
}

/// Silence audio device for Linux / non-Windows hosts (clearly reports unsupported hardware).
pub struct UnsupportedAudio;

impl AudioDevice for UnsupportedAudio {
    fn is_available(&self) -> bool {
        false
    }

    fn play(&self, _samples: &[f32], _sample_rate: u32, _cancel: &CancelToken, _on_progress: &dyn Fn() -> bool) -> Result<bool> {
        bail!("Live speaker playback uses Windows 10 WASAPI (cpal). On Windows, Freedive plays speech automatically. On this host, use `freedive tts \"text\" --out file.wav` to generate a WAV file.");
    }

    fn capture_utterance(&self, _cfg: VadConfig, _prompt_played: bool, _cancel: &CancelToken) -> Result<Vec<f32>> {
        bail!("Live microphone capture uses Windows 10 WASAPI (cpal). On this host, use `freedive transcribe path/to/speech.wav` to test Whisper speech recognition.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct FakeTts;
    impl TextToSpeech for FakeTts {
        fn synthesize(&mut self, text: &str, _voice: &str, _speed: f32) -> Result<TtsOutput> {
            assert!(!text.is_empty());
            Ok(TtsOutput { samples: vec![0.2f32; 24_000 / 10], sample_rate: 24_000 })
        }
    }

    struct FakeStt;
    impl SpeechToText for FakeStt {
        fn transcribe(&mut self, samples: &[f32], sr: u32, _lang: &str) -> Result<String> {
            assert!(sr > 0 && !samples.is_empty());
            Ok("  open notepad  ".to_string())
        }
    }

    struct FakeAudio {
        pcm: Vec<f32>,
        played: AtomicUsize,
    }
    impl AudioDevice for FakeAudio {
        fn is_available(&self) -> bool { true }
        fn play(&self, samples: &[f32], _sr: u32, cancel: &CancelToken, on_prog: &dyn Fn() -> bool) -> Result<bool> {
            self.played.fetch_add(samples.len(), Ordering::SeqCst);
            Ok(!cancel.is_cancelled() && !on_prog())
        }
        fn capture_utterance(&self, _cfg: VadConfig, _prompt_played: bool, _cancel: &CancelToken) -> Result<Vec<f32>> {
            Ok(self.pcm.clone())
        }
    }

    #[test]
    fn speech_manager_lazy_loads_tts_and_stt_and_cleans_text() {
        let audio = Arc::new(FakeAudio { pcm: vec![0.05f32; 4000], played: AtomicUsize::new(0) });
        let mgr = SpeechManager::new(audio.clone());
        mgr.set_tts_factory(|| Ok(Box::new(FakeTts)));
        mgr.set_stt_factory(|| Ok(Box::new(FakeStt)));
        let cancel = CancelToken::new();
        mgr.speak("Hello there", &cancel).unwrap();
        assert!(audio.played.load(Ordering::SeqCst) > 0);
        let text = mgr.listen(Some("Listening"), &cancel, 600).unwrap();
        assert_eq!(text, "open notepad");
        let (_wav_samples, rate) = mgr.synthesize_wav("test", "af_heart", 1.0).unwrap();
        assert_eq!(rate, 24_000);
        assert!(Instant::now().elapsed().as_millis() < 100);
    }
}
