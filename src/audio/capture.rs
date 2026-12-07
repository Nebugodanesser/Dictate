//! Microphone capture through PulseAudio/PipeWire.
//!
//! `parec` is part of `pulseaudio-utils`, which is also used by PipeWire's
//! PulseAudio compatibility layer. Asking it for float32 at 16 kHz mono keeps
//! the pipeline dependency-free: no resampling or format conversion is needed
//! after the capture starts.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use anyhow::{Context, Result};

use super::TARGET_SAMPLE_RATE;

/// A running microphone capture.
pub struct Capture {
    child: Option<Child>,
    samples: Arc<Mutex<Vec<f32>>>,
    reader: Option<JoinHandle<()>>,
    started: Instant,
}

impl Capture {
    /// Start capturing. `device` is a PulseAudio source name; `None` means the
    /// default source, which is also what PipeWire exposes.
    pub fn start(device: Option<&str>) -> Result<Self> {
        let mut command = Command::new("parec");
        command
            .arg("--raw")
            .arg("--format=float32le")
            .arg(format!("--rate={TARGET_SAMPLE_RATE}"))
            .arg("--channels=1")
            .arg("--latency-msec=50");
        match device {
            Some(device) if !device.is_empty() => {
                command.arg(format!("--device={device}"));
            }
            _ => {
                command.arg("--device=@DEFAULT_SOURCE@");
            }
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = command
            .spawn()
            .context("could not start parec (install pulseaudio-utils)")?;
        let mut stdout = child
            .stdout
            .take()
            .context("parec did not provide an output stream")?;

        let samples = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&samples);
        let reader = std::thread::spawn(move || {
            let mut carry = [0u8; 4];
            let mut carried = 0usize;
            let mut buffer = [0u8; 16 * 1024];

            loop {
                let read = match stdout.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(_) => break,
                };

                let mut offset = 0;
                if carried > 0 {
                    let needed = 4 - carried;
                    let take = needed.min(read);
                    carry[carried..carried + take].copy_from_slice(&buffer[..take]);
                    carried += take;
                    offset += take;
                    if carried == 4 {
                        let sample = f32::from_le_bytes(carry);
                        sink.lock().unwrap().push(sample);
                        carried = 0;
                    }
                }

                let whole = (read - offset) / 4;
                if whole > 0 {
                    let mut samples = sink.lock().unwrap();
                    samples.reserve(whole);
                    for chunk in buffer[offset..offset + whole * 4].chunks_exact(4) {
                        samples.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
                    }
                    offset += whole * 4;
                }

                for &byte in &buffer[offset..read] {
                    carry[carried] = byte;
                    carried += 1;
                }
            }
        });

        Ok(Self {
            child: Some(child),
            samples,
            reader: Some(reader),
            started: Instant::now(),
        })
    }

    pub fn elapsed_secs(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    pub fn sample_count(&self) -> usize {
        self.samples.lock().unwrap().len()
    }

    /// Root-mean-square level of the last 200 ms, used to detect a silent
    /// recording without copying the whole buffer.
    pub fn level(&self) -> f32 {
        let samples = self.samples.lock().unwrap();
        let tail_len = (TARGET_SAMPLE_RATE / 5) as usize;
        let tail = &samples[samples.len().saturating_sub(tail_len)..];
        if tail.is_empty() {
            return 0.0;
        }
        let sum: f32 = tail.iter().map(|sample| sample * sample).sum();
        (sum / tail.len() as f32).sqrt()
    }

    /// Stop the child process, wait for the reader, and return the PCM.
    pub fn stop(mut self) -> Vec<f32> {
        self.shutdown();
        let samples = self.samples.lock().unwrap();
        samples.clone()
    }

    fn shutdown(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// True when `parec` exists in `PATH`.
pub fn is_available() -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join("parec").is_file()))
        .unwrap_or(false)
}
