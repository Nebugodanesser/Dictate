//! StatusNotifierItem tray icon and menu.

use std::sync::OnceLock;
use std::sync::mpsc::Sender;

use ksni::blocking::{Handle, TrayMethods};

pub type TrayHandle = Handle<Tray>;
use ksni::{MenuItem, ToolTip};

use crate::control::Command;
use crate::i18n::I18n;

const APP_ICON: &str = "io.github.nebugodanesser.Dictate";

/// Frames in one full turn of the "recognizing" spinner.
const SPINNER_FRAMES: u8 = 12;
/// Length of the visible arc. The rest of the circle is the gap that makes the
/// rotation readable at panel-icon size.
const SPINNER_SWEEP: f64 = std::f64::consts::PI * 1.5;
/// Opacity of the trailing end of the arc relative to its head.
const SPINNER_TAPER: f64 = 0.6;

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
    spinner_frame: u8,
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
        match self.state {
            // GNOME's appindicator host prefers a non-empty icon name over a
            // pixmap, so states drawn as pixmaps must leave the name empty.
            TrayState::Idle | TrayState::Transcribing => String::new(),
            _ => self.icon().to_string(),
        }
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        match self.state {
            TrayState::Idle => app_icons(),
            TrayState::Transcribing => spinner_icons(self.spinner_frame),
            _ => Vec::new(),
        }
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
            title: self.title_text(),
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
        spinner_frame: 0,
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

/// Advance the "recognizing" spinner by one frame.
///
/// Called from the daemon's 100 ms tick, so a full turn takes 1.2 seconds.
pub fn spin(handle: &TrayHandle) {
    handle.update(|tray| {
        if tray.state == TrayState::Transcribing {
            tray.spinner_frame = (tray.spinner_frame + 1) % SPINNER_FRAMES;
        }
    });
}

/// Return the spinner at the requested angle in the panel sizes used by
/// GNOME Shell. Generating all frames once keeps the animation cheap.
fn spinner_icons(frame: u8) -> Vec<ksni::Icon> {
    static ICONS: OnceLock<Vec<Vec<ksni::Icon>>> = OnceLock::new();

    let frames = ICONS.get_or_init(|| {
        (0..SPINNER_FRAMES)
            .map(|frame| {
                [16, 32, 64]
                    .into_iter()
                    .map(|size| spinner_icon(size, frame))
                    .collect()
            })
            .collect()
    });
    frames[frame as usize % SPINNER_FRAMES as usize].clone()
}

fn spinner_icon(size: i32, frame: u8) -> ksni::Icon {
    const SAMPLES: i32 = 4;

    let center = size as f64 / 2.0;
    let radius = size as f64 * 0.29;
    let half_width = size as f64 * 0.06;
    let head =
        -std::f64::consts::FRAC_PI_2 + std::f64::consts::TAU * frame as f64 / SPINNER_FRAMES as f64;
    let tail = head - SPINNER_SWEEP;
    let head_x = center + radius * head.cos();
    let head_y = center + radius * head.sin();
    let tail_x = center + radius * tail.cos();
    let tail_y = center + radius * tail.sin();
    let half_width_squared = half_width * half_width;
    let mut data = vec![0u8; (size * size * 4) as usize];

    for y in 0..size {
        for x in 0..size {
            let pixel_x = x as f64 + 0.5;
            let pixel_y = y as f64 + 0.5;
            let distance = ((pixel_x - center).powi(2) + (pixel_y - center).powi(2)).sqrt();
            // Skip pixels that are too far away to touch the arc or its caps.
            if (distance - radius).abs() > half_width + 1.0 {
                continue;
            }

            let mut alpha = 0.0;
            for sample_row in 0..SAMPLES {
                for sample_column in 0..SAMPLES {
                    let sample_x = x as f64 + (sample_column as f64 + 0.5) / SAMPLES as f64;
                    let sample_y = y as f64 + (sample_row as f64 + 0.5) / SAMPLES as f64;

                    let from_head = (sample_x - head_x).powi(2) + (sample_y - head_y).powi(2);
                    if from_head <= half_width_squared {
                        alpha += 1.0;
                        continue;
                    }
                    let from_tail = (sample_x - tail_x).powi(2) + (sample_y - tail_y).powi(2);
                    if from_tail <= half_width_squared {
                        alpha += 1.0 - SPINNER_TAPER;
                        continue;
                    }

                    let dx = sample_x - center;
                    let dy = sample_y - center;
                    let distance = (dx * dx + dy * dy).sqrt();
                    if (distance - radius).abs() > half_width {
                        continue;
                    }
                    let delta = (head - dy.atan2(dx)).rem_euclid(std::f64::consts::TAU);
                    if delta <= SPINNER_SWEEP {
                        alpha += 1.0 - SPINNER_TAPER * (delta / SPINNER_SWEEP);
                    }
                }
            }

            let alpha = (alpha / (SAMPLES * SAMPLES) as f64 * 255.0)
                .round()
                .clamp(0.0, 255.0) as u8;
            if alpha > 0 {
                let offset = ((y * size + x) * 4) as usize;
                // StatusNotifierItem pixmaps are ARGB32 in network byte order.
                data[offset] = alpha;
                data[offset + 1] = 255;
                data[offset + 2] = 255;
                data[offset + 3] = 255;
            }
        }
    }

    ksni::Icon {
        width: size,
        height: size,
        data,
    }
}

/// Panel sizes rendered for the application icon. Hosts pick the entry that
/// matches their panel scale (GNOME uses 16 px at 1x and 32 px at 2x).
const APP_ICON_SIZES: [i32; 6] = [16, 22, 24, 32, 48, 64];

