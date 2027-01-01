//! On-demand microphone capture that delivers 16 kHz mono `f32` chunks.
//!
//! The input stream is opened only while dictating and dropped when recording
//! ends, so no microphone handle and no audio thread stay alive between
//! dictations.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};

pub const TARGET_RATE: u32 = 16_000;

/// Keeps the microphone stream alive until dropped.
pub struct Capture {
    _stream: Stream,
}

/// Opens the default input device and calls `on_chunk` with resampled 16 kHz
/// mono chunks while the stream is alive.
pub fn start_capture<F>(on_chunk: F) -> Result<Capture, String>
where
    F: FnMut(Vec<f32>) + Send + 'static,
{
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| "microphone not found".to_string())?;
    let supported = device
        .default_input_config()
        .map_err(|e| format!("reading microphone settings failed: {e}"))?;
    let format = supported.sample_format();
    let config = supported.config();
    let rate = config.sample_rate;
    let channels = config.channels as usize;

    let stream = match format {
        SampleFormat::F32 => {
            build_stream::<f32, F>(&device, &config, rate, channels, on_chunk, |s| s)?
        }
        SampleFormat::I16 => {
            build_stream::<i16, F>(&device, &config, rate, channels, on_chunk, |s| {
                f32::from(s) / 32_768.0
            })?
        }
        SampleFormat::U16 => {
            build_stream::<u16, F>(&device, &config, rate, channels, on_chunk, |s| {
                (f32::from(s) - 32_768.0) / 32_768.0
            })?
        }
        other => return Err(format!("unsupported microphone sample format: {other:?}")),
    };
    stream
        .play()
        .map_err(|e| format!("starting the microphone failed: {e}"))?;
    Ok(Capture { _stream: stream })
}

fn build_stream<T, F>(
    device: &cpal::Device,
    config: &StreamConfig,
    rate: u32,
    channels: usize,
    mut on_chunk: F,
    convert: fn(T) -> f32,
) -> Result<Stream, String>
where
    T: cpal::SizedSample + Copy + Send + 'static,
    F: FnMut(Vec<f32>) + Send + 'static,
{
    let mut resampler = Resampler::new(rate, channels);
    device
        .build_input_stream::<T, _, _>(
            config,
            move |data: &[T], _: &_| {
                let converted: Vec<f32> = data.iter().map(|s| convert(*s)).collect();
                let out = resampler.push(&converted);
                if !out.is_empty() {
                    on_chunk(out);
                }
            },
            |e| eprintln!("audio stream error: {e}"),
            None,
        )
        .map_err(|e| format!("opening the microphone failed: {e}"))
}

/// Streaming downmixer and resampler to 16 kHz mono.
///
/// Downsampling uses a short box filter (one output period wide) followed by
/// linear interpolation, which is enough anti-aliasing for 16 kHz speech. The
/// fractional output position lives in `pos` and is preserved across pushes and
/// buffer trims, so chunk boundaries never introduce a phase jump.
pub struct Resampler {
    channels: usize,
    ratio: f64,
    window: usize,
    pending: Vec<f32>,
    raw: Vec<f32>,
    smooth: Vec<f32>,
    pos: f64,
}

impl Resampler {
    pub fn new(in_rate: u32, channels: usize) -> Self {
        let rate = if in_rate == 0 { TARGET_RATE } else { in_rate };
        let ratio = f64::from(rate) / f64::from(TARGET_RATE);
        let window = if ratio > 1.0 {
            ratio.ceil() as usize
        } else {
            1
        };
        Self {
            channels: channels.max(1),
            ratio,
            window,
            pending: Vec::new(),
            raw: Vec::new(),
            smooth: Vec::new(),
            pos: 0.0,
        }
    }

    /// Consumes interleaved samples and returns the next 16 kHz mono samples.
    pub fn push(&mut self, interleaved: &[f32]) -> Vec<f32> {
        self.pending.extend_from_slice(interleaved);
        let ch = self.channels;
        let frames = self.pending.len() / ch;
        if frames == 0 {
            return Vec::new();
        }
        self.raw.reserve(frames);
        for frame in self.pending.chunks_exact(ch).take(frames) {
            let mono = if ch == 1 {
                frame[0]
            } else {
                frame.iter().sum::<f32>() / ch as f32
            };
            self.raw.push(mono);
        }
        self.pending.drain(..frames * ch);

        while self.raw.len() >= self.smooth.len() + self.window {
            let i = self.smooth.len();
            let sum: f32 = self.raw[i..i + self.window].iter().sum();
            self.smooth.push(sum / self.window as f32);
        }

        let mut out = Vec::new();
        loop {
            let i = self.pos.floor() as usize;
            if i + 1 >= self.smooth.len() {
                break;
            }
            let frac = (self.pos - i as f64) as f32;
            out.push(self.smooth[i] * (1.0 - frac) + self.smooth[i + 1] * frac);
            self.pos += self.ratio;
        }

        self.trim();
        out
    }

