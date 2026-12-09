//! GigaAM v4 model discovery, verification, and first-run download.

use std::fs::File;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

use crate::i18n::I18n;
use crate::paths;

pub const MODEL_URL: &str =
    "https://huggingface.co/istupakov/gigaam-v4-onnx/resolve/main/v4_ctc.int8.onnx";
pub const VOCAB_URL: &str =
    "https://huggingface.co/istupakov/gigaam-v4-onnx/resolve/main/v4_ctc_e2e_vocab.txt";

pub const MODEL_SHA256: &str = "0baf443323183ebd8570fdf22c2221820dd37a2d4f2e22cd44ba53c35ea7479a";
pub const VOCAB_SHA256: &str = "c6a37fab667d53c37e66835c90083808daa116c3993c5e93ce518b5a3896de6e";
pub const MODEL_BYTES: u64 = 247_197_219;
pub const VOCAB_BYTES: u64 = 843;

#[derive(Debug, Clone)]
pub struct ModelFiles {
    pub model: PathBuf,
    pub vocab: PathBuf,
}

impl ModelFiles {
    pub fn is_complete(&self) -> bool {
        self.model.is_file() && self.vocab.is_file()
    }
}

/// Progress reported while the model is being verified or downloaded.
///
/// The desktop frontend renders these events as a progress bar; the CLI turns
/// them into plain lines on stderr.
#[derive(Debug, Clone)]
pub enum DownloadEvent {
    Verifying {
        name: String,
    },
    Started {
        name: String,
        total: u64,
    },
    Progress {
        name: String,
        downloaded: u64,
        total: u64,
    },
    Finished {
        name: String,
    },
}

/// Find the model in the configured, default, or system folders.
///
/// When it is missing and `allow_download` is set, download it into
/// `custom_dir`, or into `~/.dictate/models/gigaam-v4` when no custom folder
/// was configured.
pub fn ensure_model(
    i18n: &I18n,
    model: Option<PathBuf>,
    vocab: Option<PathBuf>,
    custom_dir: Option<&Path>,
    allow_download: bool,
) -> Result<ModelFiles> {
    match paths::resolve_model(i18n, model.clone(), vocab.clone(), custom_dir) {
        Ok((model, vocab)) => Ok(ModelFiles { model, vocab }),
        Err(error) => {
            let explicit = model.is_some() || vocab.is_some();
            if explicit || !allow_download {
                return Err(error);
            }

            let dir = custom_dir
                .map(Path::to_path_buf)
                .unwrap_or_else(paths::default_model_dir);
            eprintln!(
                "{}",
                i18n.tf("model_downloading", &[("path", dir.display().to_string())])
            );
            download_model(i18n, &dir)
        }
    }
}

/// Download or verify both files in `dir`, reporting progress with plain
/// terminal lines.
pub fn download_model(i18n: &I18n, dir: &Path) -> Result<ModelFiles> {
    let terminal = std::io::stderr().is_terminal();
    let mut last_percent = u64::MAX;
    let mut last_mib = u64::MAX;
    let mut printed = false;

    let result = download_model_with(i18n, dir, |event| match event {
        DownloadEvent::Verifying { name } => {
            eprintln!("{}", i18n.tf("model_verify", &[("name", name)]));
        }
        DownloadEvent::Started { name, total } => {
            eprintln!(
                "{}",
                i18n.tf(
                    "model_downloading_file",
                    &[("name", name), ("size", human_size(total))]
                )
            );
        }
        DownloadEvent::Progress {
            name,
            downloaded,
            total,
        } => {
            if total == 0 {
                return;
            }
            let percent = (downloaded.saturating_mul(100) / total).min(100);
            if terminal {
                if percent != last_percent {
                    eprint!(
                        "\r{}",
                        i18n.tf(
                            "model_download_progress",
                            &[
                                ("name", name),
                                ("downloaded", mib(downloaded)),
                                ("total", mib(total)),
                                ("percent", percent.to_string()),
                            ]
                        )
                    );
                    last_percent = percent;
                    printed = true;
                }
            } else {
                // Non-interactive runs (scripts, journald) get one line per 10 %.
                let step = percent / 10;
                if step != last_mib {
                    eprintln!(
                        "{}",
                        i18n.tf(
                            "model_download_progress",
                            &[
                                ("name", name),
                                ("downloaded", mib(downloaded)),
                                ("total", mib(total)),
                                ("percent", percent.to_string()),
                            ]
                        )
                    );
                    last_mib = step;
                    printed = true;
                }
            }
        }
        DownloadEvent::Finished { name } => {
            eprintln!("{}", i18n.tf("model_download_done", &[("name", name)]));
        }
    });

    if terminal && printed {
        eprintln!();
    }
    result
}

