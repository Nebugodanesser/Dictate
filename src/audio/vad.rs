//! Energy-based voice activity detection.
//!
//! GigaAM hallucinates words on silence and steady noise (see the design note
//! in `Dictate-TZ.md`), so the model must only see the part of the recording
//! that actually contains speech. The energy gate is deliberately simple: it
//! has no model of its own, runs in milliseconds, and is predictable on weak
//! laptop microphones.

use super::TARGET_SAMPLE_RATE;

const FRAME_SAMPLES: usize = 320; // 20 ms at 16 kHz
const PRE_ROLL_FRAMES: usize = 10; // 200 ms
const HANGOVER_FRAMES: usize = 15; // 300 ms
const MIN_SPEECH_FRAMES: usize = 12; // 240 ms
const ABSOLUTE_FLOOR: f32 = 0.0035;
const MAX_THRESHOLD: f32 = 0.03;

/// Trim leading and trailing silence, returning an empty vector when no
/// speech was found.
pub fn trim_silence(samples: &[f32]) -> Vec<f32> {
    let frames = samples.len() / FRAME_SAMPLES;
    if frames < 3 {
        return Vec::new();
    }

    let levels: Vec<f32> = samples.chunks_exact(FRAME_SAMPLES).map(frame_rms).collect();

    let mut sorted = levels.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let noise = sorted[sorted.len() / 10];
    let threshold = (noise * 2.5).clamp(ABSOLUTE_FLOOR, MAX_THRESHOLD);

    let active: Vec<bool> = levels.iter().map(|level| *level > threshold).collect();
    let speech_frames = active.iter().filter(|active| **active).count();
    if speech_frames < MIN_SPEECH_FRAMES {
        return Vec::new();
    }

    let Some(first) = active.iter().position(|active| *active) else {
        return Vec::new();
    };
    let Some(last) = active.iter().rposition(|active| *active) else {
        return Vec::new();
    };

    let start = first.saturating_sub(PRE_ROLL_FRAMES);
    let end = (last + 1 + HANGOVER_FRAMES).min(frames);
    samples[start * FRAME_SAMPLES..end * FRAME_SAMPLES].to_vec()
}

/// Duration of the part of `trimmed` that the VAD considers speech, in
/// seconds. Used only for logging and diagnostics.
#[allow(dead_code)]
pub fn speech_seconds(trimmed: &[f32]) -> f64 {
    trimmed.len() as f64 / TARGET_SAMPLE_RATE as f64
}

fn frame_rms(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let sum: f32 = frame.iter().map(|sample| sample * sample).sum();
    (sum / frame.len() as f32).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn silence(seconds: f32) -> Vec<f32> {
        vec![0.0; (TARGET_SAMPLE_RATE as f32 * seconds) as usize]
    }

    fn tone(seconds: f32, amplitude: f32) -> Vec<f32> {
        let len = (TARGET_SAMPLE_RATE as f32 * seconds) as usize;
        (0..len)
            .map(|index| {
                let t = index as f32 / TARGET_SAMPLE_RATE as f32;
                amplitude * (2.0 * std::f32::consts::PI * 280.0 * t).sin()
            })
            .collect()
    }

    #[test]
    fn silence_is_rejected() {
        assert!(trim_silence(&silence(3.0)).is_empty());
    }

    #[test]
    fn quiet_noise_is_rejected() {
        let mut samples = silence(2.0);
        for (index, sample) in samples.iter_mut().enumerate() {
            *sample = if index % 2 == 0 { 0.001 } else { -0.001 };
        }
        assert!(trim_silence(&samples).is_empty());
    }

    #[test]
    fn trims_leading_and_trailing_silence() {
        let mut samples = silence(1.0);
        samples.extend(tone(1.0, 0.3));
        samples.extend(silence(1.0));

        let trimmed = trim_silence(&samples);
        let seconds = trimmed.len() as f32 / TARGET_SAMPLE_RATE as f32;

        // Speech plus the 200 ms pre-roll and 300 ms hangover.
        assert!(seconds > 1.2, "{seconds}");
        assert!(seconds < 1.7, "{seconds}");
    }

    #[test]
    fn very_short_blip_is_rejected() {
        let mut samples = silence(0.5);
        samples.extend(tone(0.1, 0.3));
        samples.extend(silence(0.5));
        assert!(trim_silence(&samples).is_empty());
    }
}
