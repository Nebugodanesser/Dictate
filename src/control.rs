//! Small control channel between the CLI and the running tray process.
//!
//! On Wayland an application cannot register a global shortcut itself, so the
//! GNOME custom shortcut runs `dictate --toggle`. That process only talks to
//! the long-lived tray instance over a Unix socket in `$XDG_RUNTIME_DIR`.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crate::paths;

/// Commands understood by the tray process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Toggle,
    Start,
    Stop,
    Settings,
    Status,
    Ping,
    Quit,
}

impl Command {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "toggle" => Some(Self::Toggle),
            "start" => Some(Self::Start),
            "stop" => Some(Self::Stop),
            "settings" => Some(Self::Settings),
            "status" => Some(Self::Status),
            "ping" => Some(Self::Ping),
            "quit" => Some(Self::Quit),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Toggle => "toggle",
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Settings => "settings",
            Self::Status => "status",
            Self::Ping => "ping",
            Self::Quit => "quit",
        }
    }
}

/// State published for `dictate --status`.
pub const STATE_IDLE: u8 = 0;
pub const STATE_RECORDING: u8 = 1;
pub const STATE_TRANSCRIBING: u8 = 2;
pub const STATE_ERROR: u8 = 3;
pub const STATE_WAITING: u8 = 4;

pub fn state_name(code: u8) -> &'static str {
    match code {
        STATE_RECORDING => "recording",
        STATE_TRANSCRIBING => "transcribing",
        STATE_ERROR => "error",
        STATE_WAITING => "waiting",
        _ => "idle",
    }
}

pub fn socket_path() -> PathBuf {
    paths::control_socket()
}

/// True when a tray instance accepts connections.
pub fn is_running() -> bool {
    UnixStream::connect(socket_path()).is_ok()
}

/// Send one command and return the reply line.
pub fn send(command: Command) -> io::Result<String> {
    let mut stream = UnixStream::connect(socket_path())?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    writeln!(stream, "{}", command.as_str())?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply)?;
    Ok(reply.trim().to_string())
}

/// Start the tray process in the background and wait until it listens.
///
/// Returns `false` when it did not come up in time; the caller then prints a
/// normal error instead of hanging.
pub fn ensure_running() -> bool {
    if is_running() {
        return true;
    }

    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(_) => return false,
    };

    let mut command = std::process::Command::new(exe);
    command.arg("--daemon");
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if command.spawn().is_err() {
        return false;
    }

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if is_running() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// Bind the control socket and dispatch commands from a reader thread.
///
/// A stale socket left after a crash is removed only when nobody answers on
/// it, so an already running instance is never disconnected.
pub fn listen(tx: Sender<Command>, state: std::sync::Arc<AtomicU8>) -> io::Result<()> {
    let path = socket_path();
    if path.exists() {
        if is_running() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "another Dictate instance is already running",
            ));
        }
        let _ = std::fs::remove_file(&path);
    }

    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                continue;
            };
            if let Err(error) = handle_client(stream, &tx, &state) {
                eprintln!("dictate: control connection failed: {error}");
            }
        }
    });

    Ok(())
}

fn handle_client(mut stream: UnixStream, tx: &Sender<Command>, state: &AtomicU8) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut line = String::new();
    {
        let mut reader = BufReader::new(&stream);
        reader.read_line(&mut line)?;
    }
    if line.trim().is_empty() {
        // `is_running()` probes the socket by connecting and closing.
        return Ok(());
    }

    let reply = match Command::parse(&line) {
        Some(Command::Status) | Some(Command::Ping) => {
            format!("status={}\n", state_name(state.load(Ordering::Relaxed)))
        }
        Some(command) => {
            let _ = tx.send(command);
            "ok\n".to_string()
        }
        None => "error=unknown-command\n".to_string(),
    };

    stream.write_all(reply.as_bytes())?;
    stream.flush()
}

/// Remove the socket file when the process exits normally.
pub fn remove_socket() {
    let _ = std::fs::remove_file(socket_path());
}
