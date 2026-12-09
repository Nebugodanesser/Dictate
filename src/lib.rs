//! Core library for `dictate` — local Russian speech-to-text on GigaAM v4.

pub mod audio;
pub mod control;
pub mod daemon;
pub mod gui;
pub mod hotkey;
pub mod i18n;
pub mod inject;
pub mod model;
pub mod paths;
pub mod settings;
pub mod stt;
pub mod tray;

/// Human-readable application name.
pub const APP_NAME: &str = "Dictate";