    fn trim(&mut self) {
        let consumed = (self.pos.floor() as usize).saturating_sub(self.window);
        if consumed > 4096 {
            self.raw.drain(..consumed);
            self.smooth.drain(..consumed);
            self.pos -= consumed as f64;
        }
    }
}

/// Resamples a whole mono buffer (used by the offline WAV test command).
pub fn resample_mono(input: &[f32], in_rate: u32) -> Vec<f32> {
    let mut resampler = Resampler::new(in_rate, 1);
    resampler.push(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, seconds: f32, hz: f32) -> Vec<f32> {
        let count = (rate as f32 * seconds) as usize;
        (0..count)
            .map(|i| (i as f32 * 2.0 * std::f32::consts::PI * hz / rate as f32).sin())
            .collect()
    }

    fn resample_chunked(input: &[f32], rate: u32, chunks: &[usize]) -> Vec<f32> {
        let mut resampler = Resampler::new(rate, 1);
        let mut out = Vec::new();
        let mut offset = 0;
        let mut chunk_index = 0;
        while offset < input.len() {
            let size = chunks[chunk_index % chunks.len()].min(input.len() - offset);
            out.extend(resampler.push(&input[offset..offset + size]));
            offset += size;
            chunk_index += 1;
        }
        out
    }

    #[test]
    fn passthrough_keeps_sample_count() {
        let input: Vec<f32> = (0..1000).map(|i| i as f32 / 1000.0).collect();
        let out = resample_mono(&input, TARGET_RATE);
        assert_eq!(out.len(), 999);
        assert!((out[10] - input[10]).abs() < 1e-6);
    }

    #[test]
    fn downsample_48k_to_16k_roughly_thirds() {
        let input = sine(48_000, 1.0, 440.0);
        let out = resample_mono(&input, 48_000);
        assert!(
            (out.len() as i32 - 16_000).abs() < 8,
            "got {} samples",
            out.len()
        );
        let peak = out.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.5, "peak too low: {peak}");
    }

    #[test]
    fn stereo_is_averaged() {
        let mut resampler = Resampler::new(TARGET_RATE, 2);
        let out = resampler.push(&[1.0, -1.0, 0.5, 0.5, 0.25, 0.25, 0.75, 0.75]);
        assert_eq!(out.len(), 3);
        for (got, want) in out.iter().zip([0.0_f32, 0.5, 0.25]) {
            assert!((got - want).abs() < 1e-6, "got {got}, want {want}");
        }
    }

    #[test]
    fn irregular_chunks_keep_phase_across_rates() {
        const CHUNKS: [usize; 6] = [137, 511, 1024, 37, 2048, 700];
        for rate in [44_100u32, 48_000, 96_000] {
            let input = sine(rate, 1.0, 440.0);
            let mut whole_resampler = Resampler::new(rate, 1);
            let whole = whole_resampler.push(&input);
            let chunked = resample_chunked(&input, rate, &CHUNKS);

            assert!(
                (whole.len() as i32 - 16_000).abs() <= 8,
                "rate {rate}: got {} samples",
                whole.len()
            );
            assert_eq!(whole.len(), chunked.len(), "rate {rate}: length changed");
            for (index, (a, b)) in whole.iter().zip(chunked.iter()).enumerate() {
                assert!(a.is_finite(), "rate {rate}: non-finite at {index}");
                assert!(
                    a.abs() <= 1.0 + 1e-5,
                    "rate {rate}: clipped at {index}: {a}"
                );
                assert!(
                    (a - b).abs() <= 1e-6,
                    "rate {rate}: chunk boundary discontinuity at {index}: {a} vs {b}"
                );
            }

            // A 440 Hz tone at 16 kHz moves at most ~0.18 per sample; a phase
            // jump at a chunk boundary would show up as a much larger step.
            let max_step = chunked
                .windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0_f32, f32::max);
            assert!(max_step < 0.30, "rate {rate}: max step {max_step}");

            let rms = (chunked.iter().map(|v| v * v).sum::<f32>() / chunked.len() as f32).sqrt();
            assert!(
                (rms - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.05,
                "rate {rate}: rms {rms}"
            );
            let peak = chunked.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
            assert!(
                (0.8..=1.0 + 1e-5).contains(&peak),
                "rate {rate}: peak {peak}"
            );
        }
    }

    #[test]
    fn long_input_trims_buffers_without_phase_jump() {
        // > 2 seconds exercises the internal trim path (> 4096 consumed samples).
        let rate = 44_100u32;
        let input = sine(rate, 3.0, 440.0);
        let mut whole_resampler = Resampler::new(rate, 1);
        let whole = whole_resampler.push(&input);
        let chunked = resample_chunked(&input, rate, &[441, 2205, 147, 999]);
        assert_eq!(whole.len(), chunked.len());
        let worst = whole
            .iter()
            .zip(chunked.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(worst <= 1e-6, "trim changed output by {worst}");
    }
}
