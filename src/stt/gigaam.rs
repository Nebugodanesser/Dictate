//! GigaAM v4 CTC (int8 ONNX) engine.
//!
//! Input: 16 kHz mono f32 PCM.
//! Output: text with punctuation and capitalization (e2e head).
//!
//! Feature extraction follows `onnx-asr` (`preprocessors/gigaam.py`):
//! n_fft = 320, hop = 160, 64 mel bins, Hann periodic window, HTK mel scale,
//! `ln(clamp(power, 1e-9, 1e9))`.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result};
use ndarray::{Array1, Array3};
use ort::session::Session;
use ort::value::TensorRef;
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

pub const SAMPLE_RATE: usize = 16_000;
const N_FFT: usize = 320; // 16000 / 50
const HOP: usize = 160; // 16000 / 100
const N_MELS: usize = 64;
const F_MAX: f64 = 8_000.0;
const BLANK_IDX: usize = 145;
const VOCAB_SIZE: usize = 146;
const LOG_CLAMP_MIN: f32 = 1e-9;
const LOG_CLAMP_MAX: f32 = 1e9;

#[derive(Debug, Clone, Copy, Default, serde::Serialize)]
pub struct SttStats {
    pub audio_seconds: f64,
    pub frames: usize,
    pub encoder_steps: usize,
    pub features_ms: f64,
    pub inference_ms: f64,
}

impl SttStats {
    /// Real-time factor of the inference itself (lower is better).
    pub fn rtf(&self) -> f64 {
        if self.audio_seconds > 0.0 {
            self.inference_ms / 1000.0 / self.audio_seconds
        } else {
            0.0
        }
    }
}

pub struct GigaamV4 {
    session: Session,
    vocab: Vec<String>,
    mel_bank: Vec<f32>,
    window: Vec<f32>,
    fft: Arc<dyn Fft<f32>>,
}

impl GigaamV4 {
    pub fn load(model: &Path, vocab_path: &Path) -> Result<Self> {
        let vocab = load_vocab(vocab_path)?;
        anyhow::ensure!(
            vocab.len() == VOCAB_SIZE,
            "неожиданный размер словаря: {} (ожидался {VOCAB_SIZE})",
            vocab.len()
        );

        let env = ort::init()
            .build()
            .map_err(|e| anyhow::anyhow!("ort init: {e}"))?;
        let mut builder = Session::builder(&env)
            .map_err(|e| anyhow::anyhow!("ort builder: {e}"))?
            .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level3)
            .map_err(|e| anyhow::anyhow!("ort optimization level: {e}"))?;
        let session = builder
            .commit_from_file(model)
            .map_err(|e| anyhow::anyhow!("ort load {}: {e}", model.display()))?;

        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(N_FFT);

        Ok(Self {
            session,
            vocab,
            mel_bank: mel_bank(),
            window: hann_window(),
            fft,
        })
    }

    pub fn name(&self) -> &'static str {
        "gigaam-v4-ctc-int8"
    }

    /// Transcribe 16 kHz mono f32 PCM.
    pub fn transcribe_with_stats(&mut self, pcm: &[f32]) -> Result<(String, SttStats)> {
        let audio_seconds = pcm.len() as f64 / SAMPLE_RATE as f64;
        if pcm.len() < N_FFT {
            return Ok((
                String::new(),
                SttStats {
                    audio_seconds,
                    ..Default::default()
                },
            ));
        }

        let t_feat = Instant::now();
        let features = self.log_mel(pcm);
        let features_ms = t_feat.elapsed().as_secs_f64() * 1000.0;
        let frames = features.len() / N_MELS;

        let feats = Array3::from_shape_vec((1, N_MELS, frames), features)
            .context("не удалось собрать тензор признаков")?;
        let lens = Array1::from_vec(vec![frames as i64]);

        let t_inf = Instant::now();
        let outputs = self
            .session
            .run(ort::inputs![
                "features" => TensorRef::from_array_view(feats.view())
                    .map_err(|e| anyhow::anyhow!("tensor features: {e}"))?,
                "feature_lengths" => TensorRef::from_array_view(lens.view())
                    .map_err(|e| anyhow::anyhow!("tensor lengths: {e}"))?,
            ])
            .map_err(|e| anyhow::anyhow!("ort run: {e}"))?;
        let inference_ms = t_inf.elapsed().as_secs_f64() * 1000.0;

        let log_probs = outputs["e2e_log_probs"]
            .try_extract_array::<f32>()
            .context("нет выхода e2e_log_probs")?;
        let enc_lens = outputs["encoded_lengths"]
            .try_extract_array::<i64>()
            .context("нет выхода encoded_lengths")?;

        let vocab_size = *log_probs.shape().last().unwrap_or(&0);
        anyhow::ensure!(
            vocab_size == self.vocab.len(),
            "размер выхода {vocab_size} не совпадает со словарём {}",
            self.vocab.len()
        );

        let steps = (*enc_lens.iter().next().unwrap_or(&0) as usize).min(log_probs.shape()[1]);
        let data = log_probs
            .as_slice()
            .context("log_probs не непрерывны в памяти")?;
        let text = decode_ctc(data, steps, vocab_size, &self.vocab, BLANK_IDX);
        let text = text.trim_start_matches(' ').to_string();

        Ok((
            text,
            SttStats {
                audio_seconds,
                frames,
                encoder_steps: steps,
                features_ms,
                inference_ms,
            },
        ))
    }

    fn log_mel(&self, wav: &[f32]) -> Vec<f32> {
        let frames = (wav.len() - N_FFT) / HOP + 1;
        let mut buf = vec![Complex::new(0.0f32, 0.0); N_FFT];
        let mut power = vec![0f32; N_FFT / 2 + 1];
        let mut out = vec![0f32; N_MELS * frames];

        for t in 0..frames {
            let start = t * HOP;
            for i in 0..N_FFT {
                buf[i] = Complex::new(wav[start + i] * self.window[i], 0.0);
            }
            self.fft.process(&mut buf);
            for i in 0..power.len() {
                power[i] = buf[i].re * buf[i].re + buf[i].im * buf[i].im;
            }
            for m in 0..N_MELS {
                let mut acc = 0f32;
                for i in 0..power.len() {
                    acc += power[i] * self.mel_bank[i * N_MELS + m];
                }
                out[m * frames + t] = acc.clamp(LOG_CLAMP_MIN, LOG_CLAMP_MAX).ln();
            }
        }
        out
    }
}

