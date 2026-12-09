//! First-run model setup and settings window.
//!
//! The application lives in the tray; this window is shown when the user opens
//! Dictate from the menu and is also where the model folder is chosen.
//! Downloads run on a worker thread and report progress back to the GTK main
//! loop. Switching the language updates the window and the tray immediately.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::channel;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::hotkey;
use crate::i18n::I18n;
use crate::model::{self, DownloadEvent, ModelFiles};
use crate::paths;
use crate::settings::{Appearance, Language, PasteShortcut, Settings};

pub const APP_ID: &str = "io.github.nebugodanesser.Dictate";

/// The reusable settings window.
pub struct SettingsUi {
    window: adw::ApplicationWindow,
    refresh_from_disk: Rc<dyn Fn()>,
    refresh_hotkey: Rc<dyn Fn()>,
}

impl SettingsUi {
    /// Show the window and pick up a model that may have appeared on disk, and
    /// a shortcut that may have changed in GNOME Settings in the meantime.
    pub fn present(&self) {
        (self.refresh_from_disk)();
        (self.refresh_hotkey)();
        self.window.present();
    }
}

enum WorkerEvent {
    Progress(DownloadEvent),
    Done(Result<ModelFiles, String>),
}

#[derive(Clone)]
enum ModelStatus {
    Ready,
    Missing,
    Verifying(String),
    Downloading {
        name: String,
        total: u64,
    },
    Progress {
        name: String,
        downloaded: u64,
        total: u64,
    },
}

/// True when a graphical session is available. Headless CLI runs must not try
/// to open a window.
pub fn is_available() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some()
}

