//! Long-lived tray process: recording, recognition, and text insertion.
//!
//! The process is started by the desktop entry, by the GNOME custom shortcut
//! (`dictate --toggle`), or by the autostart entry (`dictate --daemon`). The
//! settings window is built once and stays hidden until the tray asks for it.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gio, glib};

use crate::audio::capture::Capture;
use crate::audio::vad;
use crate::control::{
    self, Command, STATE_IDLE, STATE_RECORDING, STATE_TRANSCRIBING, STATE_WAITING,
};
use crate::gui::{self, APP_ID, SettingsUi};
use crate::hotkey;
use crate::i18n::I18n;
use crate::inject;
use crate::paths;
use crate::settings::Settings;
use crate::stt::GigaamV4;
use crate::tray::{self, TrayHandle, TrayState};

const MAX_RECORDING_SECONDS: u64 = 60;
const SILENT_STOP_SECONDS: u64 = 12;
const SILENT_LEVEL: f32 = 0.006;
const MIN_RECORDING_SECONDS: f64 = 0.35;
const NOTHING_HEARD_TITLE: &str = "notify_nothing_title";

struct EngineJob {
    pcm: Vec<f32>,
    model: PathBuf,
    vocab: PathBuf,
}

enum EngineEvent {
    Loading,
    Done(Result<String, String>),
}

enum Status {
    Idle,
    Recording(Instant),
    Transcribing,
}

struct Daemon {
    app: adw::Application,
    i18n: Rc<RefCell<I18n>>,
    settings: Rc<RefCell<Settings>>,
    ui: RefCell<Option<SettingsUi>>,
    tray: Option<TrayHandle>,
    status: RefCell<Status>,
    capture: RefCell<Option<Capture>>,
    engine_tx: Sender<EngineJob>,
    state_code: Arc<AtomicU8>,
    model_ready: Cell<bool>,
    last_model_check: Cell<Instant>,
    last_tray_second: Cell<u64>,
    last_sound: Cell<Instant>,
    max_level: Cell<f32>,
}

pub fn run(i18n: I18n, settings: Settings, initial_show: bool) -> glib::ExitCode {
    if let Err(error) = adw::init() {
        eprintln!("dictate: cannot initialise libadwaita: {error}");
        return glib::ExitCode::FAILURE;
    }

    // Register the default shortcut on the first start, so dictation works
    // without opening the settings window. A binding changed in GNOME later is
    // preserved by `ensure_installed`.
    if let Err(error) = hotkey::ensure_installed(&settings.hotkey, &i18n.t("hotkey_shortcut_name"))
    {
        tracing::warn!(%error, "could not register the global shortcut");
    }

    gui::apply_appearance(settings.appearance);
    glib::set_application_name("Dictate");
    glib::set_prgname(Some("dictate"));
    gtk::Window::set_default_icon_name(APP_ID);

    let app = adw::Application::builder().application_id(APP_ID).build();
    let i18n = Rc::new(RefCell::new(i18n));
    let settings = Rc::new(RefCell::new(settings));

    let (command_tx, command_rx) = mpsc::channel::<Command>();
    let state_code = Arc::new(AtomicU8::new(STATE_IDLE));
    if let Err(error) = control::listen(command_tx.clone(), Arc::clone(&state_code)) {
        eprintln!("dictate: cannot open the control socket: {error}");
        return glib::ExitCode::FAILURE;
    }

    let labels = tray::Labels::from_i18n(&i18n.borrow());
    let tray = tray::spawn(labels, command_tx.clone());
    let tray_available = tray.is_some();

    let (engine_tx, engine_rx) = spawn_engine();

    let model_ready = model_available(&settings.borrow());

    let daemon = Rc::new(Daemon {
        app: app.clone(),
        i18n: Rc::clone(&i18n),
        settings: Rc::clone(&settings),
        ui: RefCell::new(None),
        tray,
        status: RefCell::new(Status::Idle),
        capture: RefCell::new(None),
        engine_tx,
        state_code,
        model_ready: Cell::new(model_ready),
        last_model_check: Cell::new(Instant::now()),
        last_tray_second: Cell::new(u64::MAX),
        last_sound: Cell::new(Instant::now()),
        max_level: Cell::new(0.0),
    });

    let on_language_changed: Rc<dyn Fn()> = {
        let weak = Rc::downgrade(&daemon);
        Rc::new(move || {
            if let Some(daemon) = weak.upgrade() {
                daemon.refresh_tray();
            }
        })
    };
    daemon.refresh_tray();
    inject::prepare();

    {
        let daemon = Rc::clone(&daemon);
        glib::timeout_add_local(Duration::from_millis(100), move || {
            while let Ok(command) = command_rx.try_recv() {
                daemon.handle_command(command);
            }
            while let Ok(event) = engine_rx.try_recv() {
                daemon.handle_engine(event);
            }
            daemon.tick()
        });
    }

    let first_activation = Rc::new(Cell::new(true));
    let should_show = initial_show || !tray_available;
    app.connect_activate({
        let weak = Rc::downgrade(&daemon);
        let i18n = Rc::clone(&i18n);
        let settings = Rc::clone(&settings);
        let on_language_changed = Rc::clone(&on_language_changed);
        move |app| {
            if !first_activation.replace(false) {
                return;
            }
            let Some(daemon) = weak.upgrade() else {
                return;
            };

            // Windows may only be added after GApplication::startup, so the
            // settings UI is built on the first activation.
            let ui = gui::build(
                app,
                Rc::clone(&i18n),
                Rc::clone(&settings),
                Rc::clone(&on_language_changed),
            );
            *daemon.ui.borrow_mut() = Some(ui);
            daemon.refresh_tray();
            if should_show {
                daemon.show_settings();
            }
        }
    });

    // A hidden window keeps the GTK application alive even without a tray
    // host; hold() also covers the short gap before the window is realized.
    let _hold = app.hold();
    let code = app.run_with_args(&["dictate"]);

    if let Some(capture) = daemon.capture.borrow_mut().take() {
        drop(capture);
    }
    control::remove_socket();
    code
}

