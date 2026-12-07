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

use std::io::Write;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Duration;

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
    let mut child = Command::new("wl-copy")
        .arg("--type")
        .arg("text/plain;charset=utf-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("could not run wl-copy: {error}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|error| format!("could not send text to wl-copy: {error}"))?;
    }

    let status = child
        .wait()
        .map_err(|error| format!("could not wait for wl-copy: {error}"))?;

    if status.success() {
        Ok(())
    } else {
        Err("wl-copy could not set the clipboard".to_string())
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
    // accepts Linux keycodes only. Detect the command-line dialect instead of
    // guessing from the distribution version.
    let named = named_keys();
    let keys: &[&str] = match (named, shortcut) {
        (true, PasteShortcut::CtrlV) => &["ctrl+v"],
        (true, PasteShortcut::CtrlShiftV) => &["ctrl+shift+v"],
        (false, PasteShortcut::CtrlV) => &["29:1", "47:1", "47:0", "29:0"],
        (false, PasteShortcut::CtrlShiftV) => &["29:1", "42:1", "47:1", "47:0", "42:0", "29:0"],
    };

    let status = Command::new("ydotool")
        .arg("key")
        .args(keys)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "ydotool is not installed".to_string()
            } else {
                format!("could not run ydotool: {error}")
            }
        })?;

    if status.success() {
        Ok(())
    } else {
        Err("ydotool could not send the paste shortcut (check access to /dev/uinput)".to_string())
    }
}

/// True when this ydotool uses names such as `ctrl+v` (0.1.x).
fn named_keys() -> bool {
    static NAMED: OnceLock<bool> = OnceLock::new();
    *NAMED.get_or_init(|| {
        let Ok(output) = Command::new("ydotool").arg("key").arg("--help").output() else {
            return true;
        };
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        text.contains("separated by plus") || text.contains("modifiers and keys")
    })
}