/// Build the settings window once. The tray process keeps it hidden until the
/// user opens it.
pub fn build(
    app: &adw::Application,
    i18n: Rc<RefCell<I18n>>,
    settings: Rc<RefCell<Settings>>,
    on_language_changed: Rc<dyn Fn()>,
) -> SettingsUi {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(i18n.borrow().t("settings_title"))
        .default_width(560)
        .default_height(680)
        .build();

    let header = adw::HeaderBar::new();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);

    let page = adw::PreferencesPage::new();

    let model_group = adw::PreferencesGroup::builder()
        .title(i18n.borrow().t("settings_model_group"))
        .description(i18n.borrow().t("settings_folder_hint"))
        .build();

    let status_row = adw::ActionRow::builder()
        .title(i18n.borrow().t("settings_model_missing"))
        .build();
    let status_icon = gtk::Image::from_icon_name("folder-download-symbolic");
    status_row.add_prefix(&status_icon);

    // The whole row opens the folder chooser; a lone "Choose Folder" button
    // under the row looked detached. The download button is the row suffix.
    let download_button = gtk::Button::with_label(&i18n.borrow().t("settings_download"));
    download_button.add_css_class("suggested-action");
    download_button.set_valign(gtk::Align::Center);

    let chevron = gtk::Image::from_icon_name("go-next-symbolic");
    chevron.add_css_class("dim-label");
    chevron.set_margin_start(4);

    status_row.set_activatable(true);
    status_row.set_tooltip_text(Some(&i18n.borrow().t("settings_choose_folder")));
    status_row.add_suffix(&download_button);
    status_row.add_suffix(&chevron);

    // Progress replaces the download button inside the same card, so the
    // window does not have to grow (and scroll) while the model downloads.
    let progress_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    progress_box.set_margin_start(12);
    progress_box.set_margin_end(12);
    progress_box.set_margin_top(10);
    progress_box.set_margin_bottom(14);
    progress_box.set_visible(false);

    let progress_label = gtk::Label::new(None);
    progress_label.set_xalign(0.0);
    progress_label.set_wrap(true);
    progress_label.add_css_class("dim-label");

    let progress_bar = gtk::ProgressBar::new();
    progress_bar.set_show_text(false);

    progress_box.append(&progress_label);
    progress_box.append(&progress_bar);

    model_group.add(&status_row);
    model_group.add(&progress_box);
    page.add(&model_group);

    let language_group = adw::PreferencesGroup::builder()
        .title(i18n.borrow().t("settings_language_group"))
        .description(i18n.borrow().t("settings_language_hint"))
        .build();
    let appearance_row = adw::ComboRow::builder()
        .title(i18n.borrow().t("settings_appearance"))
        .build();
    appearance_row.add_prefix(&gtk::Image::from_icon_name(
        "applications-graphics-symbolic",
    ));
    set_appearance_model(
        &appearance_row,
        &i18n.borrow(),
        settings.borrow().appearance,
    );
    let language_row = adw::ComboRow::builder()
        .title(i18n.borrow().t("settings_language"))
        .build();
    language_row.add_prefix(&gtk::Image::from_icon_name(
        "preferences-desktop-locale-symbolic",
    ));
    set_language_model(&language_row, &i18n.borrow(), settings.borrow().language);
    language_group.add(&appearance_row);
    language_group.add(&language_row);
    page.add(&language_group);

    let dictation_group = adw::PreferencesGroup::builder()
        .title(i18n.borrow().t("settings_dictation_group"))
        .description(i18n.borrow().t("settings_dictation_hint"))
        .build();

    // The row both records a new key combination and, through the suffix
    // button, (re)registers the current one as a GNOME custom shortcut.
    let hotkey_row = adw::ActionRow::builder()
        .title(i18n.borrow().t("settings_hotkey"))
        .build();
    hotkey_row.add_prefix(&gtk::Image::from_icon_name(
        "preferences-desktop-keyboard-shortcuts-symbolic",
    ));
    hotkey_row.set_activatable(true);
    hotkey_row.set_tooltip_text(Some(&i18n.borrow().t("settings_hotkey_press")));

    let hotkey_button = gtk::Button::with_label(&i18n.borrow().t("settings_hotkey_apply"));
    hotkey_button.add_css_class("flat");
    hotkey_button.set_valign(gtk::Align::Center);

    let hotkey_chevron = gtk::Image::from_icon_name("go-next-symbolic");
    hotkey_chevron.add_css_class("dim-label");
    hotkey_chevron.set_margin_start(4);

    hotkey_row.add_suffix(&hotkey_button);
    hotkey_row.add_suffix(&hotkey_chevron);

    let paste_row = adw::ComboRow::builder()
        .title(i18n.borrow().t("settings_paste_shortcut"))
        .build();
    paste_row.add_prefix(&gtk::Image::from_icon_name("input-keyboard-symbolic"));
    set_paste_model(&paste_row, &i18n.borrow(), settings.borrow().paste_shortcut);
    dictation_group.add(&hotkey_row);
    dictation_group.add(&paste_row);
    page.add(&dictation_group);

    let toast_overlay = adw::ToastOverlay::new();
    toast_overlay.set_child(Some(&toolbar));
    toolbar.set_content(Some(&page));
    window.set_content(Some(&toast_overlay));

    let status = Rc::new(RefCell::new(ModelStatus::Missing));

    // Repaint the status row from the current status and language. Called by
    // download events and by retranslate, so a language switch during a
    // download keeps the progress text correct.
    let render_status: Rc<dyn Fn()> = {
        let i18n = Rc::clone(&i18n);
        let settings = Rc::clone(&settings);
        let status = Rc::clone(&status);
        let status_row = status_row.clone();
        let status_icon = status_icon.clone();
        let progress_box = progress_box.clone();
        let progress_label = progress_label.clone();
        let progress_bar = progress_bar.clone();
        let download_button = download_button.clone();

        Rc::new(move || {
            let i18n = i18n.borrow();
            let status = status.borrow().clone();
            let custom = settings.borrow().model_dir();
            let selected = custom.clone().unwrap_or_else(paths::default_model_dir);
            let dir = paths::installed_model_dir(custom.as_deref()).unwrap_or(selected);
            let busy = matches!(
                status,
                ModelStatus::Verifying(_)
                    | ModelStatus::Downloading { .. }
                    | ModelStatus::Progress { .. }
            );

            progress_box.set_visible(busy);
            status_row.set_activatable(!busy);
            download_button.set_visible(!busy && !matches!(status, ModelStatus::Ready));
            status_row.set_subtitle(&dir.display().to_string());

            match status {
                ModelStatus::Ready => {
                    status_row.set_title(&i18n.t("settings_model_ready"));
                    status_icon.set_icon_name(Some("emblem-ok-symbolic"));
                }
                ModelStatus::Missing => {
                    status_row.set_title(&i18n.t("settings_model_missing"));
                    status_icon.set_icon_name(Some("folder-download-symbolic"));
                }
                ModelStatus::Verifying(name) => {
                    status_row.set_title(&i18n.t("settings_verifying_title"));
                    status_icon.set_icon_name(Some("folder-download-symbolic"));
                    progress_label.set_text(&i18n.tf("settings_verifying", &[("name", name)]));
                    progress_bar.set_fraction(0.0);
                }
                ModelStatus::Downloading { name, total } => {
                    status_row.set_title(&i18n.t("settings_downloading"));
                    status_icon.set_icon_name(Some("folder-download-symbolic"));
                    progress_label.set_text(&i18n.tf(
                        "settings_downloading_start",
                        &[("name", name), ("size", human_size(total))],
                    ));
                    progress_bar.set_fraction(0.0);
                }
                ModelStatus::Progress {
                    name,
                    downloaded,
                    total,
                } => {
                    let fraction = if total > 0 {
                        downloaded as f64 / total as f64
                    } else {
                        0.0
                    };
                    let percent = (fraction * 100.0).round() as u64;
                    progress_bar.set_fraction(fraction.clamp(0.0, 1.0));
                    progress_label.set_text(&i18n.tf(
                        "settings_download_progress",
                        &[
                            ("name", name),
                            ("downloaded", mib(downloaded)),
                            ("total", mib(total)),
                            ("percent", percent.to_string()),
                        ],
                    ));
                    status_icon.set_icon_name(Some("folder-download-symbolic"));
                }
            }
        })
    };

    let refresh_from_disk: Rc<dyn Fn()> = {
        let settings = Rc::clone(&settings);
        let status = Rc::clone(&status);
        let render_status = Rc::clone(&render_status);

        Rc::new(move || {
            let ready = paths::model_ready(settings.borrow().model_dir().as_deref());
            *status.borrow_mut() = if ready {
                ModelStatus::Ready
            } else {
                ModelStatus::Missing
            };
            render_status();
        })
    };
    refresh_from_disk();

    let capturing = Rc::new(Cell::new(false));

    // Repaint the hotkey row: current combination, capture prompt, and whether
    // GNOME already has a matching custom shortcut. Reading GNOME's settings is
    // cheap and also notices changes made in the system Settings window.
    let render_hotkey: Rc<dyn Fn()> = {
        let i18n = Rc::clone(&i18n);
        let settings = Rc::clone(&settings);
        let hotkey_row = hotkey_row.clone();
        let hotkey_button = hotkey_button.clone();
        let capturing = Rc::clone(&capturing);

        Rc::new(move || {
            let i18n = i18n.borrow();
            let configured = settings.borrow().hotkey.clone();
            let capturing_now = capturing.get();

            hotkey_row.set_title(&i18n.t("settings_hotkey"));
            hotkey_row.set_tooltip_text(Some(&i18n.t("settings_hotkey_press")));
            hotkey_button.set_label(&i18n.t("settings_hotkey_apply"));
            hotkey_button
                .set_visible(!capturing_now && !configured.is_empty() && hotkey::is_available());
            hotkey_row.set_activatable(!capturing_now);

            if capturing_now {
                hotkey_row.set_subtitle(&i18n.t("settings_hotkey_press"));
                return;
            }

            if configured.is_empty() {
                hotkey_row.set_subtitle(&i18n.t("settings_hotkey_none"));
                return;
            }

            let label = hotkey::display(&configured);
            let subtitle = match hotkey::current_binding() {
                Some(binding) if binding == configured => {
                    i18n.tf("settings_hotkey_registered", &[("shortcut", label)])
                }
                Some(_) => i18n.tf("settings_hotkey_not_registered", &[("shortcut", label)]),
                None => i18n.tf("settings_hotkey_manual", &[("shortcut", label)]),
            };
            hotkey_row.set_subtitle(&subtitle);
        })
    };
    // GNOME's system Settings window is also a valid place to change the
    // binding once the entry exists. On every presentation, adopt the value
    // stored in GNOME so the app does not overwrite it later with a stale one.
    let refresh_hotkey: Rc<dyn Fn()> = {
        let settings = Rc::clone(&settings);
        let render_hotkey = Rc::clone(&render_hotkey);

        Rc::new(move || {
            if let Some(binding) = hotkey::current_binding() {
                if !binding.is_empty() {
                    let mut settings = settings.borrow_mut();
                    if settings.hotkey != binding {
                        settings.hotkey = binding;
                        let _ = settings.save();
                    }
                }
            }
            render_hotkey();
        })
    };
    refresh_hotkey();

    let updating = Rc::new(Cell::new(false));

    let retranslate: Rc<dyn Fn()> = {
        let i18n = Rc::clone(&i18n);
        let settings = Rc::clone(&settings);
        let window = window.clone();
        let model_group = model_group.clone();
        let language_group = language_group.clone();
        let dictation_group = dictation_group.clone();
        let status_row = status_row.clone();
        let download_button = download_button.clone();
        let appearance_row = appearance_row.clone();
        let language_row = language_row.clone();
        let paste_row = paste_row.clone();
        let render_status = Rc::clone(&render_status);
        let render_hotkey = Rc::clone(&render_hotkey);
        let updating = Rc::clone(&updating);

        Rc::new(move || {
            updating.set(true);
            {
                let i18n = i18n.borrow();
                window.set_title(Some(&i18n.t("settings_title")));
                model_group.set_title(&i18n.t("settings_model_group"));
                model_group.set_description(Some(&i18n.t("settings_folder_hint")));
                language_group.set_title(&i18n.t("settings_language_group"));
                language_group.set_description(Some(&i18n.t("settings_language_hint")));
                dictation_group.set_title(&i18n.t("settings_dictation_group"));
                dictation_group.set_description(Some(&i18n.t("settings_dictation_hint")));
                status_row.set_tooltip_text(Some(&i18n.t("settings_choose_folder")));
                appearance_row.set_title(&i18n.t("settings_appearance"));
                language_row.set_title(&i18n.t("settings_language"));
                paste_row.set_title(&i18n.t("settings_paste_shortcut"));
                download_button.set_label(&i18n.t("settings_download"));
                set_appearance_model(&appearance_row, &i18n, settings.borrow().appearance);
                set_language_model(&language_row, &i18n, settings.borrow().language);
                set_paste_model(&paste_row, &i18n, settings.borrow().paste_shortcut);
            }
            render_status();
            render_hotkey();
            updating.set(false);
        })
    };

    {
        let window = window.clone();
        let settings = Rc::clone(&settings);
        let i18n = Rc::clone(&i18n);
        let refresh_from_disk = Rc::clone(&refresh_from_disk);
        let toast_overlay = toast_overlay.clone();

        status_row.connect_activated(move |_| {
            let dialog = gtk::FileDialog::builder()
                .title(i18n.borrow().t("settings_choose_folder"))
                .modal(true)
                .build();

            let window = window.clone();
            let settings = Rc::clone(&settings);
            let i18n = Rc::clone(&i18n);
            let refresh_from_disk = Rc::clone(&refresh_from_disk);
            let toast_overlay = toast_overlay.clone();

            dialog.select_folder(Some(&window), None::<&gio::Cancellable>, move |result| {
                let Ok(file) = result else {
                    return;
                };
                let Some(path) = file.path() else {
                    return;
                };
                {
                    let mut settings = settings.borrow_mut();
                    settings.model_dir = Some(path);
                    if let Err(error) = settings.save() {
                        toast_overlay.add_toast(adw::Toast::new(
                            &i18n
                                .borrow()
                                .tf("settings_save_failed", &[("error", error.to_string())]),
                        ));
                    }
                }
                refresh_from_disk();
            });
        });
    }

    {
        let (tx, rx) = channel::<WorkerEvent>();

        let settings_for_click = Rc::clone(&settings);
        let i18n_for_click = Rc::clone(&i18n);
        let status_for_click = Rc::clone(&status);
        let render_for_click = Rc::clone(&render_status);
        let download_button_for_click = download_button.clone();

        download_button.connect_clicked(move |_| {
            let dir = settings_for_click
                .borrow()
                .model_dir()
                .unwrap_or_else(paths::default_model_dir);

            *status_for_click.borrow_mut() = ModelStatus::Downloading {
                name: paths::MODEL_FILE.to_string(),
                total: model::MODEL_BYTES,
            };
            render_for_click();
            download_button_for_click.set_sensitive(false);

            let tx = tx.clone();
            let i18n = i18n_for_click.borrow().clone();
            std::thread::spawn(move || {
                let result = model::download_model_with(&i18n, &dir, |event| {
                    let _ = tx.send(WorkerEvent::Progress(event));
                });
                let _ = tx.send(WorkerEvent::Done(result.map_err(|error| error.to_string())));
            });
        });

        let i18n_for_poll = Rc::clone(&i18n);
        let status_for_poll = Rc::clone(&status);
        let render_for_poll = Rc::clone(&render_status);
        let refresh_for_poll = Rc::clone(&refresh_from_disk);
        let download_button_for_poll = download_button.clone();
        let toast_overlay_for_poll = toast_overlay.clone();

        let _source = glib::timeout_add_local(Duration::from_millis(100), move || {
            while let Ok(event) = rx.try_recv() {
                match event {
                    WorkerEvent::Progress(DownloadEvent::Verifying { name }) => {
                        *status_for_poll.borrow_mut() = ModelStatus::Verifying(name);
                        render_for_poll();
                    }
                    WorkerEvent::Progress(DownloadEvent::Started { name, total }) => {
                        *status_for_poll.borrow_mut() = ModelStatus::Downloading { name, total };
                        render_for_poll();
                    }
                    WorkerEvent::Progress(DownloadEvent::Progress {
                        name,
                        downloaded,
                        total,
                    }) => {
                        *status_for_poll.borrow_mut() = ModelStatus::Progress {
                            name,
                            downloaded,
                            total,
                        };
                        render_for_poll();
                    }
                    WorkerEvent::Progress(DownloadEvent::Finished { .. }) => {}
                    WorkerEvent::Done(result) => {
                        download_button_for_poll.set_sensitive(true);
                        refresh_for_poll();
                        let i18n = i18n_for_poll.borrow();
                        match result {
                            Ok(_) => toast_overlay_for_poll
                                .add_toast(adw::Toast::new(&i18n.t("settings_download_done"))),
                            Err(error) => toast_overlay_for_poll.add_toast(adw::Toast::new(
                                &i18n.tf("settings_download_failed", &[("error", error)]),
                            )),
                        }
                    }
                }
            }
            glib::ControlFlow::Continue
        });
    }

    {
        let settings = Rc::clone(&settings);
        let i18n = Rc::clone(&i18n);
        let toast_overlay = toast_overlay.clone();
        let updating = Rc::clone(&updating);
        let retranslate = Rc::clone(&retranslate);
        let on_language_changed = Rc::clone(&on_language_changed);

        language_row.connect_selected_notify(move |row| {
            if updating.get() {
                return;
            }
            let language = language_from_index(row.selected());
            if settings.borrow().language == language {
                return;
            }

            {
                let mut settings = settings.borrow_mut();
                settings.language = language;
                if let Err(error) = settings.save() {
                    toast_overlay.add_toast(adw::Toast::new(
                        &i18n
                            .borrow()
                            .tf("settings_save_failed", &[("error", error.to_string())]),
                    ));
                }
            }

            *i18n.borrow_mut() = I18n::load(language);
            let retranslate = Rc::clone(&retranslate);
            let on_language_changed = Rc::clone(&on_language_changed);
            glib::idle_add_local_once(move || {
                retranslate();
                on_language_changed();
            });
        });
    }

    {
        let settings = Rc::clone(&settings);
        let i18n = Rc::clone(&i18n);
        let toast_overlay = toast_overlay.clone();
        let updating = Rc::clone(&updating);

        appearance_row.connect_selected_notify(move |row| {
            if updating.get() {
                return;
            }
            let appearance = appearance_from_index(row.selected());
            if settings.borrow().appearance == appearance {
                return;
            }

            {
                let mut settings = settings.borrow_mut();
                settings.appearance = appearance;
                if let Err(error) = settings.save() {
                    toast_overlay.add_toast(adw::Toast::new(
                        &i18n
                            .borrow()
                            .tf("settings_save_failed", &[("error", error.to_string())]),
                    ));
                }
            }

            apply_appearance(appearance);
        });
    }

    {
        let settings = Rc::clone(&settings);
        let i18n = Rc::clone(&i18n);
        let toast_overlay = toast_overlay.clone();
        let updating = Rc::clone(&updating);

        paste_row.connect_selected_notify(move |row| {
            if updating.get() {
                return;
            }
            let shortcut = paste_from_index(row.selected());
            if settings.borrow().paste_shortcut == shortcut {
                return;
            }

            let mut settings = settings.borrow_mut();
            settings.paste_shortcut = shortcut;
            if let Err(error) = settings.save() {
                toast_overlay.add_toast(adw::Toast::new(
                    &i18n
                        .borrow()
                        .tf("settings_save_failed", &[("error", error.to_string())]),
                ));
            }
        });
    }

    {
        let settings = Rc::clone(&settings);
        let i18n = Rc::clone(&i18n);
        let toast_overlay = toast_overlay.clone();
        let render_hotkey = Rc::clone(&render_hotkey);

        hotkey_button.connect_clicked(move |_| {
            let accelerator = settings.borrow().hotkey.clone();
            if accelerator.is_empty() {
                return;
            }

            let name = i18n.borrow().t("hotkey_shortcut_name");
            match hotkey::install(&accelerator, &name) {
                Ok(()) => toast_overlay
                    .add_toast(adw::Toast::new(&i18n.borrow().t("settings_hotkey_saved"))),
                Err(error) => toast_overlay.add_toast(adw::Toast::new(
                    &i18n
                        .borrow()
                        .tf("settings_hotkey_install_failed", &[("error", error)]),
                )),
            }
            render_hotkey();
        });
    }

    {
        let capturing = Rc::clone(&capturing);
        let render_hotkey = Rc::clone(&render_hotkey);

        hotkey_row.connect_activated(move |_| {
            capturing.set(true);
            render_hotkey();
        });
    }

    {
        let capturing = Rc::clone(&capturing);
        let settings = Rc::clone(&settings);
        let i18n = Rc::clone(&i18n);
        let toast_overlay = toast_overlay.clone();
        let render_hotkey = Rc::clone(&render_hotkey);

        let controller = gtk::EventControllerKey::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        controller.connect_key_pressed(move |_, keyval, _keycode, state| {
            if !capturing.get() {
                return glib::Propagation::Proceed;
            }

            let supported = gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SHIFT_MASK
                | gdk::ModifierType::SUPER_MASK;
            let modifiers = state & supported;

            if keyval == gdk::Key::Escape {
                capturing.set(false);
                render_hotkey();
                return glib::Propagation::Stop;
            }

            if keyval == gdk::Key::BackSpace || keyval == gdk::Key::Delete {
                capturing.set(false);
                {
                    let mut settings = settings.borrow_mut();
                    settings.hotkey.clear();
                    if let Err(error) = settings.save() {
                        toast_overlay.add_toast(adw::Toast::new(
                            &i18n
                                .borrow()
                                .tf("settings_save_failed", &[("error", error.to_string())]),
                        ));
                    }
                }
                if let Err(error) = hotkey::remove() {
                    toast_overlay.add_toast(adw::Toast::new(
                        &i18n
                            .borrow()
                            .tf("settings_hotkey_install_failed", &[("error", error)]),
                    ));
                }
                render_hotkey();
                return glib::Propagation::Stop;
            }

            // A global shortcut needs a real modifier; Shift+letter alone
            // would steal ordinary typing.
            let strong = modifiers.intersects(
                gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK,
            );
            if !strong || !gtk::accelerator_valid(keyval, modifiers) {
                return glib::Propagation::Stop;
            }

            let accelerator = gtk::accelerator_name(keyval, modifiers).to_string();
            capturing.set(false);
            {
                let mut settings = settings.borrow_mut();
                settings.hotkey = accelerator.clone();
                if let Err(error) = settings.save() {
                    toast_overlay.add_toast(adw::Toast::new(
                        &i18n
                            .borrow()
                            .tf("settings_save_failed", &[("error", error.to_string())]),
                    ));
                }
            }

            if hotkey::is_available() {
                let name = i18n.borrow().t("hotkey_shortcut_name");
                match hotkey::install(&accelerator, &name) {
                    Ok(()) => toast_overlay
                        .add_toast(adw::Toast::new(&i18n.borrow().t("settings_hotkey_saved"))),
                    Err(error) => toast_overlay.add_toast(adw::Toast::new(
                        &i18n
                            .borrow()
                            .tf("settings_hotkey_install_failed", &[("error", error)]),
                    )),
                }
            } else {
                toast_overlay.add_toast(adw::Toast::new(
                    &i18n.borrow().t("settings_hotkey_saved_manual"),
                ));
            }

            render_hotkey();
            glib::Propagation::Stop
        });
        window.add_controller(controller);
    }

    let capturing_for_close = Rc::clone(&capturing);
    window.connect_close_request(move |window| {
        capturing_for_close.set(false);
        window.set_visible(false);
        glib::Propagation::Stop
    });

    SettingsUi {
        window,
        refresh_from_disk,
        refresh_hotkey,
    }
}