fn spawn_engine() -> (Sender<EngineJob>, Receiver<EngineEvent>) {
    let (job_tx, job_rx) = mpsc::channel::<EngineJob>();
    let (event_tx, event_rx) = mpsc::channel::<EngineEvent>();

    std::thread::spawn(move || {
        let mut engine: Option<(PathBuf, PathBuf, GigaamV4)> = None;

        while let Ok(job) = job_rx.recv() {
            let _ = event_tx.send(EngineEvent::Loading);

            let needs_load = engine
                .as_ref()
                .map(|(model, vocab, _)| model != &job.model || vocab != &job.vocab)
                .unwrap_or(true);

            if needs_load {
                match GigaamV4::load(&job.model, &job.vocab) {
                    Ok(loaded) => {
                        engine = Some((job.model.clone(), job.vocab.clone(), loaded));
                    }
                    Err(error) => {
                        let _ = event_tx.send(EngineEvent::Done(Err(error.to_string())));
                        continue;
                    }
                }
            }

            let result = engine
                .as_mut()
                .expect("engine was loaded above")
                .2
                .transcribe_with_stats(&job.pcm)
                .map(|(text, _)| text.trim().to_string())
                .map_err(|error| error.to_string());
            let _ = event_tx.send(EngineEvent::Done(result));
        }
    });

    (job_tx, event_rx)
}

impl Daemon {
    fn refresh_tray(&self) {
        let ready = self.model_ready.get();
        let (state, elapsed, code) = match &*self.status.borrow() {
            Status::Idle if !ready => (TrayState::Waiting, String::new(), STATE_WAITING),
            Status::Idle => (TrayState::Idle, String::new(), STATE_IDLE),
            Status::Recording(start) => (
                TrayState::Recording,
                format_elapsed(start.elapsed()),
                STATE_RECORDING,
            ),
            Status::Transcribing => (TrayState::Transcribing, String::new(), STATE_TRANSCRIBING),
        };
        self.state_code.store(code, Ordering::Relaxed);

        let Some(tray) = &self.tray else {
            return;
        };
        let labels = tray::Labels::from_i18n(&self.i18n.borrow());
        tray::update(tray, labels, state, elapsed);
    }

    fn set_status(&self, status: Status) {
        *self.status.borrow_mut() = status;
        self.refresh_tray();
    }

    fn show_settings(&self) {
        if let Some(ui) = &*self.ui.borrow() {
            ui.present();
        }
    }

    fn notify(&self, title: &str, body: &str) {
        let notification = gio::Notification::new(title);
        notification.set_body(Some(body));
        self.app.send_notification(Some("dictate"), &notification);
    }

    fn notify_error(&self, title_key: &str, body_key: &str, detail: &str) {
        let i18n = self.i18n.borrow();
        self.notify(
            &i18n.t(title_key),
            &i18n.tf(body_key, &[("error", detail.to_string())]),
        );
    }

