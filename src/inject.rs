//! Inserting recognized text into the focused application.
//!
//! GNOME Wayland does not let an ordinary application synthesize key presses.
//! The MVP therefore puts the text on the clipboard and asks `ydotool` (which
//! writes to `/dev/uinput`) to press the paste shortcut. When `ydotool` is not
//! available the text still stays on the clipboard and the caller can tell the
//! user to press the shortcut manually.
//!
//! On Wayland an application that does not own the keyboard focus cannot set
//! the selection through GTK: the compositor expects a serial from a recent
//! input event. `wl-copy` asks the compositor directly and works from a
//! background process, so it is used when available. GTK's own clipboard is
//! kept as the X11 and fallback path.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::rc::Rc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use gtk::gdk;
use gtk::prelude::*;

use crate::settings::PasteShortcut;

/// Copy `text` and paste it into the focused window.
///
/// The previous clipboard text is restored after the paste, but only when the
/// clipboard still contains the text we inserted; a user copy in the meantime
/// is left alone.
pub fn paste_text(
    display: &gdk::Display,
    text: String,
    shortcut: PasteShortcut,
    done: Rc<dyn Fn(Result<(), String>)>,
) {
    // On Wayland a background application cannot read the selection through
    // GTK either, so both reading and writing go through wl-clipboard.
    if wayland_session() && command_exists("wl-copy") && command_exists("wl-paste") {
        paste_text_wayland(text, shortcut, done);
    } else {
        paste_text_gtk(display, text, shortcut, done);
    }
}

/// Start the ydotool background service when the installed ydotool needs one.
///
/// ydotool 0.1.x writes to `/dev/uinput` itself. ydotool 1.x, shipped by
/// Ubuntu 26.04 and newer Debian, talks to `ydotoold` instead. The package
/// enables the `ydotool.service` user unit but does not start it in the
/// session that is already running, so the first paste after installation
/// would fail until the next login. Prepare it in the background at startup.
pub fn prepare() {
    std::thread::spawn(|| {
        if matches!(key_syntax(), Some(KeySyntax::Keycodes)) {
            let _ = ensure_ydotool_daemon();
        }
    });
}

fn paste_text_wayland(text: String, shortcut: PasteShortcut, done: Rc<dyn Fn(Result<(), String>)>) {
    let previous = read_clipboard();
    if let Err(error) = write_clipboard(&text) {
        done(Err(error));
        return;
    }

    let text_for_restore = text.clone();
    gtk::glib::timeout_add_local_once(Duration::from_millis(200), move || {
        let outcome = paste(shortcut);
        let failed = outcome.is_err();
        let result = match &outcome {
            Ok(()) => Ok(()),
            Err(error) => Err(error.clone()),
        };

        if !failed {
            if let Some(previous) = previous {
                let inserted = text_for_restore.clone();
                gtk::glib::timeout_add_local_once(Duration::from_millis(2500), move || {
                    if read_clipboard().as_deref() == Some(inserted.as_str()) {
                        let _ = write_clipboard(&previous);
                    }
                });
            }
        }

        done(result);
    });
}

fn paste_text_gtk(
    display: &gdk::Display,
    text: String,
    shortcut: PasteShortcut,
    done: Rc<dyn Fn(Result<(), String>)>,
) {
    let clipboard = display.clipboard();
    let clipboard_for_read = clipboard.clone();
    let text_for_read = text.clone();

    clipboard_for_read.read_text_async(None::<&gtk::gio::Cancellable>, move |result| {
        let previous = result.ok().flatten().map(|value| value.to_string());
        clipboard.set_text(&text);

        let clipboard = clipboard.clone();
        let text = text_for_read;
        gtk::glib::timeout_add_local_once(Duration::from_millis(200), move || {
            let outcome = paste(shortcut);
            let failed = outcome.is_err();
            let result = match &outcome {
                Ok(()) => Ok(()),
                Err(error) => Err(error.clone()),
            };

            // Restore only after a successful paste, and only after the target
            // application has had time to read the clipboard. ydotool without
            // ydotoold can take a second or more to deliver the key press.
            // When pasting failed, the recognized text must stay on the
            // clipboard so the user can press the shortcut manually.
            if !failed {
                if let Some(previous) = previous {
                    let clipboard = clipboard.clone();
                    let inserted = text.clone();
                    gtk::glib::timeout_add_local_once(Duration::from_millis(2500), move || {
                        let clipboard_for_restore = clipboard.clone();
                        clipboard.read_text_async(None::<&gtk::gio::Cancellable>, move |current| {
                            let current = current.ok().flatten().map(|value| value.to_string());
                            if current.as_deref() == Some(inserted.as_str()) {
                                clipboard_for_restore.set_text(&previous);
                            }
                        });
                    });
                }
            }

            done(result);
        });
    });
}