fn set_appearance_model(row: &adw::ComboRow, i18n: &I18n, appearance: Appearance) {
    let names = [
        i18n.t("settings_appearance_system"),
        i18n.t("settings_appearance_light"),
        i18n.t("settings_appearance_dark"),
    ];
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    row.set_model(Some(&gtk::StringList::new(&refs)));
    row.set_selected(appearance_index(appearance));
}

fn appearance_index(appearance: Appearance) -> u32 {
    match appearance {
        Appearance::System => 0,
        Appearance::Light => 1,
        Appearance::Dark => 2,
    }
}

fn appearance_from_index(index: u32) -> Appearance {
    match index {
        1 => Appearance::Light,
        2 => Appearance::Dark,
        _ => Appearance::System,
    }
}

fn set_paste_model(row: &adw::ComboRow, i18n: &I18n, shortcut: PasteShortcut) {
    let names = [
        i18n.t("settings_paste_ctrl_v"),
        i18n.t("settings_paste_ctrl_shift_v"),
    ];
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    row.set_model(Some(&gtk::StringList::new(&refs)));
    row.set_selected(paste_index(shortcut));
}

fn paste_index(shortcut: PasteShortcut) -> u32 {
    match shortcut {
        PasteShortcut::CtrlV => 0,
        PasteShortcut::CtrlShiftV => 1,
    }
}

fn paste_from_index(index: u32) -> PasteShortcut {
    match index {
        1 => PasteShortcut::CtrlShiftV,
        _ => PasteShortcut::CtrlV,
    }
}

pub fn apply_appearance(appearance: Appearance) {
    let scheme = match appearance {
        Appearance::System => adw::ColorScheme::Default,
        Appearance::Light => adw::ColorScheme::ForceLight,
        Appearance::Dark => adw::ColorScheme::ForceDark,
    };
    adw::StyleManager::default().set_color_scheme(scheme);
}

fn set_language_model(row: &adw::ComboRow, i18n: &I18n, language: Language) {
    let names = [
        i18n.t("settings_language_system"),
        "English".to_string(),
        "Русский".to_string(),
    ];
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    row.set_model(Some(&gtk::StringList::new(&refs)));
    row.set_selected(language_index(language));
}

fn language_index(language: Language) -> u32 {
    match language {
        Language::System => 0,
        Language::En => 1,
        Language::Ru => 2,
    }
}

fn language_from_index(index: u32) -> Language {
    match index {
        1 => Language::En,
        2 => Language::Ru,
        _ => Language::System,
    }
}

fn human_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn mib(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0))
}