    fn notify_paste_error(&self, detail: &str) {
        let i18n = self.i18n.borrow();
        let shortcut = self.settings.borrow().paste_shortcut.label().to_string();
        self.notify(
            &i18n.t("notify_paste_title"),
            &i18n.tf(
                "notify_paste_body",
                &[("error", detail.to_string()), ("shortcut", shortcut)],
            ),
        );
    }

    fn notify_nothing_heard(&self) {
        let i18n = self.i18n.borrow();
        self.notify(&i18n.t(NOTHING_HEARD_TITLE), &i18n.t("notify_nothing_body"));
    }

    fn start_recording(self: &Rc<Self>) {
        enum Action {
            Start,
            Ignore,
            Busy,
        }

        let action = match &*self.status.borrow() {
            Status::Recording(_) => Action::Ignore,
            Status::Transcribing => Action::Busy,
            Status::Idle => Action::Start,
        };

        match action {
            Action::Ignore => return,
            Action::Busy => {
                let i18n = self.i18n.borrow();
                self.notify(&i18n.t("notify_busy_title"), &i18n.t("notify_busy_body"));
                return;
            }
            Action::Start => {}
        }

        let custom_dir = self.settings.borrow().model_dir();
        if !paths::model_ready(custom_dir.as_deref()) {
            self.model_ready.set(false);
            self.refresh_tray();
            let i18n = self.i18n.borrow();
            self.notify(
                &i18n.t("notify_model_missing_title"),
                &i18n.t("notify_model_missing_body"),
            );
            drop(i18n);
            self.show_settings();
            return;
        }

        let device = std::env::var("DICTATE_SOURCE").ok();
        tracing::debug!(?device, "starting microphone capture");
        match Capture::start(device.as_deref()) {
            Ok(capture) => {
                *self.capture.borrow_mut() = Some(capture);
                self.max_level.set(0.0);
                self.last_sound.set(Instant::now());
                self.last_tray_second.set(u64::MAX);
                self.set_status(Status::Recording(Instant::now()));
            }
            Err(error) => {
                self.notify_error(
                    "notify_audio_title",
                    "notify_audio_body",
                    &error.to_string(),
                );
            }
        }
    }

    fn stop_recording(self: &Rc<Self>) {
        let Some(capture) = self.capture.borrow_mut().take() else {
            return;
        };
        let elapsed = capture.elapsed_secs();
        self.set_status(Status::Transcribing);

        let samples = capture.stop();
        if elapsed < MIN_RECORDING_SECONDS || samples.is_empty() {
            self.notify_nothing_heard();
            self.set_status(Status::Idle);
            return;
        }

        let trimmed = vad::trim_silence(&samples);
        tracing::debug!(
            elapsed,
            captured = samples.len(),
            trimmed = trimmed.len(),
            peak_level = self.max_level.get(),
            "recording stopped"
        );
        if trimmed.is_empty() {
            self.notify_nothing_heard();
            self.set_status(Status::Idle);
            return;
        }

        let custom_dir = self.settings.borrow().model_dir();
        if !paths::model_ready(custom_dir.as_deref()) {
            self.model_ready.set(false);
            let i18n = self.i18n.borrow();
            self.notify(
                &i18n.t("notify_model_missing_title"),
                &i18n.t("notify_model_missing_body"),
            );
            drop(i18n);
            self.set_status(Status::Idle);
            self.show_settings();
            return;
        }

        let files =
            match paths::resolve_model(&self.i18n.borrow(), None, None, custom_dir.as_deref()) {
                Ok(files) => files,
                Err(error) => {
                    self.model_ready.set(false);
                    self.notify_error(
                        "notify_engine_title",
                        "notify_engine_body",
                        &error.to_string(),
                    );
                    self.set_status(Status::Idle);
                    self.show_settings();
                    return;
                }
            };

        if self
            .engine_tx
            .send(EngineJob {
                pcm: trimmed,
                model: files.0,
                vocab: files.1,
            })
            .is_err()
        {
            self.notify_error(
                "notify_engine_title",
                "notify_engine_body",
                "the recognition worker is not running",
            );
            self.set_status(Status::Idle);
        }
    }