impl super::SttEngine for GigaamV4 {
    fn transcribe(&mut self, pcm: &[f32]) -> Result<String> {
        Ok(self.transcribe_with_stats(pcm)?.0)
    }

    fn name(&self) -> &'static str {
        GigaamV4::name(self)
    }
}

fn hann_window() -> Vec<f32> {
    (0..N_FFT)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / N_FFT as f32).cos())
        .collect()
}

fn hz_to_mel(f: f64) -> f64 {
    2595.0 * (1.0 + f / 700.0).log10()
}

fn mel_to_hz(m: f64) -> f64 {
    700.0 * (10f64.powf(m / 2595.0) - 1.0)
}

fn linspace(a: f64, b: f64, n: usize) -> Vec<f64> {
    if n <= 1 {
        return vec![a];
    }
    (0..n)
        .map(|i| a + (b - a) * i as f64 / (n - 1) as f64)
        .collect()
}

/// Same bank as torchaudio `melscale_fbanks(..., mel_scale="htk", norm=None)`.
fn mel_bank() -> Vec<f32> {
    let n_freqs = N_FFT / 2 + 1; // 161
    let all_freqs = linspace(0.0, SAMPLE_RATE as f64 / 2.0, n_freqs);
    let m_pts: Vec<f64> = linspace(hz_to_mel(0.0), hz_to_mel(F_MAX), N_MELS + 2)
        .into_iter()
        .map(mel_to_hz)
        .collect();

    let mut fb = vec![0f32; n_freqs * N_MELS];
    for (i, &f) in all_freqs.iter().enumerate() {
        for j in 0..N_MELS {
            let up = (f - m_pts[j]) / (m_pts[j + 1] - m_pts[j]);
            let down = (m_pts[j + 2] - f) / (m_pts[j + 2] - m_pts[j + 1]);
            fb[i * N_MELS + j] = up.min(down).max(0.0) as f32;
        }
    }
    fb
}

/// Parse `token id` lines. `▁` is replaced with a space.
fn parse_vocab(content: &str) -> Result<Vec<String>> {
    let mut pairs: Vec<(usize, String)> = Vec::new();
    for line in content.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let (token, id) = line
            .rsplit_once(' ')
            .context("некорректная строка словаря")?;
        pairs.push((
            id.parse().context("некорректный id в словаре")?,
            token.replace('\u{2581}', " "),
        ));
    }
    pairs.sort_by_key(|(id, _)| *id);
    Ok(pairs.into_iter().map(|(_, t)| t).collect())
}

pub fn load_vocab(path: &Path) -> Result<Vec<String>> {
    let content = std::fs::read_to_string(path)
        .with_context(|| format!("не удалось прочитать словарь {}", path.display()))?;
    parse_vocab(&content)
}

/// Greedy CTC decoding: argmax, collapse repeats, skip blank.
fn decode_ctc(
    data: &[f32],
    steps: usize,
    vocab_size: usize,
    vocab: &[String],
    blank: usize,
) -> String {
    let mut tokens: Vec<usize> = Vec::new();
    let mut prev = blank;
    for t in 0..steps {
        let row = &data[t * vocab_size..(t + 1) * vocab_size];
        let mut best = 0usize;
        for (i, &v) in row.iter().enumerate() {
            if v > row[best] {
                best = i;
            }
        }
        if best != prev && best != blank {
            tokens.push(best);
        }
        prev = best;
    }
    tokens
        .iter()
        .map(|&i| vocab.get(i).map(String::as_str).unwrap_or(""))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vocab_and_replaces_sentencepiece_space() {
        let vocab = parse_vocab("\u{2581}привет 0\n<blk> 1\nмир 2\n").unwrap();
        assert_eq!(vocab, vec![" привет", "<blk>", "мир"]);
    }

    #[test]
    fn ctc_collapses_repeats_and_skips_blank() {
        // steps: 0,0,2(blank),1,1,0 -> tokens: 0,1,0
        let vocab = vec![" а".to_string(), "б".to_string(), "<blk>".to_string()];
        let mut data = Vec::new();
        for best in [0usize, 0, 2, 1, 1, 0] {
            for i in 0..3 {
                data.push(if i == best { 1.0 } else { 0.0 });
            }
        }
        let text = decode_ctc(&data, 6, 3, &vocab, 2);
        assert_eq!(text, " аб а");
    }

    #[test]
    fn mel_bank_has_expected_shape() {
        assert_eq!(mel_bank().len(), (N_FFT / 2 + 1) * N_MELS);
    }

    #[test]
    fn hann_window_is_periodic_and_finite() {
        let w = hann_window();
        assert_eq!(w.len(), N_FFT);
        assert!((w[0] - 0.0).abs() < 1e-6);
        assert!((w[N_FFT / 2] - 1.0).abs() < 1e-6);
        assert!(w.iter().all(|v| v.is_finite()));
    }
}
