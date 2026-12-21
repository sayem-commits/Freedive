use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VadConfig {
    pub sample_rate: u32,
    pub frame_ms: u64,
    pub silence_end_ms: u64,
    pub min_speech_ms: u64,
    pub max_utterance_ms: u64,
    pub pre_roll_ms: u64,
    pub min_rms: f32,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            sample_rate: 16_000,
            frame_ms: 30,
            silence_end_ms: 800,
            min_speech_ms: 220,
            max_utterance_ms: 25_000,
            pre_roll_ms: 320,
            min_rms: 0.012,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VadStep {
    pub speech_active: bool,
    /// Completed utterance (at 16 kHz mono) ready for Whisper.
    pub finished_utterance: Option<Vec<f32>>,
    pub timed_out: bool,
}

/// Streaming frame-based adaptive energy voice activity detector with pre-roll buffering.
pub struct VadSession {
    pub cfg: VadConfig,
    frame_samples: usize,
    carry: Vec<f32>,
    pre_roll: VecDeque<f32>,
    utterance: Vec<f32>,
    speaking: bool,
    speech_ms: u64,
    silence_ms: u64,
    elapsed_ms: u64,
    noise_floor: f32,
    saw_any_sound: bool,
}

impl VadSession {
    pub fn new(cfg: VadConfig) -> Self {
        let frame_samples = ((cfg.sample_rate as u64 * cfg.frame_ms) / 1000).max(160) as usize;
        let max_pre = (cfg.sample_rate as u64 * cfg.pre_roll_ms) / 1000;
        let mut pre_roll = VecDeque::new();
        pre_roll.reserve(max_pre as usize);
        Self {
            cfg,
            frame_samples,
            carry: Vec::with_capacity(frame_samples * 2),
            pre_roll,
            utterance: Vec::new(),
            speaking: false,
            speech_ms: 0,
            silence_ms: 0,
            elapsed_ms: 0,
            noise_floor: 0.004,
            saw_any_sound: false,
        }
    }

    pub fn is_speaking(&self) -> bool {
        self.speaking
    }

    pub fn speech_duration_ms(&self) -> u64 {
        self.speech_ms
    }

    /// Feed arbitrary-length chunks of mono samples at `cfg.sample_rate`.
    pub fn push(&mut self, samples: &[f32]) -> VadStep {
        self.carry.extend_from_slice(samples);
        let mut finished = None;
        let mut timed_out = false;

        while self.carry.len() >= self.frame_samples {
            if timed_out || finished.is_some() {
                // Drain remaining carried samples after an endpoint decision.
                self.carry.drain(..self.frame_samples);
                continue;
            }
            let frame: Vec<f32> = self.carry.drain(..self.frame_samples).collect();
            self.elapsed_ms += self.cfg.frame_ms;
            let frame_energy = rms(&frame);

            let threshold = self
                .cfg
                .min_rms
                .max(self.noise_floor * 3.2);
            let is_speech_frame = frame_energy >= threshold;

            if !self.speaking {
                if !is_speech_frame {
                    self.noise_floor = (self.noise_floor * 0.95 + frame_energy * 0.05).min(self.cfg.min_rms * 2.5);
                }
                let max_pre_samples =
                    (self.cfg.sample_rate as u64 * self.cfg.pre_roll_ms) as usize / 1000;
                for &s in &frame {
                    self.pre_roll.push_back(s);
                    while self.pre_roll.len() > max_pre_samples.max(self.frame_samples) {
                        self.pre_roll.pop_front();
                    }
                }
                if is_speech_frame {
                    self.speaking = true;
                    self.speech_ms = self.cfg.frame_ms;
                    self.silence_ms = 0;
                    self.saw_any_sound = true;
                    self.utterance.clear();
                    self.utterance.extend(self.pre_roll.drain(..));
                }
            } else {
                self.utterance.extend_from_slice(&frame);
                if is_speech_frame {
                    self.speech_ms += self.cfg.frame_ms;
                    self.silence_ms = 0;
                    // Track downward only so continuous speech never becomes its own noise floor.
                    if frame_energy < self.noise_floor {
                        self.noise_floor = self.noise_floor * 0.9 + frame_energy * 0.1;
                    }
                } else {
                    self.silence_ms += self.cfg.frame_ms;
                    self.noise_floor = self.noise_floor * 0.98 + frame_energy * 0.02;
                }

                if self.silence_ms >= self.cfg.silence_end_ms {
                    if self.speech_ms >= self.cfg.min_speech_ms {
                        finished = Some(std::mem::take(&mut self.utterance));
                        self.speaking = false;
                        self.speech_ms = 0;
                        self.silence_ms = 0;
                    } else {
                        // Too short to be a real command (keyboard click etc.): keep or reset pre-roll.
                        self.utterance.clear();
                        self.speaking = false;
                        self.speech_ms = 0;
                        self.silence_ms = 0;
                    }
                }
            }

            if finished.is_none() && self.utterance.len() as u64 >= (self.cfg.sample_rate as u64 * self.cfg.max_utterance_ms) / 1000 {
                finished = Some(std::mem::take(&mut self.utterance));
                self.speaking = false;
                timed_out = true;
            }
        }

        VadStep {
            speech_active: self.speaking,
            finished_utterance: finished,
            timed_out,
        }
    }

    /// Flush and return buffered speech (e.g. when user presses a key to finish talking).
    pub fn finish_now(&mut self) -> Option<Vec<f32>> {
        if !self.speaking || self.speech_ms < 120 {
            self.speaking = false;
            self.utterance.clear();
            self.speech_ms = 0;
            return None;
        }
        self.speaking = false;
        self.speech_ms = 0;
        self.silence_ms = 0;
        Some(std::mem::take(&mut self.utterance))
    }

    pub fn saw_any_sound(&self) -> bool {
        self.saw_any_sound
    }
}

pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum / samples.len() as f64).sqrt() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(ms: u64, amp: f32) -> Vec<f32> {
        let n = (16_000u64 * ms / 1000) as usize;
        (0..n).map(|i| (i as f32 * 2.0 * std::f32::consts::PI * 220.0 / 16_000.0).sin() * amp).collect()
    }

    #[test]
    fn detects_phrase_after_silence_and_trims_with_endpointing() {
        let mut vad = VadSession::new(VadConfig { silence_end_ms: 450, min_speech_ms: 180, ..Default::default() });
        // 1 second of quiet room noise (amp 0.001).
        let noise = tone(1000, 0.001);
        assert!(vad.push(&noise).finished_utterance.is_none());
        assert!(!vad.is_speaking());

        // Speak for 700 ms at amp 0.2.
        assert!(vad.push(&tone(700, 0.2)).finished_utterance.is_none());
        assert!(vad.is_speaking());
        assert_eq!(vad.speech_duration_ms(), 690);

        // 500 ms of silence -> ends utterance.
        let step = vad.push(&tone(500, 0.001));
        let utt = step.finished_utterance.expect("utterance should finish after silence");
        assert!(!vad.is_speaking());
        // Should include pre-roll (~320ms) plus speech, ~1s total.
        assert!(utt.len() > 13_000 && utt.len() < 30_000, "got {} samples", utt.len());
    }

    #[test]
    fn ignores_short_keyboard_clicks_and_times_out_long_audio() {
        let mut vad = VadSession::new(VadConfig { silence_end_ms: 300, min_speech_ms: 200, max_utterance_ms: 3000, ..Default::default() });
        assert!(vad.push(&tone(30, 0.2)).finished_utterance.is_none());
        // Silence longer than silence_end_ms after a tiny click.
        assert!(vad.push(&tone(400, 0.0)).finished_utterance.is_none());
        assert!(!vad.is_speaking());

        // Continuous loud speech past max_utterance_ms times out.
        let step = vad.push(&tone(3500, 0.2));
        assert!(step.finished_utterance.is_some());
        assert!(step.timed_out);
    }
}
