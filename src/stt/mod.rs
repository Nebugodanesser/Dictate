//! Speech-to-text engines.

mod gigaam;

use anyhow::Result;

pub use gigaam::{GigaamV4, SAMPLE_RATE, SttStats};

/// Common interface for local STT backends.
pub trait SttEngine {
    fn transcribe(&mut self, pcm: &[f32]) -> Result<String>;
    fn name(&self) -> &'static str;
}
