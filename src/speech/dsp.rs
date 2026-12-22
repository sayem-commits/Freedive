/// Windowed-sinc low-pass interpolation resampler (pure Rust, anti-aliased for downsample).
pub fn resample(input: &[f32], in_rate: u32, out_rate: u32) -> Vec<f32> {
    if input.is_empty() || in_rate == 0 || out_rate == 0 {
        return Vec::new();
    }
    if in_rate == out_rate {
        return input.to_vec();
    }
    let ratio = out_rate as f64 / in_rate as f64;
    let out_len = ((input.len() as f64) * ratio).round() as usize;
    if out_len == 0 {
        return Vec::new();
    }

    let half_taps: isize = 48;
    let cutoff = (in_rate.min(out_rate) as f64 * 0.45) / (in_rate.max(out_rate) as f64).max(1.0);
    // Cutoff normalized to input sample rate for the input-stepped kernel:
    let fc = (in_rate.min(out_rate) as f64 * 0.45 / in_rate as f64).min(0.45);
    let _ = cutoff;
    let scale = if out_rate < in_rate { out_rate as f64 / in_rate as f64 } else { 1.0 };
    let norm_fc = if out_rate < in_rate { fc } else { 0.45 };

    let mut out = vec![0f32; out_len];
    for (n, slot) in out.iter_mut().enumerate() {
        let src_pos = n as f64 / ratio;
        let center = src_pos.floor() as isize;
        let mut sum = 0.0f64;
        let mut wsum = 0.0f64;
        for k in -half_taps..=half_taps {
            let idx = center + k;
            if idx < 0 || idx as usize >= input.len() {
                continue;
            }
            let x = (src_pos - idx as f64) * norm_fc;
            let sinc = if x.abs() < 1e-9 {
                2.0 * norm_fc
            } else {
                let pix = std::f64::consts::PI * x;
                (pix.sin() / pix) * 2.0 * norm_fc
            };
            // Blackman window across 2*half_taps.
            let u = (idx as f64 - src_pos).abs() / half_taps as f64;
            let window = if u >= 1.0 {
                0.0
            } else {
                0.42 + 0.5 * (std::f64::consts::PI * u).cos() + 0.08 * (2.0 * std::f64::consts::PI * u).cos()
            };
            let _ = scale;
            let w = sinc * window;
            sum += input[idx as usize] as f64 * w;
            wsum += w;
        }
        let val = if wsum.abs() > 1e-12 { sum / wsum } else { sum };
        *slot = val.clamp(-1.0, 1.0) as f32;
    }
    out
}

pub fn fast_resample(input: &[f32], in_rate: u32, out_rate: u32) -> Vec<f32> {
    // Use windowed-sinc for big quality gains on mic/speaker conversions.
    resample(input, in_rate, out_rate)
}

pub fn mix_interleaved_to_mono(data: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return data.to_vec();
    }
    data.chunks(channels)
        .map(|frame| {
            if frame.is_empty() {
                0.0
            } else {
                frame.iter().map(|&x| x as f64).sum::<f64>() as f32 / frame.len() as f32
            }
        })
        .collect()
}

pub fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0f32, |acc, &s| acc.max(s.abs()))
}

pub fn clamp_output(samples: &mut [f32]) {
    for s in samples.iter_mut() {
        *s = s.clamp(-0.98, 0.98);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_preserves_tone_frequency() {
        // 1 second of 440 Hz sine at 48 kHz -> resample to 16 kHz -> check zero crossings.
        let sr_in = 48_000u32;
        let samples: Vec<f32> = (0..sr_in)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / sr_in as f32).sin() * 0.5)
            .collect();
        let out = resample(&samples, sr_in, 16_000);
        assert!((out.len() as i64 - 16_000).abs() < 3);
        let crossings = out
            .windows(2)
            .filter(|w| (w[0] >= 0.0 && w[1] < 0.0) || (w[0] <= 0.0 && w[1] > 0.0))
            .count();
        assert!((crossings as i32 - 880).abs() < 40, "crossings={crossings}");
        assert!(peak(&out) > 0.3 && peak(&out) < 0.8);
    }

    #[test]
    fn stereo_downmix_averages_channels() {
        let stereo = [1.0, -1.0, 0.5, 0.5];
        let mono = mix_interleaved_to_mono(&stereo, 2);
        assert_eq!(mono, vec![0.0, 0.5]);
    }
}
