use std::io::{Cursor, Read};
use std::path::PathBuf;
use std::time::Instant;

use anyhow::Result;
use clap::{ArgAction, CommandFactory, FromArgMatches, Parser};
use serde::Serialize;

use dictate::audio::{vad, wav};
use dictate::control::{self, Command};
use dictate::daemon;
use dictate::gui;
use dictate::i18n::I18n;
use dictate::model;
use dictate::paths;
use dictate::settings::{Language, Settings};
use dictate::stt::{GigaamV4, SttStats};

#[derive(Parser, Debug)]
#[command(
    name = "dictate",
    version,
    about = "Local Russian dictation on GigaAM v4",
    long_about = "Local Russian speech recognition with GigaAM v4. \
                  No cloud, no account, and no audio leaves your machine."
)]
struct Cli {
    /// Transcribe a WAV file ('-' reads from stdin)
    #[arg(long, value_name = "FILE")]
    transcribe: Option<String>,

    /// Path to the ONNX model (default: ~/.dictate/models/gigaam-v4)
    #[arg(long, value_name = "PATH")]
    model: Option<PathBuf>,

    /// Path to the model vocabulary
    #[arg(long, value_name = "PATH")]
    vocab: Option<PathBuf>,

    /// Folder that stores the model (default: ~/.dictate/models/gigaam-v4)
    #[arg(long, value_name = "PATH")]
    model_dir: Option<PathBuf>,

    /// Print timings and peak memory
    #[arg(long)]
    stats: bool,

    /// Print the result as JSON
    #[arg(long)]
    json: bool,

    /// Do not trim silence before recognition
    #[arg(long)]
    no_vad: bool,

    /// Log level: -v info, -vv debug, -vvv trace
    #[arg(short, long, action = ArgAction::Count)]
    verbose: u8,

    /// Download the GigaAM v4 model to ~/.dictate and exit
    #[arg(long)]
    download_model: bool,

    /// Do not download the model automatically if it is missing
    #[arg(long)]
    no_download: bool,

    /// Start or stop recording in the running instance
    #[arg(long)]
    toggle: bool,

    /// Start recording in the running instance
    #[arg(long)]
    start: bool,

    /// Stop recording and insert the recognized text
    #[arg(long)]
    stop: bool,

    /// Open the settings window
    #[arg(long)]
    settings: bool,

    /// Print the state of the running instance
    #[arg(long)]
    status: bool,

    /// Ask the running instance to quit
    #[arg(long)]
    quit: bool,

    /// Run the tray process in the foreground (used by autostart)
    #[arg(long, hide = true)]
    daemon: bool,

    /// Interface language: system, en, or ru
    #[arg(long, value_name = "LANG", value_parser = ["system", "en", "ru"])]
    lang: Option<String>,
}

#[derive(Serialize)]
struct JsonOutput<'a> {
    text: &'a str,
    source_rate: u32,
    source_channels: u16,
    decoded_seconds: f64,
    speech_found: bool,
    model_load_ms: f64,
    total_ms: f64,
    peak_rss_kb: Option<u64>,
    stats: SttStats,
}