/// Download or verify both files in `dir`, invoking `progress` for every
/// event. Used by the graphical first-run window.
pub fn download_model_with<F>(i18n: &I18n, dir: &Path, mut progress: F) -> Result<ModelFiles>
where
    F: FnMut(DownloadEvent),
{
    std::fs::create_dir_all(dir)
        .with_context(|| i18n.tf("model_dir_failed", &[("path", dir.display().to_string())]))?;

    let model = dir.join(paths::MODEL_FILE);
    let vocab = dir.join(paths::VOCAB_FILE);

    ensure_file(
        i18n,
        MODEL_URL,
        &model,
        MODEL_SHA256,
        MODEL_BYTES,
        paths::MODEL_FILE,
        &mut progress,
    )?;
    ensure_file(
        i18n,
        VOCAB_URL,
        &vocab,
        VOCAB_SHA256,
        VOCAB_BYTES,
        paths::VOCAB_FILE,
        &mut progress,
    )?;

    Ok(ModelFiles { model, vocab })
}

fn ensure_file<F>(
    i18n: &I18n,
    url: &str,
    dest: &Path,
    expected_sha: &str,
    declared_bytes: u64,
    name: &str,
    progress: &mut F,
) -> Result<()>
where
    F: FnMut(DownloadEvent),
{
    if dest.is_file() {
        progress(DownloadEvent::Verifying {
            name: name.to_string(),
        });
        let actual = sha256_file(dest)?;
        if actual.eq_ignore_ascii_case(expected_sha) {
            progress(DownloadEvent::Finished {
                name: name.to_string(),
            });
            return Ok(());
        }
        eprintln!(
            "{}",
            i18n.tf(
                "model_checksum_mismatch",
                &[
                    ("name", name.to_string()),
                    ("expected", expected_sha.to_string()),
                    ("actual", actual),
                ]
            )
        );
        let _ = std::fs::remove_file(dest);
    }

    download_file(
        i18n,
        url,
        dest,
        expected_sha,
        declared_bytes,
        name,
        progress,
    )
}

fn download_file<F>(
    i18n: &I18n,
    url: &str,
    dest: &Path,
    expected_sha: &str,
    declared_bytes: u64,
    name: &str,
    progress: &mut F,
) -> Result<()>
where
    F: FnMut(DownloadEvent),
{
    let file_name = dest
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_string());
    let tmp = dest.with_file_name(format!(".{file_name}.part"));
    let _ = std::fs::remove_file(&tmp);

    progress(DownloadEvent::Started {
        name: name.to_string(),
        total: declared_bytes,
    });

    // A stalled connection must not leave the GUI progress bar hanging
    // forever. Per-read timeouts restart for every chunk, so a slow but
    // healthy 236 MiB download still completes.
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_per_read(Some(Duration::from_secs(30)))
            .build(),
    );

    let mut response = match agent.get(url).call() {
        Ok(response) => response,
        Err(error) => {
            anyhow::bail!(i18n.tf(
                "model_download_failed",
                &[("name", name.to_string()), ("error", error.to_string())]
            ))
        }
    };

    let total = response
        .body()
        .content_length()
        .filter(|n| *n > 0)
        .unwrap_or(declared_bytes);
    let mut reader = response.body_mut().as_reader();

    let mut file = File::create(&tmp).with_context(|| {
        i18n.tf(
            "model_write_failed",
            &[
                ("name", name.to_string()),
                ("error", "cannot create temporary file".to_string()),
            ],
        )
    })?;

    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 128 * 1024];
    let mut downloaded: u64 = 0;

    loop {
        let read = reader.read(&mut buffer).with_context(|| {
            i18n.tf(
                "model_download_failed",
                &[
                    ("name", name.to_string()),
                    ("error", "connection interrupted".to_string()),
                ],
            )
        })?;
        if read == 0 {
            break;
        }

        file.write_all(&buffer[..read]).with_context(|| {
            i18n.tf(
                "model_write_failed",
                &[
                    ("name", name.to_string()),
                    ("error", "write to disk failed".to_string()),
                ],
            )
        })?;
        hasher.update(&buffer[..read]);
        downloaded += read as u64;

        progress(DownloadEvent::Progress {
            name: name.to_string(),
            downloaded,
            total,
        });
    }

    file.sync_all().ok();
    drop(file);

    let actual = hex(hasher.finalize().as_slice());
    if !actual.eq_ignore_ascii_case(expected_sha) {
        let _ = std::fs::remove_file(&tmp);
        anyhow::bail!(i18n.tf(
            "model_checksum_mismatch",
            &[
                ("name", name.to_string()),
                ("expected", expected_sha.to_string()),
                ("actual", actual),
            ]
        ));
    }

    std::fs::rename(&tmp, dest).with_context(|| {
        i18n.tf(
            "model_write_failed",
            &[
                ("name", name.to_string()),
                ("error", "cannot move temporary file".to_string()),
            ],
        )
    })?;

    progress(DownloadEvent::Finished {
        name: name.to_string(),
    });
    Ok(())
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 128 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(hasher.finalize().as_slice()))
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

fn human_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn mib(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_encodes_lowercase() {
        assert_eq!(hex(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
    }

    #[test]
    fn human_sizes() {
        assert_eq!(human_size(843), "843 B");
        assert_eq!(human_size(1024), "1.0 KiB");
        assert_eq!(human_size(247_197_219), "235.7 MiB");
    }
}
