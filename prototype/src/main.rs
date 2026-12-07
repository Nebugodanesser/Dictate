use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use ndarray::{Array1, Array3};
use ort::session::Session;
use ort::value::TensorRef;
use rustfft::FftPlanner;

const SAMPLE_RATE: usize = 16_000;
const N_FFT: usize = 320; // 16000 / 50
const HOP: usize = 160; // 16000 / 100
const N_MELS: usize = 64;
const F_MAX: f64 = 8_000.0;
const BLANK_IDX: usize = 145;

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

/// Same bank as torchaudio melscale_fbanks(..., mel_scale="htk", norm=None)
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

/// Log-mel features, shape [64, T] (row-major, row = mel bin).
fn log_mel(wav: &[f32]) -> Result<Vec<f32>> {
    anyhow::ensure!(wav.len() >= N_FFT, "audio too short");
    let frames = (wav.len() - N_FFT) / HOP + 1;
    let fb = mel_bank();

    let window: Vec<f32> = (0..N_FFT)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / N_FFT as f32).cos())
        .collect();

    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(N_FFT);
    let mut buf = vec![rustfft::num_complex::Complex::new(0.0f32, 0.0f32); N_FFT];
    let mut power = vec![0f32; N_FFT / 2 + 1];
    let mut out = vec![0f32; N_MELS * frames];

    for t in 0..frames {
        let start = t * HOP;
        for i in 0..N_FFT {
            buf[i] = rustfft::num_complex::Complex::new(wav[start + i] * window[i], 0.0);
        }
        fft.process(&mut buf);
        for i in 0..power.len() {
            power[i] = buf[i].re * buf[i].re + buf[i].im * buf[i].im;
        }
        for m in 0..N_MELS {
            let mut acc = 0f32;
            for i in 0..power.len() {
                acc += power[i] * fb[i * N_MELS + m];
            }
            out[m * frames + t] = acc.clamp(1e-9, 1e9).ln();
        }
    }
    Ok(out)
}

fn read_wav(path: &str) -> Result<Vec<f32>> {
    let mut reader = hound::WavReader::open(path).with_context(|| format!("open {path}"))?;
    let spec = reader.spec();
    anyhow::ensure!(spec.sample_rate as usize == SAMPLE_RATE, "expected 16 kHz");
    anyhow::ensure!(spec.channels == 1, "expected mono");
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Int => reader
            .samples::<i16>()
            .map(|s| s.map(|v| v as f32 / 32768.0))
            .collect::<std::result::Result<_, _>>()?,
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<std::result::Result<_, _>>()?,
    };
    Ok(samples)
}

fn load_vocab(path: &str) -> Result<Vec<String>> {
    let mut pairs: Vec<(usize, String)> = Vec::new();
    for line in std::fs::read_to_string(path)?.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let (token, id) = line.rsplit_once(' ').context("bad vocab line")?;
        pairs.push((id.parse()?, token.replace('\u{2581}', " ")));
    }
    pairs.sort_by_key(|(id, _)| *id);
    Ok(pairs.into_iter().map(|(_, t)| t).collect())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let model = args.get(1).map(String::as_str).unwrap_or(
        "/tmp/opencode/models/gigaam-v4/v4_ctc.int8.onnx",
    );
    let vocab_path = args.get(2).map(String::as_str).unwrap_or(
        "/tmp/opencode/models/gigaam-v4/v4_ctc_e2e_vocab.txt",
    );
    let wav_path = args.get(3).map(String::as_str).unwrap_or(
        "/tmp/opencode/models/gigaam-v4/example.wav",
    );

    let vocab = load_vocab(vocab_path)?;
    println!("vocab: {} tokens", vocab.len());

    let t0 = Instant::now();
    let wav = read_wav(wav_path)?;
    let audio_secs = wav.len() as f64 / SAMPLE_RATE as f64;

    let t_pre = Instant::now();
    let features = log_mel(&wav)?;
    let frames = features.len() / N_MELS;
    let pre_ms = t_pre.elapsed().as_secs_f64() * 1000.0;

    let feats = Array3::from_shape_vec((1, N_MELS, frames), features)?;
    let lens = Array1::from_vec(vec![frames as i64]);

    let t_load = Instant::now();
    let env = ort::init()
        .build()
        .map_err(|e| anyhow::anyhow!("ort env: {e}"))?;
    let mut builder = Session::builder(&env)
        .map_err(|e| anyhow::anyhow!("ort builder: {e}"))?
        .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level3)
        .map_err(|e| anyhow::anyhow!("ort opt level: {e}"))?;
    let mut session = builder
        .commit_from_file(Path::new(model))
        .map_err(|e| anyhow::anyhow!("ort load: {e}"))?;
    let load_ms = t_load.elapsed().as_secs_f64() * 1000.0;

    let t_inf = Instant::now();
    let outputs = session
        .run(ort::inputs![
            "features" => TensorRef::from_array_view(feats.view()).map_err(|e| anyhow::anyhow!("tensor feats: {e}"))?,
            "feature_lengths" => TensorRef::from_array_view(lens.view()).map_err(|e| anyhow::anyhow!("tensor lens: {e}"))?,
        ])
        .map_err(|e| anyhow::anyhow!("ort run: {e}"))?;
    let inf_ms = t_inf.elapsed().as_secs_f64() * 1000.0;

    let log_probs = outputs["e2e_log_probs"].try_extract_array::<f32>()?;
    let enc_lens = outputs["encoded_lengths"].try_extract_array::<i64>()?;
    let shape = log_probs.shape().to_vec();
    let vocab_size = *shape.last().unwrap();
    let steps = (*enc_lens.iter().next().unwrap_or(&0) as usize)
        .min(log_probs.shape()[1]);
    anyhow::ensure!(vocab_size == vocab.len(), "vocab/model mismatch: {vocab_size} vs {}", vocab.len());

    let data = log_probs.as_slice().context("non-contiguous log_probs")?;
    let mut tokens: Vec<usize> = Vec::new();
    let mut prev = BLANK_IDX;
    for t in 0..steps {
        let row = &data[t * vocab_size..(t + 1) * vocab_size];
        let mut best = 0usize;
        for (i, &v) in row.iter().enumerate() {
            if v > row[best] {
                best = i;
            }
        }
        if best != prev && best != BLANK_IDX {
            tokens.push(best);
        }
        prev = best;
    }
    let text: String = tokens.iter().map(|&i| vocab[i].as_str()).collect();
    let text = text.trim_start_matches(' ');

    println!("\n=== RESULT ===");
    println!("{text}");
    println!("\n=== TIMING ===");
    println!("audio:        {audio_secs:.2} s");
    println!("features:     {pre_ms:.0} ms ({frames} frames)");
    println!("model load:   {load_ms:.0} ms");
    println!("inference:    {inf_ms:.0} ms ({} encoder steps)", steps);
    println!("total:        {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
    println!("RTF (infer):  {:.3}", (inf_ms / 1000.0) / audio_secs);
    Ok(())
}