/// The bundled application icon, rasterized into pixmaps at startup. GNOME's
/// AppIndicator extension does not clear a previous pixmap when an item
/// switches back to a named icon
/// (ubuntu/gnome-shell-extension-appindicator#468), so the idle state is
/// supplied as a pixmap as well.
const APP_ICON_SVG: &[u8] =
    include_bytes!("../assets/icons/scalable/apps/io.github.nebugodanesser.Dictate.svg");

fn app_icons() -> Vec<ksni::Icon> {
    static ICONS: OnceLock<Vec<ksni::Icon>> = OnceLock::new();
    ICONS
        .get_or_init(|| {
            let tree = resvg::usvg::Tree::from_data(APP_ICON_SVG, &resvg::usvg::Options::default())
                .expect("the bundled application icon is valid SVG");
            APP_ICON_SIZES
                .into_iter()
                .map(|size| app_icon(size, &tree))
                .collect()
        })
        .clone()
}

fn app_icon(size: i32, tree: &resvg::usvg::Tree) -> ksni::Icon {
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size as u32, size as u32)
        .expect("panel icon sizes are positive");
    let scale = size as f32 / tree.size().width();
    resvg::render(
        tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );

    let mut data = vec![0u8; (size * size * 4) as usize];
    for (source, target) in pixmap.data().chunks_exact(4).zip(data.chunks_exact_mut(4)) {
        let alpha = source[3];
        target[0] = alpha;
        if alpha > 0 {
            // tiny-skia stores premultiplied RGBA, while StatusNotifierItem
            // expects straight ARGB32 in network byte order.
            target[1] = unpremultiply(source[0], alpha);
            target[2] = unpremultiply(source[1], alpha);
            target[3] = unpremultiply(source[2], alpha);
        }
    }

    ksni::Icon {
        width: size,
        height: size,
        data,
    }
}

fn unpremultiply(channel: u8, alpha: u8) -> u8 {
    (u16::from(channel) * 255 / u16::from(alpha)).min(255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visible_bounds(icon: &ksni::Icon) -> (i32, i32, i32, i32) {
        let mut min_x = icon.width;
        let mut min_y = icon.height;
        let mut max_x = -1;
        let mut max_y = -1;
        for y in 0..icon.height {
            for x in 0..icon.width {
                let alpha = icon.data[((y * icon.width + x) * 4) as usize];
                if alpha > 0 {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }
        (min_x, min_y, max_x, max_y)
    }

    #[test]
    fn spinner_provides_panel_sizes_with_argb_data() {
        let icons = spinner_icons(0);
        assert_eq!(
            icons
                .iter()
                .map(|icon| (icon.width, icon.height))
                .collect::<Vec<_>>(),
            vec![(16, 16), (32, 32), (64, 64)]
        );
        for icon in icons {
            assert_eq!(icon.data.len(), (icon.width * icon.height * 4) as usize);
        }
    }

    #[test]
    fn spinner_is_smaller_than_the_slot_and_centered() {
        let icon = &spinner_icons(0)[0];
        let (min_x, min_y, max_x, max_y) = visible_bounds(icon);
        assert!(min_x >= 2 && min_y >= 2);
        assert!(max_x <= icon.width - 3 && max_y <= icon.height - 3);
        let center_x = (min_x + max_x + 1) as f32 / 2.0;
        let center_y = (min_y + max_y + 1) as f32 / 2.0;
        assert!((center_x - icon.width as f32 / 2.0).abs() <= 1.0);
        assert!((center_y - icon.height as f32 / 2.0).abs() <= 1.0);
    }

    #[test]
    fn spinner_rotates_and_fades_between_frames() {
        let first = &spinner_icons(0)[1];
        let next = &spinner_icons(1)[1];
        assert_ne!(first.data, next.data);

        let alphas: Vec<u8> = first
            .data
            .chunks_exact(4)
            .map(|pixel| pixel[0])
            .filter(|alpha| *alpha > 0)
            .collect();
        assert!(alphas.contains(&255));
        assert!(alphas.iter().any(|alpha| *alpha < 255));
        assert!(
            first
                .data
                .chunks_exact(4)
                .filter(|pixel| pixel[0] > 0)
                .all(|pixel| pixel[1..] == [255, 255, 255])
        );
    }

    #[test]
    fn app_icon_is_rendered_as_yellow_pixmaps() {
        let icons = app_icons();
        assert_eq!(
            icons
                .iter()
                .map(|icon| (icon.width, icon.height))
                .collect::<Vec<_>>(),
            APP_ICON_SIZES
                .into_iter()
                .map(|size| (size, size))
                .collect::<Vec<_>>()
        );
        for icon in icons {
            assert_eq!(icon.data.len(), (icon.width * icon.height * 4) as usize);

            // The corner lies outside the rounded square and stays transparent.
            assert_eq!(icon.data[0], 0);

            // The microphone in the middle is dark.
            let center = icon.data.len() / 2 / 4 * 4;
            let center_pixel = &icon.data[center..center + 4];
            assert!(
                center_pixel[1..].iter().all(|channel| *channel < 80),
                "center pixel: {center_pixel:?}"
            );

            // The area between the rounded border and the microphone is yellow.
            let offset = (((icon.height / 4) * icon.width + icon.width / 8) * 4) as usize;
            let pixel = &icon.data[offset..offset + 4];
            assert_eq!(pixel[0], 255, "pixel: {pixel:?}");
            assert!(
                pixel[1] > 180 && pixel[2] > 120 && pixel[3] < 120,
                "pixel: {pixel:?}"
            );
        }
    }
}
