//! User-facing settings shared by the CLI and the future tray app.
//!
//! Settings live in `~/.dictate/config.toml` (or under `$DICTATE_HOME`):
//!
//! ```toml
//! language = "system"
//! appearance = "system"
//! paste_shortcut = "ctrl_v"
//! hotkey = "<Control><Shift>d"
//! model_dir = "/mnt/data/dictate/gigaam-v4"
//! ```

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Light or dark appearance, or follow the desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    /// Follow the system colour scheme.
    #[default]
    System,
    Light,
    Dark,
}

/// Shortcut used to paste the recognized text into the focused window.
///
/// Most applications paste with `Ctrl+V`; terminals use `Ctrl+Shift+V`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PasteShortcut {
    #[default]
    CtrlV,
    CtrlShiftV,
}

impl PasteShortcut {
    /// Human-readable name used in notifications.
    pub fn label(self) -> &'static str {
        match self {
            PasteShortcut::CtrlV => "Ctrl+V",
            PasteShortcut::CtrlShiftV => "Ctrl+Shift+V",
        }
    }
}

/// Interface language preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// Follow `LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`, then fall back to English.
    #[default]
    System,
    En,
    Ru,
}

impl Language {
    pub fn code(self) -> &'static str {
        match self {
            Language::System => "system",
            Language::En => "en",
            Language::Ru => "ru",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        match code.trim().to_ascii_lowercase().as_str() {
            "" | "system" | "auto" => Some(Language::System),
            "en" | "en_us" | "en_gb" | "en-us" | "en-gb" => Some(Language::En),
            "ru" | "ru_ru" | "ru-ru" => Some(Language::Ru),
            _ => None,
        }
    }
}

/// Default global shortcut. Stored in the GTK accelerator syntax.
pub const DEFAULT_HOTKEY: &str = "<Control><Shift>d";

fn default_hotkey() -> String {
    DEFAULT_HOTKEY.to_string()
}

/// Persistent settings loaded from `config.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Interface language. `system` follows the locale.
    pub language: Language,
    /// Light, dark, or the system colour scheme.
    pub appearance: Appearance,
    /// Key combination that pastes the recognized text.
    pub paste_shortcut: PasteShortcut,
    /// Global shortcut bound to `dictate --toggle`, in GTK accelerator syntax.
    #[serde(default = "default_hotkey")]
    pub hotkey: String,
    /// Folder that holds `v4_ctc.int8.onnx` and its vocabulary.
    ///
    /// When unset, `~/.dictate/models/gigaam-v4` is used. A leading `~` is
    /// expanded to the home directory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_dir: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: Language::default(),
            appearance: Appearance::default(),
            paste_shortcut: PasteShortcut::default(),
            hotkey: default_hotkey(),
            model_dir: None,
        }
    }
}

impl Settings {
    /// Load settings from the default location. Missing or unreadable files
    /// are not fatal: the app keeps working with defaults.
    pub fn load() -> Self {
        let path = crate::paths::settings_path();
        match Self::load_from(&path) {
            Ok(settings) => settings,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(error) => {
                eprintln!("dictate: cannot read settings {}: {error}", path.display());
                Self::default()
            }
        }
    }

    pub fn load_from(path: &Path) -> io::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        Self::parse(&text).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }

    /// `model_dir` with a leading `~` expanded.
    pub fn model_dir(&self) -> Option<PathBuf> {
        self.model_dir.as_deref().map(crate::paths::expand_tilde)
    }

    /// Write the settings back to `~/.dictate/config.toml`.
    pub fn save(&self) -> io::Result<()> {
        let path = crate::paths::settings_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = toml::to_string_pretty(self)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        std::fs::write(path, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_supported_codes() {
        assert_eq!(Language::from_code("system"), Some(Language::System));
        assert_eq!(Language::from_code("EN"), Some(Language::En));
        assert_eq!(Language::from_code("ru_RU"), Some(Language::Ru));
        assert_eq!(Language::from_code("de"), None);
    }

    #[test]
    fn parses_config_file() {
        let settings = Settings::parse(
            "language = \"ru\"\nappearance = \"dark\"\npaste_shortcut = \"ctrl-shift-v\"\nhotkey = \"<Control><Alt>d\"\nmodel_dir = \"/mnt/models/gigaam\"\n",
        )
        .unwrap();
        assert_eq!(settings.language, Language::Ru);
        assert_eq!(settings.appearance, Appearance::Dark);
        assert_eq!(settings.paste_shortcut, PasteShortcut::CtrlShiftV);
        assert_eq!(settings.hotkey, "<Control><Alt>d");
        assert_eq!(
            settings.model_dir,
            Some(PathBuf::from("/mnt/models/gigaam"))
        );
    }

    #[test]
    fn empty_config_uses_defaults() {
        let settings = Settings::parse("").unwrap();
        assert_eq!(settings.language, Language::System);
        assert_eq!(settings.appearance, Appearance::System);
        assert_eq!(settings.paste_shortcut, PasteShortcut::CtrlV);
        assert_eq!(settings.hotkey, DEFAULT_HOTKEY);
        assert!(settings.model_dir.is_none());
    }

    #[test]
    fn default_settings_have_the_global_shortcut() {
        assert_eq!(Settings::default().hotkey, DEFAULT_HOTKEY);
    }

    #[test]
    fn appearance_roundtrip() {
        let settings = Settings::parse("appearance = \"light\"").unwrap();
        assert_eq!(settings.appearance, Appearance::Light);
        let text = toml::to_string(&settings).unwrap();
        assert!(text.contains("appearance = \"light\""), "{text}");
    }
}
