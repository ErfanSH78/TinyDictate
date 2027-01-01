//! Interface language (Persian / English) for the tray menu, overlay,
//! tooltips and notifications.
//!
//! The installer asks the user which language to use and writes
//! `ui_language=fa|en` into `config.txt`; the tray menu can also switch it at
//! runtime. This is separate from the *dictation* language (`language=auto|fa|en`).

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UiLanguage {
    #[default]
    Persian,
    English,
}

impl UiLanguage {
    pub const ALL: [UiLanguage; 2] = [UiLanguage::Persian, UiLanguage::English];

    /// Token stored in `config.txt`.
    pub fn code(self) -> &'static str {
        match self {
            UiLanguage::Persian => "fa",
            UiLanguage::English => "en",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "fa" | "persian" | "farsi" => Some(UiLanguage::Persian),
            "en" | "english" => Some(UiLanguage::English),
            _ => None,
        }
    }

    /// Native name shown in the "Interface language" submenu.
    pub fn native_label(self) -> &'static str {
        match self {
            UiLanguage::Persian => "فارسی",
            UiLanguage::English => "English",
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Interface language currently used by the running tray application.
pub fn current() -> UiLanguage {
    match CURRENT.load(Ordering::Relaxed) {
        1 => UiLanguage::English,
        _ => UiLanguage::Persian,
    }
}

pub fn set_current(language: UiLanguage) {
    let value = match language {
        UiLanguage::Persian => 0,
        UiLanguage::English => 1,
    };
    CURRENT.store(value, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_language_names_round_trip() {
        for language in UiLanguage::ALL {
            assert_eq!(UiLanguage::from_name(language.code()), Some(language));
        }
        assert_eq!(UiLanguage::from_name("English"), Some(UiLanguage::English));
        assert_eq!(UiLanguage::from_name("Persian"), Some(UiLanguage::Persian));
        assert_eq!(UiLanguage::from_name("de"), None);
    }
}
