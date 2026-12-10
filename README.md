<div align="center">

<img src="assets/icons/scalable/apps/io.github.nebugodanesser.Dictate.svg" width="112" alt="Dictate icon">

# Dictate

**Local Russian dictation for Linux.**

Turn speech into text on your own machine. Powered by the open GigaAM v4 model — no account, no cloud, and no audio ever leaves your computer.

[![Rust](https://img.shields.io/badge/Rust-1.85%2B-b7410e?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![Debian](https://img.shields.io/badge/Debian-13-A80030?logo=debian&logoColor=white)](https://www.debian.org)
[![Ubuntu](https://img.shields.io/badge/Ubuntu-24.04%20%7C%2026.04-E95420?logo=ubuntu&logoColor=white)](https://ubuntu.com)
[![Fedora](https://img.shields.io/badge/Fedora-45-51A2DA?logo=fedora&logoColor=white)](https://fedoraproject.org)
[![GigaAM](https://img.shields.io/badge/GigaAM-v4-f0a500)](https://huggingface.co/istupakov/gigaam-v4-onnx)
[![License](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

</div>

## Features

- **Tray-first dictation** — Dictate lives in the system tray. Click the icon, speak, click again, and the text appears in the active window.
- **A shortcut you choose** — on first start Dictate adds `Ctrl+Shift+D` to GNOME's custom shortcuts. Change the combination in its settings, or bind `dictate --toggle` manually in any desktop.
- **Local recognition** — GigaAM v4 runs on your CPU through ONNX Runtime. The model is small enough for an ordinary laptop.
- **Russian with punctuation** — the end-to-end model adds punctuation and capitalization, so the result is ready to paste.
- **No dead air** — a lightweight voice detector trims silence before recognition and reports when nothing was heard, so the model never runs on an empty recording.
- **One-time download** — the model is fetched on first use into `~/.dictate`, with a progress bar and a SHA-256 check. After that, Dictate works offline.
- **Choose the model folder** — click the model row in the settings window, set `model_dir` in `config.toml`, or pass `--model-dir`.
- **Light and dark** — follow the system colour scheme or force light or dark; the settings window switches immediately.
- **WAV and stdin** — transcribe a file, pipe audio in, print timings, or get JSON for scripting.
- **English and Russian interface** — the tray, notifications, settings, and CLI follow your system language and fall back to English.
- **Made for Debian, Ubuntu, and Fedora** — packages for Debian 13, Ubuntu 24.04 LTS, Ubuntu 26.04 LTS, and Fedora 45.

## Screenshots

<p align="center">
  <img src="screenshots/settings-light.png" width="45%" alt="Dictate settings in the light theme">
  <img src="screenshots/settings-dark.png" width="45%" alt="Dictate settings in the dark theme">
</p>

## Requirements

- Linux on x86-64.
- Debian 13 (trixie), Ubuntu 24.04 LTS, Ubuntu 26.04 LTS, or Fedora 45. These distributions provide glibc 2.39 or newer for the prebuilt ONNX Runtime, and GTK 4.10 / libadwaita 1.4 or newer for the settings window.
- PipeWire or PulseAudio and a working microphone. Package installation pulls in `pulseaudio-utils` for `parec` and `wl-clipboard` for setting the clipboard from a background Wayland process.
- About 250 MB of disk space for the model and roughly 1.5 GB of RAM while recognizing.
- `ydotool` for automatic insertion. It is installed automatically with the package, and Dictate starts its background service when needed. Debian 13 distributes `ydotool` through `trixie-backports`; enable that suite before installing Dictate. Without `ydotool` the text still goes to the clipboard and a notification asks you to press the paste shortcut yourself.

## Install

Download the package for your distribution from [Releases](https://github.com/Nebugodanesser/Dictate/releases).

### Debian and Ubuntu

```bash
sudo apt install ./dictate_1.0.4-1_amd64.deb
```

Debian 13 ships `ydotool` only in `trixie-backports`. If the install reports that `ydotool` cannot be found, enable backports and retry:

```bash
sudo apt install -t trixie-backports ydotool
sudo apt install ./dictate_1.0.4-1_amd64.deb
```

### Fedora

```bash
sudo dnf install ./dictate-1.0.4-1.x86_64.rpm
```

The RPM is built for Fedora 45 on x86-64. `dnf` installs the runtime tools from the Fedora repositories.

Both packages install the `dictate` binary, the desktop entry, the icon, the English and Russian translations, and an autostart entry so the tray is available right after login. They also pull in the runtime tools: `pulseaudio-utils` for recording, `wl-clipboard` for clipboard access on Wayland, and `ydotool` for automatic insertion. The model is **not** bundled — it is downloaded on first use, so the package stays small.

Only one Dictate process runs at a time. Launching Dictate again, or running `dictate --settings`, talks to the existing tray process and opens its settings window.

### First run

Open **Dictate** from the application menu. The settings window shows whether the speech model is present:

1. Optionally click the model row if you want to keep the model on another disk.
2. Click **Download Model**. A progress bar shows the downloaded size and percentage while the 236 MiB file is fetched; the checksum is verified before the model is used.
3. When the window says **GigaAM v4 is ready**, the model is usable. The same window lets you change the folder, interface language, appearance, and paste shortcut later.
4. Close the window. Dictate keeps running: a microphone icon appears in the system tray, and the next click starts recording.

From a terminal, the equivalent download command is:

```bash
dictate --download-model
```

By default the model is stored in `~/.dictate/models/gigaam-v4/`:

```text
~/.dictate/
├── config.toml          # optional settings
└── models/
    └── gigaam-v4/
        ├── v4_ctc.int8.onnx
        └── v4_ctc_e2e_vocab.txt
```

To use another folder, click the model row in the settings window, set `model_dir` in `~/.dictate/config.toml`, or pass `--model-dir` to the CLI. If you already have the two files, copy them into that folder; Dictate will verify them on the next download attempt.

Passing `--transcribe` also downloads the model automatically when it is missing. Use `--no-download` to turn that off.

## Usage

```bash
# Transcribe a WAV file
dictate --transcribe recording.wav

# Read a WAV stream from stdin
cat recording.wav | dictate --transcribe -

# Show timings, real-time factor, and peak memory
dictate --transcribe recording.wav --stats

# Machine-readable output
dictate --transcribe recording.wav --json

# Russian help and messages
dictate --lang ru --help
```

`--json` prints the recognized text together with the source format, whether speech was found, decoding time, model load time, peak RSS, and inference statistics.

Like live dictation, file transcription trims silence before running the model; `--no-vad` disables this for audio that has already been prepared.

### Dictation

Dictate runs as a tray application. The tray icon shows the current state:

| Icon | State |
| --- | --- |
| Download folder | Waiting for the model |
| Yellow microphone | Ready |
| Red record symbol | Recording, with elapsed time |
| Synchronizing symbol | Recognizing |
| Error symbol | Something needs attention |

While the model is missing, the menu shows **Waiting for model** instead of **Dictate is ready**, and the **Start Recording** item is hidden. Clicking the tray icon opens the settings window so the model can be downloaded.

Once the model is ready, click the icon to start recording; click it again to stop and insert the text. The menu also has **Settings** and **Quit**, and a **Stop and Insert** item while recording. The settings window is hidden when closed — Dictate keeps running in the tray.

Recording stops automatically after 60 seconds, or after 12 seconds without any sound. If the recording contains no speech, Dictate shows a notification instead of running the model.

### Keyboard shortcut

GNOME does not let a background application grab keys directly, so Dictate asks GNOME to create a custom shortcut. Open **Dictate → Settings → Dictation → Global shortcut**.

1. On first start Dictate adds `Ctrl+Shift+D` automatically.
2. Click the row and press another combination with `Ctrl`, `Alt`, or `Super` to change it. `Esc` cancels; `Backspace` or `Delete` removes the shortcut. A combination changed in GNOME Settings is picked up the next time the window opens.
3. Click **Apply**, or finish a new combination, to add or update the entry. GNOME stores it with the name **Dictate** (**Диктовка** in Russian) and the command `dictate --toggle`, and it appears under **Settings → Keyboard → View and Customize Shortcuts → Custom Shortcuts**.
4. The shortcut works while Dictate runs in the tray, whether or not the settings window is open. The first press starts recording, the second stops it and inserts the text.

GNOME has no separate third-party category for shortcuts, so the entry lives in its **Custom Shortcuts** list. On desktops without GNOME, Dictate saves the chosen combination but cannot register it automatically; add `dictate --toggle` in the system keyboard settings as a custom shortcut.

### Insertion

GNOME Wayland does not allow one application to synthesize key presses in another. Dictate therefore:

1. puts the recognized text on the clipboard;
2. asks [`ydotool`](https://github.com/ReimuNotMoe/ydotool) to press `Ctrl+V` in the focused window;
3. restores the previous clipboard contents afterwards.

On Wayland the clipboard itself is set with `wl-copy`, because a GTK application without keyboard focus is not allowed to change the selection. `wl-clipboard` is therefore a package dependency. The same mechanism restores the previous clipboard text after a successful paste.

`ydotool` works below the display server through `/dev/uinput`, so the application sees a real keyboard. The package installs a udev rule that grants the active local user access to `/dev/uinput`; the post-install script reloads the rules. Ubuntu 24.04 ships ydotool 0.1.x, which talks to `/dev/uinput` directly. The 1.x releases — on Fedora 45, Ubuntu 26.04, and in Debian 13 backports — talk to the `ydotoold` daemon through a user service called `ydotool.service`:

```bash
systemctl --user enable --now ydotool
```

Dictate starts this service automatically when the daemon is not running, including right after installation in an already running session. The command above is only needed if you want the service running even before Dictate starts.

If the service cannot start, check the user journal with `journalctl --user -u ydotool`; the daemon needs access to `/dev/uinput`. If `ydotool` is missing or the device is not accessible, the text stays on the clipboard and Dictate shows a notification asking you to press the paste shortcut yourself. Terminals usually need **Ctrl+Shift+V**; select it under **Dictation → Paste shortcut**.

### Appearance

The settings window follows the system light or dark scheme by default. Choose **System**, **Light**, or **Dark** under **Interface**; the change applies immediately and is stored as `appearance` in `config.toml`.

### Interface language

Dictate ships with English and Russian. By default it follows `LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, and `LANG`, and falls back to English for every other locale. In the settings window the language changes immediately; the command-line interface uses the saved language when it starts. Override the CLI per run with `--lang en` or `--lang ru`, or set `DICTATE_LANG`.

### Options

| Option | Description |
| --- | --- |
| `--transcribe <FILE>` | Transcribe a WAV file; `-` reads from stdin. |
| `--model <PATH>` | Path to the ONNX model. |
| `--vocab <PATH>` | Path to the model vocabulary. |
| `--model-dir <PATH>` | Folder that stores the model. |
| `--download-model` | Download and verify the model, then exit. |
| `--no-download` | Never download the model automatically. |
| `--toggle` | Start or stop recording in the running instance. |
| `--start` | Start recording in the running instance. |
| `--stop` | Stop recording and insert the recognized text. |
| `--settings` | Open the settings window. |
| `--status` | Print the state of the running instance. |
| `--quit` | Ask the running instance to quit. |
| `--stats` | Print timings, RTF, and peak memory. |
| `--json` | Print the result as JSON. |
| `--no-vad` | Do not trim silence before recognition. |
| `--lang <system\|en\|ru>` | Interface language. |
| `-v`, `-vv`, `-vvv` | Log level: info, debug, trace. |

## Configuration

Settings live in `~/.dictate/config.toml` and are written by the settings window:

```toml
# system, en, or ru
language = "system"

# system, light, or dark
appearance = "system"

# Folder with v4_ctc.int8.onnx and v4_ctc_e2e_vocab.txt.
# Omit to use ~/.dictate/models/gigaam-v4.
model_dir = "/mnt/data/dictate/gigaam-v4"

# ctrl_v, or ctrl_shift_v for terminals.
paste_shortcut = "ctrl_v"

# Global shortcut for `dictate --toggle`, in GTK accelerator syntax.
hotkey = "<Control><Shift>d"
```

Command-line flags win over the settings file. `--lang` overrides `DICTATE_LANG`, which overrides `language`; `--model-dir` overrides `model_dir`.

| Variable | Purpose |
| --- | --- |
| `DICTATE_HOME` | Data directory. Defaults to `~/.dictate`. |
| `DICTATE_MODEL` | Explicit path to `v4_ctc.int8.onnx`. |
| `DICTATE_VOCAB` | Explicit path to `v4_ctc_e2e_vocab.txt`. |
| `DICTATE_LANG` | Default interface language (`system`, `en`, `ru`). |
| `DICTATE_SOURCE` | PipeWire/PulseAudio source name for recording; defaults to the system microphone. |

Distribution translations live in `/usr/share/dictate/locales`. To tweak a string without rebuilding, put an `en.toml` or `ru.toml` in `~/.dictate/locales`; user files override packaged ones.

## Build from source

On Debian and Ubuntu:

```bash
sudo apt install build-essential pkg-config git curl libgtk-4-dev libadwaita-1-dev
```

On Fedora 45:

```bash
sudo dnf install gcc gcc-c++ make pkgconf-pkg-config git curl gtk4-devel libadwaita-devel openssl-devel
```

Then install Rust and build:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

git clone https://github.com/Nebugodanesser/Dictate.git
cd Dictate
cargo build --release
./target/release/dictate
```

Run the test suite with `cargo test`. The first build downloads the ONNX Runtime shared libraries; later builds are offline.

For live dictation from the build tree, install the runtime tools as well:

```bash
# Debian and Ubuntu
sudo apt install pulseaudio-utils wl-clipboard ydotool

# Fedora 45
sudo dnf install pulseaudio-utils wl-clipboard ydotool
```

Running `target/release/dictate` straight from the build tree starts the tray process and opens the settings window, but GNOME shows a generic icon in the dock and the tray because the desktop entry and the icon are not installed. Install the `.deb` or `.rpm` (or run `sudo make install`) to get the yellow Dictate icon, the application-menu entry, the autostart entry, and the `/dev/uinput` rule.

### Build the Debian package

```bash
cargo install cargo-deb
make deb
```

The package is written to `target/debian/dictate_1.0.4-1_amd64.deb`. It is built on Ubuntu 24.04 and runs on Debian 13, Ubuntu 24.04, and Ubuntu 26.04 because the binary only requires glibc 2.39 or newer, GTK 4.10, and libadwaita 1.4. The model remains a first-run download.

### Build the Fedora package

```bash
cargo install cargo-generate-rpm
make rpm
```

The package is written to `target/generate-rpm/dictate-1.0.4-1.x86_64.rpm`. Build it on Fedora 45 (or a compatible release) because the binary links the build host's glibc. The RPM installs the same files as the Debian package and declares `pulseaudio-utils`, `wl-clipboard`, and `ydotool` as runtime dependencies.

For an offline installation, copy `~/.dictate/models/gigaam-v4/` from a machine that already has the model, or install the same two files into `/usr/share/dictate/models/gigaam-v4/`; Dictate searches that system directory too.

## Privacy

- No telemetry, no account, and no audio uploads.
- The only network request is the model download from Hugging Face, and the files are verified before use.
- After the model is in place, recognition is fully offline.

## Model

[GigaAM v4](https://github.com/salute-developers/GigaAM) is developed by SaluteDevices and released under the MIT license. The int8 ONNX conversion used here is published by [istupakov](https://huggingface.co/istupakov/gigaam-v4-onnx) and is also MIT-licensed.

## License

MIT — see [LICENSE](LICENSE).
