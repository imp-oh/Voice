//! Own code: tiny WAV reader (PCM 16/24/32-bit and float 32/64) -> mono f32 + sample rate.
//! Used by the `--wav` replay mode that feeds a file through the same VAD / ASR pipeline
//! when no microphone is available.

pub struct WavData {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

fn read_u16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn read_u32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

pub fn load_wav(path: &std::path::Path) -> Result<WavData, String> {
    let b = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err("not a RIFF/WAVE file".into());
    }
    let mut pos = 12usize;
    let mut fmt: Option<(u16, u16, u32, u16)> = None; // format, channels, rate, bits
    let mut data: Option<(usize, usize)> = None;

    while pos + 8 <= b.len() {
        let id = &b[pos..pos + 4];
        let size = read_u32(&b, pos + 4) as usize;
        let body = pos + 8;
        let end = body.saturating_add(size).min(b.len());
        if id == b"fmt " && end - body >= 16 {
            let mut format = read_u16(&b, body);
            let channels = read_u16(&b, body + 2);
            let rate = read_u32(&b, body + 4);
            let _byte_rate = read_u32(&b, body + 8);
            let _block_align = read_u16(&b, body + 12);
            let bits = read_u16(&b, body + 14);
            // WAVE_FORMAT_EXTENSIBLE: real format is the first 2 bytes of the SubFormat GUID.
            if format == 0xFFFE && end - body >= 40 {
                format = read_u16(&b, body + 24);
            }
            fmt = Some((format, channels, rate, bits));
        } else if id == b"data" {
            data = Some((body, end));
        }
        pos = body.saturating_add(size + (size & 1));
    }

    let (format, channels, rate, bits) = fmt.ok_or("missing fmt chunk")?;
    let (dstart, dend) = data.ok_or("missing data chunk")?;
    let channels = channels.max(1) as usize;
    let bytes_per_sample = (bits / 8) as usize;
    if bytes_per_sample == 0 {
        return Err("unsupported bits per sample".into());
    }
    let frame_bytes = bytes_per_sample * channels;
    let n_frames = (dend - dstart) / frame_bytes;
    let raw = &b[dstart..dstart + n_frames * frame_bytes];

    let mut samples = Vec::with_capacity(n_frames);
    for f in 0..n_frames {
        let mut acc = 0f32;
        for c in 0..channels {
            let o = f * frame_bytes + c * bytes_per_sample;
            let s = match (format, bits) {
                (1, 16) => i16::from_le_bytes([raw[o], raw[o + 1]]) as f32 / 32_768.0,
                (1, 24) => {
                    let v = i32::from_le_bytes([0, raw[o], raw[o + 1], raw[o + 2]]) >> 8;
                    v as f32 / 8_388_608.0
                }
                (1, 32) => i32::from_le_bytes([raw[o], raw[o + 1], raw[o + 2], raw[o + 3]]) as f32 / 2_147_483_648.0,
                (1, 8) => (raw[o] as f32 - 128.0) / 128.0,
                (3, 32) => f32::from_le_bytes([raw[o], raw[o + 1], raw[o + 2], raw[o + 3]]),
                (3, 64) => {
                    f64::from_le_bytes([raw[o], raw[o + 1], raw[o + 2], raw[o + 3], raw[o + 4], raw[o + 5], raw[o + 6], raw[o + 7]])
                        as f32
                }
                _ => return Err(format!("unsupported wav format={format} bits={bits}")),
            };
            acc += s;
        }
        samples.push(acc / channels as f32);
    }
    Ok(WavData { samples, sample_rate: rate })
}

/// Write mono 16-bit PCM WAV (used by the capture probes to dump evidence audio).
pub fn write_wav_pcm16(path: &std::path::Path, samples: &[f32], sample_rate: u32) -> Result<(), String> {
    let data_len = (samples.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + data_len as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data_len).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&sample_rate.to_le_bytes());
    b.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    for &s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        b.extend_from_slice(&v.to_le_bytes());
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(path, &b).map_err(|e| format!("写 {} 失败：{e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm16_roundtrip() {
        let dir = std::env::temp_dir();
        let path = dir.join("voice_studio_wav_write_test.wav");
        let input = vec![0.0f32, 0.25, -0.5, 0.75];
        write_wav_pcm16(&path, &input, 16_000).unwrap();
        let w = load_wav(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(w.sample_rate, 16_000);
        assert_eq!(w.samples.len(), 4);
        for (a, b) in input.iter().zip(w.samples.iter()) {
            assert!((a - b).abs() < 1e-3);
        }
    }

    #[test]
    fn reads_pcm16_stereo() {
        let dir = std::env::temp_dir();
        let path = dir.join("voice_studio_wav_test.wav");
        // 2 frames of stereo PCM16: L=0.5, R=-0.5 -> mono 0.0
        let data: [i16; 4] = [16384, -16384, 8192, 8192];
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36u32 + 16).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&48_000u32.to_le_bytes());
        bytes.extend_from_slice(&(48_000u32 * 4).to_le_bytes());
        bytes.extend_from_slice(&4u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        for s in data {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        std::fs::write(&path, &bytes).unwrap();
        let w = load_wav(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(w.sample_rate, 48_000);
        assert_eq!(w.samples.len(), 2);
        assert!((w.samples[0] - 0.0).abs() < 1e-3);
        assert!((w.samples[1] - 0.25).abs() < 1e-3);
    }
}
