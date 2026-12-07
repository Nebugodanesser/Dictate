//! Two-language interface (English and Russian) with an English fallback.
//!
//! The structure follows the other Nebugodanesser GNOME apps: translations are
//! embedded at build time, then overridden by files installed by the
//! distribution and by per-user files in `~/.dictate/locales`.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::PathBuf;

use crate::paths;
use crate::settings::Language;

pub const EN_TOML: &str = include_str!("../locales/en.toml");
pub const RU_TOML: &str = include_str!("../locales/ru.toml");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Ru,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Ru => "ru",
        }
    }
}

#[derive(Clone)]
pub struct I18n {
    lang: Lang,
    strings: HashMap<String, String>,
}

impl I18n {
    pub fn load(setting: Language) -> Self {
        let lang = match setting {
            Language::System => detect_system_lang(),
            Language::En => Lang::En,
            Language::Ru => Lang::Ru,
        };
        Self::load_for(lang)
    }

    pub fn load_for(lang: Lang) -> Self {
        let mut strings = parse_toml(EN_TOML);
        let embedded = match lang {
            Lang::En => EN_TOML,
            Lang::Ru => RU_TOML,
        };
        strings.extend(parse_toml(embedded));

        // Distribution files first, then per-user overrides. Later files win,
        // so ~/.dictate/locales is the place to tweak strings without a rebuild.
        for dir in locale_dirs() {
            let file = dir.join(format!("{}.toml", lang.code()));
            match fs::read_to_string(&file) {
                Ok(text) => match toml::from_str::<HashMap<String, String>>(&text) {
                    Ok(map) => strings.extend(map),
                    Err(error) => eprintln!(
                        "dictate: cannot parse translation {}: {error}",
                        file.display()
                    ),
                },
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => eprintln!(
                    "dictate: cannot read translation {}: {error}",
                    file.display()
                ),
            }
        }

        Self { lang, strings }
    }

    pub fn lang(&self) -> Lang {
        self.lang
    }

    pub fn t(&self, key: &str) -> String {
        self.strings
            .get(key)
            .cloned()
            .unwrap_or_else(|| key.to_string())
    }

    pub fn tf(&self, key: &str, args: &[(&str, String)]) -> String {
        let mut text = self.t(key);
        for (name, value) in args {
            text = text.replace(&format!("{{{name}}}"), value);
        }
        text
    }

    pub fn language_index(setting: Language) -> u32 {
        match setting {
            Language::System => 0,
            Language::En => 1,
            Language::Ru => 2,
        }
    }

    pub fn language_from_index(index: u32) -> Language {
        match index {
            1 => Language::En,
            2 => Language::Ru,
            _ => Language::System,
        }
    }
}

fn parse_toml(text: &str) -> HashMap<String, String> {
    toml::from_str(text).unwrap_or_else(|error| {
        eprintln!("dictate: bundled translation is invalid: {error}");
        HashMap::new()
    })
}

fn locale_dirs() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/usr/share/dictate/locales"),
        PathBuf::from("/usr/local/share/dictate/locales"),
        paths::user_locales_dir(),
    ]
}

/// Copy bundled translations to the editable user location without
/// overwriting existing files. Used by the future "edit translations" action.
#[allow(dead_code)]
pub fn ensure_user_locales() -> std::io::Result<PathBuf> {
    let dir = paths::user_locales_dir();
    fs::create_dir_all(&dir)?;
    for (name, contents) in [("en.toml", EN_TOML), ("ru.toml", RU_TOML)] {
        let path = dir.join(name);
        if !path.exists() {
            fs::write(path, contents)?;
        }
    }
    Ok(dir)
}

/// Follow the system language when it is one of the supported languages and
/// fall back to English everywhere else.
fn detect_system_lang() -> Lang {
    let variables = ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"];
    for variable in variables {
        if let Ok(value) = env::var(variable) {
            for part in value.split(':') {
                let code = part
                    .split(['_', '.', '@'])
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                match code.as_str() {
                    "ru" => return Lang::Ru,
                    "en" => return Lang::En,
                    _ => {}
                }
            }
        }
    }
    Lang::En
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translations_have_same_keys() {
        let en = parse_toml(EN_TOML);
        let ru = parse_toml(RU_TOML);
        for key in en.keys() {
            assert!(ru.contains_key(key), "missing Russian translation: {key}");
        }
    }

    #[test]
    fn language_index_roundtrips() {
        for language in [Language::System, Language::En, Language::Ru] {
            assert_eq!(
                I18n::language_from_index(I18n::language_index(language)),
                language
            );
        }
    }

    #[test]
    fn every_language_loads_its_translation() {
        assert_eq!(I18n::load(Language::En).t("app_name"), "Dictate");
        assert_eq!(I18n::load(Language::Ru).t("app_name"), "Dictate");
        assert_ne!(
            I18n::load(Language::Ru).t("stats_inference"),
            I18n::load(Language::En).t("stats_inference")
        );
    }

    #[test]
    fn placeholders_are_replaced() {
        let i18n = I18n::load_for(Lang::Ru);
        let text = i18n.tf("model_downloading", &[("path", "/tmp/model".to_string())]);
        assert!(text.contains("/tmp/model"));
        assert!(!text.contains("{path}"));
    }

    #[test]
    fn unknown_key_falls_back_to_key() {
        assert_eq!(
            I18n::load_for(Lang::En).t("does-not-exist"),
            "does-not-exist"
        );
    }
}