fn main() -> Result<()> {
    let argv: Vec<String> = std::env::args().collect();

    let settings = Settings::load();
    let language = requested_language(&argv)
        .or_else(env_language)
        .unwrap_or(settings.language);
    let i18n = I18n::load(language);

    let cli = parse_cli(&i18n)?;
    init_tracing(cli.verbose);

    if cli.daemon {
        if control::is_running() {
            return Ok(());
        }
        let code = daemon::run(i18n, settings, false);
        if code.value() != 0 {
            std::process::exit(code.value());
        }
        return Ok(());
    }

    let mut action = None;
    for (enabled, command) in [
        (cli.toggle, Command::Toggle),
        (cli.start, Command::Start),
        (cli.stop, Command::Stop),
        (cli.settings, Command::Settings),
        (cli.status, Command::Status),
        (cli.quit, Command::Quit),
    ] {
        if enabled {
            if action.is_some() {
                anyhow::bail!(i18n.t("error_one_action"));
            }
            action = Some(command);
        }
    }

    if let Some(command) = action {
        run_client(&i18n, command)?;
        return Ok(());
    }

    if cli.transcribe.is_none() && !cli.download_model {
        if control::is_running() {
            run_client(&i18n, Command::Settings)?;
            return Ok(());
        }
        if gui::is_available() {
            let code = daemon::run(i18n, settings, true);
            if code.value() != 0 {
                std::process::exit(code.value());
            }
            return Ok(());
        }
        translated_command(&i18n).print_help()?;
        println!();
        return Ok(());
    }

    let model_dir = cli
        .model_dir
        .as_deref()
        .map(paths::expand_tilde)
        .or_else(|| settings.model_dir());

    if cli.download_model {
        let dir = model_dir.clone().unwrap_or_else(paths::default_model_dir);
        let files = model::download_model(&i18n, &dir)?;
        println!(
            "{}",
            i18n.tf(
                "model_ready",
                &[
                    ("model", files.model.display().to_string()),
                    ("vocab", files.vocab.display().to_string()),
                ]
            )
        );
        return Ok(());
    }

    let Some(input) = cli.transcribe.clone() else {
        translated_command(&i18n).print_help()?;
        println!();
        return Ok(());
    };

    let t_all = Instant::now();

    let audio = if input == "-" {
        let mut buf = Vec::new();
        std::io::stdin().read_to_end(&mut buf).map_err(|error| {
            anyhow::Error::msg(i18n.tf("error_stdin", &[("error", error.to_string())]))
        })?;
        wav::decode_reader(Cursor::new(buf)).map_err(|error| {
            anyhow::Error::msg(i18n.tf("error_wav_stdin", &[("error", error.to_string())]))
        })?
    } else {
        wav::decode_path(std::path::Path::new(&input)).map_err(|error| {
            anyhow::Error::msg(i18n.tf(
                "error_wav",
                &[("path", input.clone()), ("error", error.to_string())],
            ))
        })?
    };

    // GigaAM hallucinates words on silence and steady noise, so the CLI trims
    // silence exactly like the dictation daemon does. `--no-vad` keeps the old
    // behaviour for callers that hand over already trimmed audio.
    let trimmed = vad::trim_silence(&audio.samples);
    let speech_found = !trimmed.is_empty();
    let samples = if cli.no_vad {
        audio.samples.clone()
    } else {
        trimmed
    };
    if !cli.no_vad && !speech_found {
        eprintln!("{}", i18n.t("vad_no_speech"));
    }

    let (text, stats, load_ms) = if speech_found {
        let files = model::ensure_model(
            &i18n,
            cli.model.clone(),
            cli.vocab.clone(),
            model_dir.as_deref(),
            !cli.no_download,
        )?;

        let t_load = Instant::now();
        let mut engine = GigaamV4::load(&files.model, &files.vocab)?;
        let load_ms = t_load.elapsed().as_secs_f64() * 1000.0;

        let (text, stats) = engine.transcribe_with_stats(&samples)?;
        (text, stats, load_ms)
    } else {
        (
            String::new(),
            SttStats {
                audio_seconds: audio.seconds(),
                ..Default::default()
            },
            0.0,
        )
    };

    let total_ms = t_all.elapsed().as_secs_f64() * 1000.0;
    let peak_rss_kb = read_peak_rss_kb();

    if cli.json {
        let out = JsonOutput {
            text: &text,
            source_rate: audio.source_rate,
            source_channels: audio.source_channels,
            decoded_seconds: audio.seconds(),
            speech_found,
            model_load_ms: load_ms,
            total_ms,
            peak_rss_kb,
            stats,
        };
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        println!("{text}");
        if cli.stats {
            print_stats(&i18n, &stats, &audio, load_ms, total_ms, peak_rss_kb);
        }
    }

    Ok(())
}

fn run_client(i18n: &I18n, command: Command) -> Result<()> {
    let can_start = matches!(
        command,
        Command::Toggle | Command::Start | Command::Settings
    );

    if !control::is_running() {
        if !can_start {
            println!("{}", i18n.t("not_running"));
            return Ok(());
        }
        if !control::ensure_running() {
            anyhow::bail!(i18n.t("error_start_daemon"));
        }
    }

    let reply = control::send(command).map_err(|error| {
        anyhow::anyhow!(i18n.tf("error_control", &[("error", error.to_string())]))
    })?;

    if command == Command::Status {
        let state = reply.strip_prefix("status=").unwrap_or(&reply);
        let key = match state {
            "recording" => "status_recording",
            "transcribing" => "status_transcribing",
            "error" => "status_error",
            "waiting" => "status_waiting",
            _ => "status_idle",
        };
        println!("{}", i18n.t(key));
    } else if let Some(error) = reply.strip_prefix("error=") {
        anyhow::bail!(i18n.tf("error_control", &[("error", error.to_string())]));
    }

    Ok(())
}

