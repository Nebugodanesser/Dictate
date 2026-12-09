//! Home-folder layout and model discovery.
//!
//! Everything the application downloads or creates lives under
//! `$DICTATE_HOME`, which defaults to `~/.dictate`:
//!
//! ```text
//! ~/.dictate/
//! ├── config.toml         # optional settings
//! ├── models/gigaam-v4/
//! │   ├── v4_ctc.int8.onnx
//! │   └── v4_ctc_e2e_vocab.txt
//! └── locales/            # optional translation overrides
//! ```

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::i18n::I18n;

pub const MODEL_FILE: &str = "v4_ctc.int8.onnx";
pub const VOCAB_FILE: &str = "v4_ctc_e2e_vocab.txt";

/// `$DICTATE_HOME`, or `~/.dictate`.
pub fn dictate_home() -> PathBuf {
    if let Some(value) = std::env::var_os("DICTATE_HOME") {
        if !value.is_empty() {
            return PathBuf::from(value);
        }
    }
    let home = std::env::var_os("HOME").unwrap_or_else(|| ".".into());
    PathBuf::from(home).join(".dictate")
}

pub fn default_model_dir() -> PathBuf {
    dictate_home().join("models/gigaam-v4")
}

pub fn settings_path() -> PathBuf {
    dictate_home().join("config.toml")
}

pub fn user_locales_dir() -> PathBuf {
    dictate_home().join("locales")
}

/// Unix socket used to send commands to the running instance.
///
/// It lives in the per-user runtime directory so that other users cannot
/// control this session's dictation.
pub fn control_socket() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| "user".to_string());
    dir.join(format!("dictate-{user}.sock"))
}

/// Expand a leading `~` to the home directory.
pub fn expand_tilde(path: &Path) -> PathBuf {
    if let Ok(rest) = path.strip_prefix("~") {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        return home.join(rest);
    }
    path.to_path_buf()
}

pub fn system_model_dir() -> PathBuf {
    PathBuf::from("/usr/share/dictate/models/gigaam-v4")
}

pub fn system_local_model_dir() -> PathBuf {
    PathBuf::from("/usr/local/share/dictate/models/gigaam-v4")
}

/// Candidate model directories, in priority order.
///
/// A custom directory (from `config.toml` or `--model-dir`) is searched before
/// the default location and the system-wide folders.
pub fn model_dirs(custom: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::with_capacity(4);
    if let Some(dir) = custom {
        dirs.push(dir.to_path_buf());
    }
    for dir in [
        default_model_dir(),
        system_model_dir(),
        system_local_model_dir(),
    ] {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// Resolve model and vocabulary paths.
///
/// Priority: explicit CLI flags, environment variables, a configured custom
/// directory, `~/.dictate`, system directories. If only one path is given, the
/// other is looked up in the same directory first. A configured directory is
/// authoritative: when it has no model, the system copies are not used.
pub fn resolve_model(
    i18n: &I18n,
    model: Option<PathBuf>,
    vocab: Option<PathBuf>,
    custom_dir: Option<&Path>,
) -> Result<(PathBuf, PathBuf)> {
    if let (Some(m), Some(v)) = (model.clone(), vocab.clone()) {
        ensure_exists(&m, "model")?;
        ensure_exists(&v, "vocabulary")?;
        return Ok((m, v));
    }

    let env_model = std::env::var_os("DICTATE_MODEL").map(PathBuf::from);
    let env_vocab = std::env::var_os("DICTATE_VOCAB").map(PathBuf::from);

    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(m) = model.as_ref().and_then(|p| p.parent()) {
        dirs.push(m.to_path_buf());
    }
    if let Some(m) = env_model.as_ref().and_then(|p| p.parent()) {
        dirs.push(m.to_path_buf());
    }

    // A configured custom directory is authoritative, like in
    // `installed_model_dir`: do not silently fall back to another copy when
    // the user explicitly chose a folder.
    match custom_dir {
        Some(dir) => {
            if !dirs.iter().any(|candidate| candidate == dir) {
                dirs.push(dir.to_path_buf());
            }
        }
        None => dirs.extend(model_dirs(None)),
    }

    // Report only the folders that were really searched: with a custom
    // directory the default and system copies are intentionally skipped.
    let searched = dirs
        .iter()
        .map(|d| format!("  {}", d.display()))
        .collect::<Vec<_>>()
        .join("\n");

    for dir in dirs {
        let m = model
            .clone()
            .or_else(|| env_model.clone())
            .unwrap_or_else(|| dir.join(MODEL_FILE));
        let v = vocab
            .clone()
            .or_else(|| env_vocab.clone())
            .unwrap_or_else(|| dir.join(VOCAB_FILE));
        if m.is_file() && v.is_file() {
            return Ok((m, v));
        }
    }

    anyhow::bail!(i18n.tf(
        "model_not_found",
        &[
            ("model_file", MODEL_FILE.to_string()),
            ("vocab_file", VOCAB_FILE.to_string()),
            ("paths", searched),
        ]
    ))
}

fn ensure_exists(path: &Path, what: &str) -> Result<()> {
    anyhow::ensure!(path.is_file(), "{what} not found: {}", path.display());
    Ok(())
}

/// The directory with a complete model pair that the application will use.
///
/// A configured custom directory is authoritative: when it is empty, Dictate
/// waits for a download there instead of silently using another copy. Without
/// a custom directory the default and system locations are searched.
pub fn installed_model_dir(custom: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = custom {
        return has_model_files(dir).then(|| dir.to_path_buf());
    }
    model_dirs(None)
        .into_iter()
        .find(|dir| has_model_files(dir))
}

pub fn model_ready(custom: Option<&Path>) -> bool {
    installed_model_dir(custom).is_some()
}

fn has_model_files(dir: &Path) -> bool {
    dir.join(MODEL_FILE).is_file() && dir.join(VOCAB_FILE).is_file()
}

/// First existing model pair, if any. Useful for diagnostics and tests.
#[allow(dead_code)]
pub fn model_path_if_present(custom: Option<&Path>) -> Option<(PathBuf, PathBuf)> {
    for dir in model_dirs(custom) {
        if has_model_files(&dir) {
            return Some((dir.join(MODEL_FILE), dir.join(VOCAB_FILE)));
        }
    }
    None
}
