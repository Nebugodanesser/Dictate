//! Audio loading and conversion to the format expected by GigaAM:
//! 16 kHz, mono, f32.

pub mod capture;
pub mod vad;
pub mod wav;

pub const TARGET_SAMPLE_RATE: u32 = 16_000;
pub const TARGET_CHANNELS: u16 = 1;