/// Read the current clipboard text through the Wayland data-control protocol.
fn read_clipboard() -> Option<String> {
    let output = Command::new("timeout")
        .arg("1")
        .arg("wl-paste")
        .arg("--no-newline")
        .arg("--type")
        .arg("text/plain;charset=utf-8")
        .stdin(Stdio::null())
        .output()
        .ok()?;

    if output.status.success() {
        String::from_utf8(output.stdout).ok()
    } else {
        None
    }
}

fn write_clipboard(text: &str) -> Result<(), String> {
    // wl-copy occasionally loses the race with a clipboard owner that is
    // being replaced (for example immediately after the previous paste).
    // Retrying once makes that transient failure invisible to the user.
    let mut last_error = String::new();
    for attempt in 0..2 {
        match write_clipboard_once(text) {
            Ok(()) => return Ok(()),
            Err(error) => {
                last_error = error;
                if attempt == 0 {
                    sleep(Duration::from_millis(100));
                }
            }
        }
    }
    Err(last_error)
}

fn write_clipboard_once(text: &str) -> Result<(), String> {
    let mut child = Command::new("wl-copy")
        .arg("--type")
        .arg("text/plain;charset=utf-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not run wl-copy: {error}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        if let Err(error) = stdin.write_all(text.as_bytes()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("could not send text to wl-copy: {error}"));
        }
    }

    // A broken clipboard owner must not freeze the GTK main loop forever.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => {
                let mut detail = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    let _ = stderr.read_to_string(&mut detail);
                }
                let detail = detail.trim();
                return Err(if detail.is_empty() {
                    "wl-copy could not set the clipboard".to_string()
                } else {
                    format!("wl-copy could not set the clipboard: {detail}")
                });
            }
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("wl-copy did not finish setting the clipboard".to_string());
            }
            Ok(None) => sleep(Duration::from_millis(20)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("could not wait for wl-copy: {error}"));
            }
        }
    }
}

fn wayland_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
}

fn command_exists(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(name).is_file()))
        .unwrap_or(false)
}

fn paste(shortcut: PasteShortcut) -> Result<(), String> {
    // ydotool 0.1.x (Ubuntu 24.04) accepts key names, while ydotool 1.x
    // accepts Linux keycodes only. Re-detect on every paste: ydotool may have
    // been installed after Dictate was already running.
    let syntax = key_syntax().ok_or_else(|| "ydotool is not installed".to_string())?;
    tracing::debug!(?syntax, "detected ydotool key syntax");
    if syntax == KeySyntax::Keycodes {
        ensure_ydotool_daemon()?;
    }
    let keys: &[&str] = match (syntax, shortcut) {
        (KeySyntax::Names, PasteShortcut::CtrlV) => &["ctrl+v"],
        (KeySyntax::Names, PasteShortcut::CtrlShiftV) => &["ctrl+shift+v"],
        (KeySyntax::Keycodes, PasteShortcut::CtrlV) => &["29:1", "47:1", "47:0", "29:0"],
        (KeySyntax::Keycodes, PasteShortcut::CtrlShiftV) => {
            &["29:1", "42:1", "47:1", "47:0", "42:0", "29:0"]
        }
    };

    match run_ydotool(keys) {
        Ok(()) => Ok(()),
        Err(error)
            if syntax == KeySyntax::Keycodes
                && (error.contains("failed to connect socket")
                    || error.contains("ydotoold")
                    || error.contains("No such file or directory")) =>
        {
            // The daemon may have exited between the socket check and the key
            // press. Start it once and retry.
            ensure_ydotool_daemon()?;
            run_ydotool(keys)
        }
        Err(error) => {
            tracing::debug!(%error, "ydotool could not send the paste shortcut");
            Err(error)
        }
    }
}

fn run_ydotool(keys: &[&str]) -> Result<(), String> {
    let output = Command::new("ydotool")
        .arg("key")
        .args(keys)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "ydotool is not installed".to_string()
            } else {
                format!("could not run ydotool: {error}")
            }
        })?;

    if output.status.success() {
        Ok(())
    } else {
        // ydotool 1.x writes its connection errors to stdout, so both streams
        // are needed to explain a failure instead of blaming /dev/uinput.
        let detail = combined_output(&output);
        let detail = detail.trim();
        if detail.is_empty() {
            Err(
                "ydotool could not send the paste shortcut (check access to /dev/uinput)"
                    .to_string(),
            )
        } else {
            Err(format!("ydotool: {detail}"))
        }
    }
}

