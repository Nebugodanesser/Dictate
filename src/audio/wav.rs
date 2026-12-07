//! WAV decoding + conversion to 16 kHz mono f32.

use std::io::{Read, Seek};
use std::path::Path;

use anyhow::{Context, Result};

use super::TARGET_SAMPLE_RATE;

/// Decoded audio, already converted to 16 kHz mono f32.
#[derive(Debug, Clone)]
pub struct DecodedAudio {
    /// 16 kHz mono samples in roughly [-1.0, 1.0].
    pub samples: Vec<f32>,
    /// Sample rate of the original file.
    pub source_rate: u32,
    /// Channel count of the original file.
    pub source_channels: u16,
    /// Duration in seconds of the original audio.
    pub duration_seconds: f64,
}

impl DecodedAudio {
    pub fn seconds(&self) -> f64 {
        self.samples.len() as f64 / TARGET_SAMPLE_RATE as f64
    }
}

pub fn decode_path(path: &Path) -> Result<DecodedAudio> {
    let file = std::fs::File::open(path)
        .with_context(|| format!("не удалось открыть {}", path.display()))?;
    decode_reader(file).with_context(|| format!("не удалось разобрать WAV {}", path.display()))
}

pub fn decode_reader<R: Read + Seek>(reader: R) -> Result<DecodedAudio> {
    let mut reader = hound::WavReader::new(reader).context("hound: не удалось прочитать WAV")?;
    let spec = reader.spec();

    anyhow::ensure!(spec.channels > 0, "в WAV указано 0 каналов");

    let channels = spec.channels as usize;
    let source_rate = spec.sample_rate;
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .collect::<std::result::Result<Vec<_>, _>>()
            .context("не удалось прочитать float-сэмплы")?,
        hound::SampleFormat::Int => {
            let bits = spec.bits_per_sample;
            anyhow::ensure!(
                (1..=32).contains(&bits),
                "неподдерживаемая битность: {bits}"
            );
            let scale = 1.0f32 / (1u64 << (bits - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 * scale))
                .collect::<std::result::Result<Vec<_>, _>>()
                .context("не удалось прочитать целочисленные сэмплы")?
        }
    };

    anyhow::ensure!(!raw.is_empty(), "WAV не содержит сэмплов");

    let mono = to_mono(&raw, channels);
    let duration_seconds = mono.len() as f64 / source_rate as f64;
    let samples = resample_to_16k(&mono, source_rate);

    Ok(DecodedAudio {
        samples,
        source_rate,
        source_channels: spec.channels,
        duration_seconds,
    })
}

fn to_mono(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels == 1 {
        return interleaved.to_vec();
    }
    interleaved
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect()
}

/// Downsample or upsample to 16 kHz.
///
/// For downsampling a windowed-sinc low-pass is applied first to avoid
/// aliasing, then samples are linearly interpolated. For upsampling only
/// linear interpolation is used. This is intentionally small and dependency
/// free; replace with `rubato` if higher quality is needed later.
fn resample_to_16k(input: &[f32], source_rate: u32) -> Vec<f32> {
    if source_rate == TARGET_SAMPLE_RATE {
        return input.to_vec();
    }
    assert!(source_rate > 0, "sample rate must be > 0");

    let filtered;
    let src: &[f32] = if source_rate > TARGET_SAMPLE_RATE {
        filtered = lowpass(input, source_rate as f64, 7_200.0);
        &filtered
    } else {
        input
    };

    let ratio = TARGET_SAMPLE_RATE as f64 / source_rate as f64;
    let out_len = (input.len() as f64 * ratio).round() as usize;
    let mut out = Vec::with_capacity(out_len);

    for i in 0..out_len {
        let pos = i as f64 / ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        let a = src.get(idx).copied().unwrap_or(0.0);
        let b = src.get(idx + 1).copied().unwrap_or(a);
        out.push(a + (b - a) * frac);
    }

    out
}

/// Windowed-sinc low-pass FIR (Hamming window).
fn lowpass(input: &[f32], rate: f64, cutoff_hz: f64) -> Vec<f32> {
    const TAPS: usize = 63;
    let mid = TAPS / 2;
    let fc = (cutoff_hz / rate).clamp(0.01, 0.49);
    let mut kernel = vec![0f32; TAPS];
    let mut sum = 0f64;

    for (i, k) in kernel.iter_mut().enumerate() {
        let n = i as f64 - mid as f64;
        let sinc = if n.abs() < f64::EPSILON {
            2.0 * fc
        } else {
            (2.0 * std::f64::consts::PI * fc * n).sin() / (std::f64::consts::PI * n)
        };
        let window =
            0.54 - 0.46 * (2.0 * std::f64::consts::PI * i as f64 / (TAPS - 1) as f64).cos();
        *k = (sinc * window) as f32;
        sum += *k as f64;
    }

    if sum.abs() > f64::EPSILON {
        for k in &mut kernel {
            *k = (*k as f64 / sum) as f32;
        }
    }

    let last = input.len().saturating_sub(1);
    let mut out = vec![0f32; input.len()];
    for (n, o) in out.iter_mut().enumerate() {
        let mut acc = 0f32;
        for (k, &coeff) in kernel.iter().enumerate() {
            let idx = n as isize + k as isize - mid as isize;
            let idx = idx.clamp(0, last as isize) as usize;
            acc += input[idx] * coeff;
        }
        *o = acc;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_wav(samples: &[i16], rate: u32, channels: u16) -> Vec<u8> {
        let spec = hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut writer = hound::WavWriter::new(&mut buf, spec).unwrap();
            for s in samples {
                writer.write_sample(*s).unwrap();
            }
            writer.finalize().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn stereo_is_averaged_to_mono() {
        let pcm = [100i16, 300, -100, 100];
        let bytes = write_wav(&pcm, 16_000, 2);
        let audio = decode_reader(std::io::Cursor::new(bytes)).unwrap();
        assert_eq!(audio.samples.len(), 2);
        assert!((audio.samples[0] - 200.0 / 32768.0).abs() < 1e-6);
        assert!((audio.samples[1] - 0.0).abs() < 1e-6);
    }

    #[test]
    fn resamples_48k_to_16k_length() {
        let input = vec![0.0f32; 48_000];
        let out = resample_to_16k(&input, 48_000);
        assert_eq!(out.len(), 16_000);
    }

    #[test]
    fn leaves_16k_untouched() {
        let input: Vec<f32> = (0..100).map(|i| i as f32 / 100.0).collect();
        assert_eq!(resample_to_16k(&input, 16_000), input);
    }
}
