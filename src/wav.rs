//! Minimal RIFF/WAVE reader used by the offline `--transcribe` test command.

pub struct WavAudio {
    pub samples: Vec<f32>,
    pub rate: u32,
}

struct Format {
    tag: u16,
    channels: usize,
    rate: u32,
    bits: u16,
}

fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

pub fn read_wav(bytes: &[u8]) -> Result<WavAudio, String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a RIFF/WAVE file".to_string());
    }
    let mut format: Option<Format> = None;
    let mut data: Option<&[u8]> = None;
    let mut pos = 12;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = le32(bytes, pos + 4) as usize;
        let body_start = pos + 8;
        let body_end = body_start.saturating_add(size).min(bytes.len());
        let body = &bytes[body_start..body_end];
        if id == b"fmt " && body.len() >= 16 {
            let raw_tag = le16(body, 0);
            let tag = if raw_tag == 0xFFFE && body.len() >= 26 {
                le16(body, 24)
            } else {
                raw_tag
            };
            format = Some(Format {
                tag,
                channels: usize::from(le16(body, 2)),
                rate: le32(body, 4),
                bits: le16(body, 14),
            });
        } else if id == b"data" {
            data = Some(body);
        }
        pos = body_start.saturating_add(size).saturating_add(size & 1);
    }
    let format = format.ok_or_else(|| "missing fmt chunk".to_string())?;
    let data = data.ok_or_else(|| "missing data chunk".to_string())?;
    if format.channels == 0 || format.rate == 0 {
        return Err("invalid audio format".to_string());
    }

    let interleaved: Vec<f32> = match (format.tag, format.bits) {
        (1, 16) => data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| f32::from(i16::from_le_bytes(*c)) / 32_768.0)
            .collect(),
        (1, 24) => data
            .as_chunks::<3>()
            .0
            .iter()
            .map(|c| {
                let mut value = i32::from(c[0]) | (i32::from(c[1]) << 8) | (i32::from(c[2]) << 16);
                if value & 0x80_0000 != 0 {
                    value |= !0xFF_FFFF;
                }
                value as f32 / 8_388_608.0
            })
            .collect(),
        (1, 32) => data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| i32::from_le_bytes(*c) as f32 / 2_147_483_648.0)
            .collect(),
        (3, 32) => data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect(),
        _ => {
            return Err(format!(
                "unsupported WAV encoding (tag {}, {} bits)",
                format.tag, format.bits
            ));
        }
    };

    let channels = format.channels;
    let samples: Vec<f32> = if channels == 1 {
        interleaved
    } else {
        interleaved
            .chunks_exact(channels)
            .map(|frame| frame.iter().sum::<f32>() / channels as f32)
            .collect()
    };
    Ok(WavAudio {
        samples,
        rate: format.rate,
    })
}