/// Path where ydotool 1.x looks for its daemon.
fn ydotool_socket() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("YDOTOOL_SOCKET") {
        if !path.is_empty() {
            return Some(PathBuf::from(path));
        }
    }
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|dir| !dir.is_empty())
        .map(|dir| PathBuf::from(dir).join(".ydotool_socket"))
}

fn wait_for_socket(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if ydotool_socket().is_some_and(|path| path.exists()) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        sleep(Duration::from_millis(50));
    }
}

/// Start `ydotoold` for ydotool 1.x, which otherwise cannot synthesize keys.
fn ensure_ydotool_daemon() -> Result<(), String> {
    if wait_for_socket(Duration::ZERO) {
        return Ok(());
    }

    tracing::debug!("ydotoold socket is missing; trying to start the daemon");
    let mut details = Vec::new();

    // The user unit is called `ydotool.service`; it runs the `ydotoold`
    // binary. Reload first because the user manager may have started before
    // the ydotool package was installed.
    let _ = Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    let unit_started = match Command::new("systemctl")
        .args(["--user", "start", "ydotool.service"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
    {
        Ok(output) if output.status.success() => true,
        Ok(output) => {
            let text = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if !text.is_empty() {
                details.push(text);
            }
            false
        }
        Err(error) => {
            details.push(format!("systemctl: {error}"));
            false
        }
    };

    // Only wait for the unit when systemd actually accepted it. Fedora ships
    // a system-level ydotool.service, not a user unit, and waiting two seconds
    // there just delays the fallback below.
    if unit_started && wait_for_socket(Duration::from_millis(2000)) {
        return Ok(());
    }

    // Distributions that ship ydotool 1.x without a systemd user unit still
    // provide `ydotoold`; keep it alive in the background as a fallback.
    tracing::debug!("starting ydotoold as a fallback");
    match Command::new("ydotoold")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(_) => {
            if wait_for_socket(Duration::from_millis(1500)) {
                return Ok(());
            }
            details.push("ydotoold did not create its socket".to_string());
        }
        Err(error) => details.push(format!("ydotoold: {error}")),
    }

    let error = if details.is_empty() {
        "ydotoold is not running".to_string()
    } else {
        format!("ydotoold is not running ({})", details.join("; "))
    };
    tracing::debug!(%error, "could not start the ydotool daemon");
    Err(error)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeySyntax {
    /// ydotool 0.1.x: `ctrl+v`.
    Names,
    /// ydotool 1.x: `29:1`, `47:1`, ...
    Keycodes,
}

/// Detect which key argument syntax the installed ydotool expects.
///
/// This deliberately has no global cache. A user can install or upgrade
/// ydotool while Dictate is running; caching the "not installed" answer would
/// make every later paste fail until the application is restarted.
fn key_syntax() -> Option<KeySyntax> {
    let output = Command::new("ydotool")
        .args(["key", "--help"])
        .output()
        .ok()?;
    let text = combined_output(&output);
    // Both 0.1.x and 1.x list the same top-level commands, so only the `key`
    // help text tells the dialects apart. The fallback matches the original
    // assumption: an unrecognized help text is treated as the 1.x client.
    Some(syntax_from_help(&text).unwrap_or(KeySyntax::Keycodes))
}

fn syntax_from_help(text: &str) -> Option<KeySyntax> {
    // ydotool 0.1.x: "modifiers and keys, separated by plus (+)", "alt+r".
    if text.contains("separated by plus") || text.contains("modifiers and keys") {
        return Some(KeySyntax::Names);
    }
    // ydotool 1.x documents raw "KEYCODES" / "<keycode>:<pressed>". Without a
    // running daemon the same version instead reports a socket error.
    if text.contains("KEYCODES")
        || text.contains("<keycode>:<pressed>")
        || text.contains("failed to connect socket")
        || text.to_ascii_lowercase().contains("ydotoold")
    {
        return Some(KeySyntax::Keycodes);
    }
    None
}

fn combined_output(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_the_ydotool_0_1_dialect() {
        let help = "Usage: key [--delay <ms>] ...\n\
                    Each key sequence can be any number of modifiers and keys, \
                    separated by plus (+)\n\
                    For example: alt+r Alt+F4 CTRL+alt+f3\n";
        assert_eq!(syntax_from_help(help), Some(KeySyntax::Names));
    }

    #[test]
    fn detects_the_ydotool_1_dialect() {
        let help = "Usage: key [OPTION]... [KEYCODES]...\n\
                    Syntax: <keycode>:<pressed>\n";
        assert_eq!(syntax_from_help(help), Some(KeySyntax::Keycodes));

        let no_daemon = "failed to connect socket `/run/user/1000/.ydotool_socket': \
                         No such file or directory\nPlease check if ydotoold is running.\n";
        assert_eq!(syntax_from_help(no_daemon), Some(KeySyntax::Keycodes));
    }
}
