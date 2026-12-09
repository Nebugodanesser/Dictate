//! GNOME global shortcut registration.
//!
//! GNOME does not let a background application grab keys itself, especially on
//! Wayland. The supported path is a custom shortcut in GNOME Settings. This
//! module writes that shortcut through GSettings, so Dictate appears under
//! Settings → Keyboard → Custom Shortcuts with the command `dictate --toggle`.
//!
//! The entry is named after the localized application name and keeps the user
//! choice in `config.toml`. Other desktops are left alone; the settings window
//! then shows a hint instead of silently changing unrelated configuration.

use std::env;
use std::path::Path;

use gio::prelude::*;
use gtk::gdk;

const MEDIA_KEYS_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
const KEYBINDING_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
const KEYBINDING_PATH: &str =
    "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/dictate/";

/// True when this session can register a GNOME custom shortcut.
pub fn is_available() -> bool {
    let gnome = ["XDG_CURRENT_DESKTOP", "DESKTOP_SESSION"]
        .iter()
        .filter_map(|name| env::var(name).ok())
        .any(|value| value.to_ascii_lowercase().contains("gnome"));
    gnome && schema_available(MEDIA_KEYS_SCHEMA) && schema_available(KEYBINDING_SCHEMA)
}

fn schema_available(id: &str) -> bool {
    gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup(id, true))
        .is_some()
}

/// Register the shortcut on first start, when GNOME has no Dictate entry yet.
///
/// An existing entry is left alone except for its name and command, so a
/// combination changed in GNOME Settings survives restarts. The command is
/// refreshed because it contains the path of the running executable.
pub fn ensure_installed(accelerator: &str, name: &str) -> Result<(), String> {
    if accelerator.is_empty() || !is_available() {
        return Ok(());
    }

    if !is_installed() {
        return install(accelerator, name);
    }

    let item = gio::Settings::with_path(KEYBINDING_SCHEMA, KEYBINDING_PATH);
    item.set_string("name", name)
        .map_err(|error| format!("could not set the shortcut name: {error}"))?;
    item.set_string("command", &toggle_command())
        .map_err(|error| format!("could not set the shortcut command: {error}"))?;
    gio::Settings::sync();
    Ok(())
}

/// True when GNOME's custom shortcut list contains the Dictate entry.
fn is_installed() -> bool {
    gio::Settings::new(MEDIA_KEYS_SCHEMA)
        .strv("custom-keybindings")
        .iter()
        .any(|path| path.as_str() == KEYBINDING_PATH)
}

/// Add or update the Dictate custom shortcut. `accelerator` uses the GTK
/// accelerator syntax, for example `<Control><Shift>d`.
pub fn install(accelerator: &str, name: &str) -> Result<(), String> {
    if !is_available() {
        return Err("GNOME custom shortcuts are not available in this session".to_string());
    }

    let settings = gio::Settings::new(MEDIA_KEYS_SCHEMA);
    let current = settings.strv("custom-keybindings");
    let mut paths: Vec<String> = current
        .iter()
        .map(|path| path.as_str().to_string())
        .collect();
    if !paths.iter().any(|path| path == KEYBINDING_PATH) {
        paths.push(KEYBINDING_PATH.to_string());
        settings
            .set_strv("custom-keybindings", paths)
            .map_err(|error| format!("could not update the custom shortcut list: {error}"))?;
    }

    let item = gio::Settings::with_path(KEYBINDING_SCHEMA, KEYBINDING_PATH);
    item.set_string("name", name)
        .map_err(|error| format!("could not set the shortcut name: {error}"))?;
    item.set_string("command", &toggle_command())
        .map_err(|error| format!("could not set the shortcut command: {error}"))?;
    item.set_string("binding", accelerator)
        .map_err(|error| format!("could not set the shortcut key: {error}"))?;
    gio::Settings::sync();
    Ok(())
}

/// Remove only Dictate's entry, leaving other custom shortcuts untouched.
pub fn remove() -> Result<(), String> {
    if !is_available() {
        return Ok(());
    }

    let settings = gio::Settings::new(MEDIA_KEYS_SCHEMA);
    let current = settings.strv("custom-keybindings");
    let mut paths: Vec<String> = current
        .iter()
        .map(|path| path.as_str().to_string())
        .collect();
    let before = paths.len();
    paths.retain(|path| path != KEYBINDING_PATH);
    if paths.len() != before {
        settings
            .set_strv("custom-keybindings", paths)
            .map_err(|error| format!("could not update the custom shortcut list: {error}"))?;
    }

    let item = gio::Settings::with_path(KEYBINDING_SCHEMA, KEYBINDING_PATH);
    item.reset("name");
    item.reset("command");
    item.reset("binding");
    gio::Settings::sync();
    Ok(())
}

/// The binding currently stored in GNOME, or `None` when GNOME custom
/// shortcuts are unavailable. An empty string means the entry is absent.
pub fn current_binding() -> Option<String> {
    if !is_available() {
        return None;
    }

    let settings = gio::Settings::new(MEDIA_KEYS_SCHEMA);
    let current = settings.strv("custom-keybindings");
    let listed = current.iter().any(|path| path.as_str() == KEYBINDING_PATH);
    if !listed {
        return Some(String::new());
    }

    Some(
        gio::Settings::with_path(KEYBINDING_SCHEMA, KEYBINDING_PATH)
            .string("binding")
            .to_string(),
    )
}

/// Human-readable label for an accelerator such as `<Control><Shift>d`.
///
/// GTK's own label puts Shift before Ctrl (`Shift+Ctrl+D`); the conventional
/// order used by GNOME's shortcut editor is `Ctrl+Shift+D`, so the modifiers
/// are assembled here explicitly.
pub fn display(accelerator: &str) -> String {
    let Some((key, modifiers)) = gtk::accelerator_parse(accelerator) else {
        return accelerator.to_string();
    };

    let mut parts: Vec<String> = Vec::new();
    if modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
        parts.push("Ctrl".to_string());
    }
    if modifiers.contains(gdk::ModifierType::ALT_MASK) {
        parts.push("Alt".to_string());
    }
    if modifiers.contains(gdk::ModifierType::SHIFT_MASK) {
        parts.push("Shift".to_string());
    }
    if modifiers.contains(gdk::ModifierType::SUPER_MASK) {
        parts.push("Super".to_string());
    }

    if parts.is_empty() {
        return gtk::accelerator_get_label(key, modifiers).to_string();
    }

    parts.push(gtk::accelerator_get_label(key, gdk::ModifierType::empty()).to_string());
    parts.join("+")
}

/// Command that the desktop runs when the shortcut is pressed. The absolute
/// path is used so that a build from `target/release` also works.
pub fn toggle_command() -> String {
    let executable = env::current_exe().unwrap_or_else(|_| Path::new("dictate").to_path_buf());
    format!("{} --toggle", shell_quote(&executable.to_string_lossy()))
}

fn shell_quote(value: &str) -> String {
    let plain = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c));
    if plain {
        value.to_string()
    } else {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_paths_with_spaces() {
        assert_eq!(shell_quote("/usr/bin/dictate"), "/usr/bin/dictate");
        assert_eq!(
            shell_quote("/home/user/My Apps/dictate"),
            "\"/home/user/My Apps/dictate\""
        );
    }
}