    fn handle_engine(self: &Rc<Self>, event: EngineEvent) {
        match event {
            EngineEvent::Loading => {
                if !matches!(*self.status.borrow(), Status::Transcribing) {
                    self.set_status(Status::Transcribing);
                }
            }
            EngineEvent::Done(Ok(text)) => {
                tracing::debug!(characters = text.chars().count(), text = %text, "recognition finished");
                if text.is_empty() {
                    self.notify_nothing_heard();
                    self.set_status(Status::Idle);
                } else {
                    self.inject_text(text);
                }
            }
            EngineEvent::Done(Err(error)) => {
                tracing::debug!(%error, "recognition failed");
                self.notify_error("notify_engine_title", "notify_engine_body", &error);
                self.set_status(Status::Idle);
            }
        }
    }

    fn inject_text(self: &Rc<Self>, text: String) {
        let Some(display) = gtk::gdk::Display::default() else {
            self.notify_paste_error("no display is available");
            self.set_status(Status::Idle);
            return;
        };

        let shortcut = self.settings.borrow().paste_shortcut;
        let weak = Rc::downgrade(self);
        let done: Rc<dyn Fn(Result<(), String>)> = Rc::new(move |result| {
            let Some(daemon) = weak.upgrade() else {
                return;
            };
            if let Err(error) = result {
                daemon.notify_paste_error(&error);
            }
            daemon.set_status(Status::Idle);
        });

        inject::paste_text(&display, text, shortcut, done);

        // Clipboard reads are asynchronous. If a desktop never answers, the
        // tray must not stay stuck on "recognizing" forever.
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_secs(4), move || {
            if let Some(daemon) = weak.upgrade() {
                if matches!(*daemon.status.borrow(), Status::Transcribing) {
                    daemon.set_status(Status::Idle);
                }
            }
        });
    }

    fn handle_command(self: &Rc<Self>, command: Command) {
        match command {
            Command::Toggle => {
                let recording = matches!(*self.status.borrow(), Status::Recording(_));
                if recording {
                    self.stop_recording();
                } else {
                    self.start_recording();
                }
            }
            Command::Start => self.start_recording(),
            Command::Stop => self.stop_recording(),
            Command::Settings => self.show_settings(),
            Command::Quit => {
                if let Some(capture) = self.capture.borrow_mut().take() {
                    drop(capture);
                }
                self.app.quit();
            }
            Command::Status | Command::Ping => {}
        }
    }

    fn tick(self: &Rc<Self>) -> glib::ControlFlow {
        // The settings window downloads the model in another thread. Polling
        // once a second keeps the tray in sync without a callback per row.
        if self.last_model_check.get().elapsed() >= Duration::from_secs(1) {
            self.last_model_check.set(Instant::now());
            let ready = model_available(&self.settings.borrow());
            if ready != self.model_ready.get() {
                self.model_ready.set(ready);
                self.refresh_tray();
            }
        }

        if matches!(*self.status.borrow(), Status::Transcribing) {
            if let Some(tray) = &self.tray {
                tray::spin(tray);
            }
        }

        let (elapsed_seconds, should_stop, silent) = {
            let status = self.status.borrow();
            let Status::Recording(start) = &*status else {
                return glib::ControlFlow::Continue;
            };

            let elapsed = start.elapsed();
            if let Some(capture) = &*self.capture.borrow() {
                let level = capture.level();
                self.max_level.set(self.max_level.get().max(level));
                // Track the last moment sound was heard rather than the peak
                // of the whole recording: otherwise speech at the beginning
                // keeps a recording alive forever after the user stops talking.
                if level >= SILENT_LEVEL {
                    self.last_sound.set(Instant::now());
                }
            }

            let silent =
                self.last_sound.get().elapsed() >= Duration::from_secs(SILENT_STOP_SECONDS);
            let should_stop = elapsed >= Duration::from_secs(MAX_RECORDING_SECONDS) || silent;
            (elapsed.as_secs(), should_stop, silent)
        };

        if elapsed_seconds != self.last_tray_second.get() {
            self.last_tray_second.set(elapsed_seconds);
            self.refresh_tray();
        }

        if should_stop {
            tracing::debug!(silent, "stopping the recording automatically");
            // Stop through the normal path so the VAD message is shown once.
            self.stop_recording();
        }

        glib::ControlFlow::Continue
    }
}

fn model_available(settings: &Settings) -> bool {
    paths::model_ready(settings.model_dir().as_deref())
}

fn format_elapsed(elapsed: Duration) -> String {
    let total = elapsed.as_secs();
    format!("{}:{:02}", total / 60, total % 60)
}
