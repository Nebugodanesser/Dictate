//! StatusNotifierItem tray icon and menu.

use std::sync::mpsc::Sender;

use ksni::blocking::{Handle, TrayMethods};

pub type TrayHandle = Handle<Tray>;
use ksni::{MenuItem, ToolTip};

use crate::control::Command;
use crate::i18n::I18n;

const APP_ICON: &str = "io.github.nebugodanesser.Dictate";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayState {
    Waiting,
    Idle,
    Recording,
    Transcribing,
    Error,
}

#[derive(Clone)]
pub struct Labels {
    pub waiting: String,
    pub ready: String,
    pub recording: String,
    pub transcribing: String,
    pub error: String,
    pub record: String,
    pub stop: String,
    pub settings: String,
    pub quit: String,
    pub tooltip_idle: String,
    pub tooltip_recording: String,
    pub tooltip_waiting: String,
}

impl Labels {
    pub fn from_i18n(i18n: &I18n) -> Self {
        Self {
            waiting: i18n.t("tray_waiting"),
            ready: i18n.t("tray_ready"),
            recording: i18n.t("tray_recording"),
            transcribing: i18n.t("tray_transcribing"),
            error: i18n.t("tray_error"),
            record: i18n.t("tray_record"),
            stop: i18n.t("tray_stop"),
            settings: i18n.t("tray_settings"),
            quit: i18n.t("tray_quit"),
            tooltip_idle: i18n.t("tray_tooltip_idle"),
            tooltip_recording: i18n.t("tray_tooltip_recording"),
            tooltip_waiting: i18n.t("tray_tooltip_waiting"),
        }
    }

    fn recording_text(&self, elapsed: &str) -> String {
        self.recording.replace("{time}", elapsed)
    }

    fn tooltip_text(&self, elapsed: &str) -> String {
        self.tooltip_recording.replace("{time}", elapsed)
    }
}

pub struct Tray {
    pub labels: Labels,
    pub state: TrayState,
    pub elapsed: String,
    tx: Sender<Command>,
}

impl Tray {
    fn title_text(&self) -> String {
        match self.state {
            TrayState::Waiting => self.labels.waiting.clone(),
            TrayState::Idle => self.labels.ready.clone(),
            TrayState::Recording => self.labels.recording_text(&self.elapsed),
            TrayState::Transcribing => self.labels.transcribing.clone(),
            TrayState::Error => self.labels.error.clone(),
        }
    }

    fn icon(&self) -> &'static str {
        match self.state {
            TrayState::Waiting => "folder-download-symbolic",
            TrayState::Idle => APP_ICON,
            TrayState::Recording => "media-record-symbolic",
            TrayState::Transcribing => "emblem-synchronizing-symbolic",
            TrayState::Error => "dialog-error-symbolic",
        }
    }
}

impl ksni::Tray for Tray {
    const MENU_ON_ACTIVATE: bool = false;

    fn id(&self) -> String {
        "dictate".to_string()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::ApplicationStatus
    }

    fn title(&self) -> String {
        self.title_text()
    }

    fn status(&self) -> ksni::Status {
        match self.state {
            TrayState::Recording => ksni::Status::NeedsAttention,
            _ => ksni::Status::Active,
        }
    }

    fn icon_name(&self) -> String {
        self.icon().to_string()
    }

    fn attention_icon_name(&self) -> String {
        APP_ICON.to_string()
    }

    fn tool_tip(&self) -> ToolTip {
        let description = match self.state {
            TrayState::Waiting => self.labels.tooltip_waiting.clone(),
            TrayState::Idle => self.labels.tooltip_idle.clone(),
            TrayState::Recording => self.labels.tooltip_text(&self.elapsed),
            TrayState::Transcribing => self.labels.transcribing.clone(),
            TrayState::Error => self.labels.error.clone(),
        };
        ToolTip {
            icon_name: self.icon().to_string(),
            title: self.labels.ready.clone(),
            description,
            ..Default::default()
        }
    }

    fn x_ayatana_label(&self) -> String {
        if self.state == TrayState::Recording {
            self.elapsed.clone()
        } else {
            String::new()
        }
    }

    fn x_ayatana_label_guide(&self) -> String {
        "00:00".to_string()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let command = if self.state == TrayState::Waiting {
            Command::Settings
        } else {
            Command::Toggle
        };
        let _ = self.tx.send(command);
    }

    fn secondary_activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.send(Command::Settings);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items = Vec::new();

        items.push(
            ksni::menu::StandardItem {
                label: self.title_text(),
                enabled: false,
                icon_name: self.icon().to_string(),
                ..Default::default()
            }
            .into(),
        );

        match self.state {
            TrayState::Recording => {
                items.push(
                    ksni::menu::StandardItem {
                        label: self.labels.stop.clone(),
                        icon_name: "media-playback-stop-symbolic".to_string(),
                        activate: Box::new(|tray: &mut Self| {
                            let _ = tray.tx.send(Command::Stop);
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            TrayState::Waiting | TrayState::Transcribing => {}
            TrayState::Idle | TrayState::Error => {
                items.push(
                    ksni::menu::StandardItem {
                        label: self.labels.record.clone(),
                        icon_name: "media-record-symbolic".to_string(),
                        activate: Box::new(|tray: &mut Self| {
                            let _ = tray.tx.send(Command::Start);
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }
        }

        items.push(MenuItem::Separator);
        items.push(
            ksni::menu::StandardItem {
                label: self.labels.settings.clone(),
                icon_name: "preferences-system-symbolic".to_string(),
                activate: Box::new(|tray: &mut Self| {
                    let _ = tray.tx.send(Command::Settings);
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);
        items.push(
            ksni::menu::StandardItem {
                label: self.labels.quit.clone(),
                icon_name: "application-exit-symbolic".to_string(),
                activate: Box::new(|tray: &mut Self| {
                    let _ = tray.tx.send(Command::Quit);
                }),
                ..Default::default()
            }
            .into(),
        );

        items
    }
}

pub fn spawn(labels: Labels, tx: Sender<Command>) -> Option<TrayHandle> {
    let tray = Tray {
        labels,
        state: TrayState::Idle,
        elapsed: "0:00".to_string(),
        tx,
    };
    match tray.assume_sni_available(true).spawn() {
        Ok(handle) => Some(handle),
        Err(error) => {
            eprintln!("dictate: tray icon is unavailable: {error}");
            None
        }
    }
}

pub fn update(handle: &TrayHandle, labels: Labels, state: TrayState, elapsed: String) {
    handle.update(move |tray| {
        tray.labels = labels;
        tray.state = state;
        tray.elapsed = elapsed;
    });
}
