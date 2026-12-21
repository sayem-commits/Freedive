use anyhow::{bail, Result};
use std::path::Path;

/// Encode mono or interleaved 32-bit float audio in [-1,1] as a standard 16-bit PCM RIFF WAVE file.
pub fn encode_wav_i16(samples: &[f32], sample_rate: u32, channels: u16) -> Vec<u8> {
    let channels = channels.max(1);
    let data_len = (samples.len() * 2) as u32;
    let byte_rate = sample_rate.saturating_mul(channels as u32).saturating_mul(2);
    let block_align = channels * 2;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36u32.saturating_add(data_len)).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM format tag
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let v = (clamped * 32767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

pub fn write_wav(path: &Path, samples: &[f32], sample_rate: u32) -> anyhow::Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(path, encode_wav_i16(samples, sample_rate, 1))?;
    Ok(())
}

/// Decode WAV bytes (PCM 8/16/24/32-bit or IEEE float 32-bit) to mono f32 in roughly [-1, 1] and sample rate.
pub fn decode_wav_to_mono(bytes: &[u8]) -> Result<(Vec<f32>, u32)> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        bail!("File is not a RIFF/WAVE audio file");
    }
    let mut pos = 12usize;
    let mut fmt: Option<(u16, u16, u32, u16)> = None; // (audio_format, channels, sample_rate, bits)
    let mut data_chunk: Option<&[u8]> = None;

    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let start = pos + 8;
        let end = (start + size).min(bytes.len());
        match id {
            b"fmt " => {
                if end - start >= 16 {
                    let format = u16::from_le_bytes(bytes[start..start + 2].try_into().unwrap());
                    let channels = u16::from_le_bytes(bytes[start + 2..start + 4].try_into().unwrap()).max(1);
                    let sr = u32::from_le_bytes(bytes[start + 4..start + 8].try_into().unwrap());
                    let bits = u16::from_le_bytes(bytes[start + 14..start + 16].try_into().unwrap());
                    // WAVE_FORMAT_EXTENSIBLE (0xFFFE): subformat GUID starts at byte 24 of fmt chunk.
                    let actual_format = if format == 0xFFFE && end - start >= 40 {
                        u16::from_le_bytes(bytes[start + 24..start + 26].try_into().unwrap())
                    } else {
                        format
                    };
                    fmt = Some((actual_format, channels, sr, bits));
                }
            }
            b"data" => {
                data_chunk = Some(&bytes[start..end]);
            }
            _ => {}
        }
        pos = start + size + (size & 1);
    }

    let (format, channels, sr, bits) = fmt.ok_or_else(|| anyhow::anyhow!("WAV has no fmt chunk"))?;
    let raw = data_chunk.ok_or_else(|| anyhow::anyhow!("WAV has no data chunk"))?;
    let ch = channels.max(1) as usize;
    let mut mono = Vec::new();

    match (format, bits) {
        (1, 8) => {
            for frame in raw.chunks(ch) {
                let avg = frame.iter().map(|&b| (b as f32 - 128.0) / 128.0).sum::<f32>() / ch as f32;
                mono.push(avg);
            }
        }
        (1, 16) => {
            for frame in raw.chunks_exact(2 * ch) {
                let mut acc = 0f32;
                for c in 0..ch {
                    let i = c * 2;
                    let v = i16::from_le_bytes([frame[i], frame[i + 1]]) as f32 / 32768.0;
                    acc += v;
                }
                mono.push(acc / ch as f32);
            }
        }
        (1, 24) => {
            for frame in raw.chunks_exact(3 * ch) {
                let mut acc = 0f32;
                for c in 0..ch {
                    let i = c * 3;
                    let v = ((frame[i] as i32) | ((frame[i + 1] as i32) << 8) | ((frame[i + 2] as i32) << 16)) << 8 >> 8;
                    acc += v as f32 / 8_388_608.0;
                }
                mono.push(acc / ch as f32);
            }
        }
        (1, 32) => {
            for frame in raw.chunks_exact(4 * ch) {
                let mut acc = 0f32;
                for c in 0..ch {
                    let i = c * 4;
                    acc += i32::from_le_bytes([frame[i], frame[i + 1], frame[i + 2], frame[i + 3]]) as f32 / 2_147_483_648.0;
                }
                mono.push(acc / ch as f32);
            }
        }
        (3, 32) => {
            for frame in raw.chunks_exact(4 * ch) {
                let mut acc = 0f32;
                for c in 0..ch {
                    let i = c * 4;
                    acc += f32::from_le_bytes([frame[i], frame[i + 1], frame[i + 2], frame[i + 3]]);
                }
                mono.push(acc / ch as f32);
            }
        }
        _ => bail!("Unsupported WAV encoding format={format}, bits={bits}"),
    }

    Ok((mono, sr))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_roundtrip_preserves_samples_and_rate() {
        let samples: Vec<f32> = (0..8000).map(|i| ((i % 80) as f32 / 40.0 - 1.0) * 0.8).collect();
        let bytes = encode_wav_i16(&samples, 24_000, 1);
        let (decoded, sr) = decode_wav_to_mono(&bytes).unwrap();
        assert_eq!(sr, 24_000);
        assert_eq!(decoded.len(), samples.len());
        for (a, b) in samples.iter().zip(decoded.iter()) {
            assert!((a - b).abs() < 0.001);
        }
    }

    #[test]
    fn rejects_non_wav_bytes() {
        assert!(decode_wav_to_mono(b"not a wave file at all").is_err());
    }
}