fn parse_cli(i18n: &I18n) -> Result<Cli> {
    let matches = translated_command(i18n).get_matches();
    Cli::from_arg_matches(&matches).map_err(|error| anyhow::anyhow!("{error}"))
}

fn translated_command(i18n: &I18n) -> clap::Command {
    let mut command = Cli::command()
        .about(i18n.t("cli_about"))
        .long_about(i18n.t("cli_long_about"));

    for (id, key) in [
        ("transcribe", "arg_transcribe"),
        ("model", "arg_model"),
        ("vocab", "arg_vocab"),
        ("model_dir", "arg_model_dir"),
        ("stats", "arg_stats"),
        ("json", "arg_json"),
        ("no_vad", "arg_no_vad"),
        ("verbose", "arg_verbose"),
        ("download_model", "arg_download_model"),
        ("no_download", "arg_no_download"),
        ("toggle", "arg_toggle"),
        ("start", "arg_start"),
        ("stop", "arg_stop"),
        ("settings", "arg_settings"),
        ("status", "arg_status"),
        ("quit", "arg_quit"),
        ("lang", "arg_lang"),
    ] {
        command = command.mut_arg(id, |arg| arg.help(i18n.t(key)));
    }

    command
}

/// Read `--lang` before clap parses, so that help and runtime messages use
/// the requested language.
fn requested_language(argv: &[String]) -> Option<Language> {
    let mut index = 0;
    while index < argv.len() {
        if argv[index] == "--lang" {
            if let Some(value) = argv.get(index + 1) {
                if let Some(language) = Language::from_code(value) {
                    return Some(language);
                }
            }
        } else if let Some(value) = argv[index].strip_prefix("--lang=") {
            if let Some(language) = Language::from_code(value) {
                return Some(language);
            }
        }
        index += 1;
    }
    None
}

fn env_language() -> Option<Language> {
    std::env::var("DICTATE_LANG")
        .ok()
        .and_then(|value| Language::from_code(&value))
}

fn init_tracing(verbose: u8) {
    let level = match verbose {
        0 => "warn",
        1 => "info",
        2 => "debug",
        _ => "trace",
    };
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init();
}

fn print_stats(
    i18n: &I18n,
    stats: &SttStats,
    audio: &wav::DecodedAudio,
    load_ms: f64,
    total_ms: f64,
    peak_rss_kb: Option<u64>,
) {
    eprintln!("{}", i18n.t("stats_header"));
    eprintln!(
        "{}",
        i18n.tf(
            "stats_audio",
            &[("seconds", format!("{:.2}", stats.audio_seconds))]
        )
    );
    eprintln!(
        "{}",
        i18n.tf(
            "stats_source",
            &[
                ("rate", audio.source_rate.to_string()),
                ("channels", audio.source_channels.to_string()),
            ]
        )
    );
    eprintln!(
        "{}",
        i18n.tf(
            "stats_features",
            &[
                ("ms", format!("{:.0}", stats.features_ms)),
                ("frames", stats.frames.to_string()),
            ]
        )
    );
    eprintln!(
        "{}",
        i18n.tf("stats_model_load", &[("ms", format!("{load_ms:.0}"))])
    );
    eprintln!(
        "{}",
        i18n.tf(
            "stats_inference",
            &[
                ("ms", format!("{:.0}", stats.inference_ms)),
                ("steps", stats.encoder_steps.to_string()),
            ]
        )
    );
    eprintln!(
        "{}",
        i18n.tf("stats_rtf", &[("rtf", format!("{:.3}", stats.rtf()))])
    );
    eprintln!(
        "{}",
        i18n.tf("stats_total", &[("ms", format!("{total_ms:.0}"))])
    );
    if let Some(kb) = peak_rss_kb {
        eprintln!(
            "{}",
            i18n.tf(
                "stats_peak_rss",
                &[("mb", format!("{:.0}", kb as f64 / 1024.0))]
            )
        );
    }
}

fn read_peak_rss_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            return rest.split_whitespace().next()?.parse().ok();
        }
    }
    None
}
