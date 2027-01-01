//! Small persisted settings: push-to-talk key, dictation language, warm-worker
//! idle timeout, live overlay switch and interface language.
//!
//! Settings live in `config.txt` next to the executable so the whole app stays
//! inside its own portable folder, or in `%APPDATA%\TinyDictate\config.txt`
//! when no portable file exists. Writes go through a temporary file in the
//! same folder and an atomic rename.

use std::fs;
use std::path::{Path, PathBuf};

use crate::i18n::UiLanguage;

/// Default warm-worker keep-alive after a dictation, in seconds.
pub const DEFAULT_IDLE_UNLOAD_SEC: u32 = 45;

/// Keys that can be held to record. Right Ctrl is the default: a lone Ctrl press
/// is harmless in almost every app, unlike F-keys which toggle IDE actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hotkey {
    RightCtrl,
    RightAlt,
    F8,
    F9,
    F10,
    Pause,
}

impl Hotkey {
    pub const ALL: [Hotkey; 6] = [
        Hotkey::RightCtrl,
        Hotkey::RightAlt,
        Hotkey::F8,
        Hotkey::F9,
        Hotkey::F10,
        Hotkey::Pause,
    ];

    /// Win32 virtual-key code.
    pub fn vk(self) -> i32 {
        match self {
            Hotkey::RightCtrl => 0xA3, // VK_RCONTROL
            Hotkey::RightAlt => 0xA5,  // VK_RMENU
            Hotkey::F8 => 0x77,
            Hotkey::F9 => 0x78,
            Hotkey::F10 => 0x79,
            Hotkey::Pause => 0x13,
        }
    }

    /// Label shown in the tray menu.
    pub fn label(self) -> &'static str {
        match self {
            Hotkey::RightCtrl => "Right Ctrl",
            Hotkey::RightAlt => "Right Alt",
            Hotkey::F8 => "F8",
            Hotkey::F9 => "F9",
            Hotkey::F10 => "F10",
            Hotkey::Pause => "Pause",
        }
    }

    /// Token stored in the config file.
    pub fn name(self) -> &'static str {
        match self {
            Hotkey::RightCtrl => "RightCtrl",
            Hotkey::RightAlt => "RightAlt",
            Hotkey::F8 => "F8",
            Hotkey::F9 => "F9",
            Hotkey::F10 => "F10",
            Hotkey::Pause => "Pause",
        }
    }

    pub fn from_name(name: &str) -> Option<Hotkey> {
        Hotkey::ALL
            .into_iter()
            .find(|h| h.name().eq_ignore_ascii_case(name.trim()))
    }
}

/// Spoken language the bundled TinyASR model is asked to recognize.
/// `Auto` lets the worker decode both bundled languages (fa + en) and keep the
/// transcript the model is surest of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Auto,
    Persian,
    English,
}

impl Language {
    pub const ALL: [Language; 3] = [Language::Auto, Language::Persian, Language::English];

    /// Worker/CLI code: `auto`, or the TinyASR language code (`en-fa.tzf` has both).
    pub fn code(self) -> &'static str {
        match self {
            Language::Auto => "auto",
            Language::Persian => "fa",
            Language::English => "en",
        }
    }

    /// Label shown in the tray menu for the given interface language.
    pub fn label(self, ui: UiLanguage) -> &'static str {
        match (self, ui) {
            (Language::Auto, UiLanguage::Persian) => "تشخیص خودکار",
            (Language::Auto, UiLanguage::English) => "Auto-detect",
            (Language::Persian, UiLanguage::Persian) => "فارسی",
            (Language::Persian, UiLanguage::English) => "Persian",
            (Language::English, _) => "English",
        }
    }

    /// Token stored in the config file.
    pub fn name(self) -> &'static str {
        self.code()
    }

    /// Static language code used as the worker's `auto` fallback (`fa` or `en`).
    pub fn fallback_code(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::Auto | Language::Persian => "fa",
        }
    }

    pub fn from_name(name: &str) -> Option<Language> {
        match name.trim().to_ascii_lowercase().as_str() {
            "auto" | "automatic" | "detect" => Some(Language::Auto),
            "fa" | "persian" | "farsi" => Some(Language::Persian),
            "en" | "english" => Some(Language::English),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub hotkey: Hotkey,
    pub language: Language,
    /// Seconds the warm worker keeps its models loaded after a dictation.
    /// `0` exits the worker immediately after every dictation.
    pub idle_unload_sec: u32,
    /// Show the click-through live text overlay while dictating.
    pub overlay: bool,
    /// Language of the tray menu, overlay status and notifications.
    pub ui_language: UiLanguage,
    // Last language auto mode ended in (also the next starting language).
    pub auto_last_lang: Language,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: Hotkey::RightCtrl,
            language: Language::Auto,
            idle_unload_sec: DEFAULT_IDLE_UNLOAD_SEC,
            overlay: true,
            ui_language: UiLanguage::Persian,
            auto_last_lang: Language::Persian,
        }
    }
}

/// Parses config text; unknown keys and invalid values fall back to defaults.
pub fn parse_settings(text: &str) -> Settings {
    let mut settings = Settings::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "hotkey" => {
                if let Some(hotkey) = Hotkey::from_name(value) {
                    settings.hotkey = hotkey;
                }
            }
            "language" => {
                if let Some(language) = Language::from_name(value) {
                    settings.language = language;
                }
            }
            "idle_unload_sec" => {
                if let Ok(seconds) = value.parse::<u32>() {
                    settings.idle_unload_sec = seconds;
                }
            }
            "overlay" => {
                if let Some(enabled) = parse_bool(value) {
                    settings.overlay = enabled;
                }
            }
            "ui_language" => {
                if let Some(language) = UiLanguage::from_name(value) {
                    settings.ui_language = language;
                }
            }
            "auto_last_lang" => {
                if let Some(language) = Language::from_name(value)
                    && language != Language::Auto
                {
                    settings.auto_last_lang = language;
                }
            }
            _ => {}
        }
    }
    settings
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Folder holding the bundled TinyASR models.
/// Installed builds keep `models` beside the executable; during development the
/// crate's own `models` folder is used as a fallback.
pub fn models_dir() -> PathBuf {
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.join("models")))
        && (dir.join("en-fa.tzf").is_file() || dir.join("fa.tzf").is_file())
    {
        return dir;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("models")
}

/// Portable config: `config.txt` beside the executable.
fn portable_config_file() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("config.txt"))
}

/// Per-user config: `%APPDATA%\TinyDictate\config.txt`.
fn appdata_config_file() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(|base| PathBuf::from(base).join("TinyDictate").join("config.txt"))
}

/// Single config-path policy used for both reading and writing:
/// - if `config.txt` exists beside the executable, run in portable mode and
///   use that file;
/// - otherwise use `%APPDATA%\TinyDictate\config.txt`.
fn choose_config_file(
    portable: Option<&Path>,
    portable_exists: bool,
    appdata: Option<PathBuf>,
) -> Option<PathBuf> {
    match (portable, portable_exists) {
        (Some(path), true) => Some(path.to_path_buf()),
        _ => appdata,
    }
}

fn config_file() -> Option<PathBuf> {
    let portable = portable_config_file();
    let exists = portable.as_ref().is_some_and(|path| path.is_file());
    choose_config_file(portable.as_deref(), exists, appdata_config_file())
}

pub fn load_settings() -> Settings {
    match config_file().and_then(|path| fs::read_to_string(path).ok()) {
        Some(text) => parse_settings(&text),
        None => Settings::default(),
    }
}

/// Serializes every setting into the flat `key=value` config format.
fn render_settings(settings: Settings) -> String {
    format!(
        "hotkey={}\nlanguage={}\nidle_unload_sec={}\noverlay={}\nui_language={}\nauto_last_lang={}\n",
        settings.hotkey.name(),
        settings.language.name(),
        settings.idle_unload_sec,
        u8::from(settings.overlay),
        settings.ui_language.code(),
        settings.auto_last_lang.fallback_code(),
    )
}

/// Writes `config.txt` atomically: a temp file in the same folder, then rename.
pub fn save_settings(settings: Settings) {
    let Some(path) = config_file() else { return };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let text = render_settings(settings);
    let temp = path.with_extension("txt.tmp");
    if fs::write(&temp, text).is_err() {
        let _ = fs::remove_file(&temp);
        return;
    }
    if fs::rename(&temp, &path).is_err() {
        // Some scanners briefly lock the target; retry once before giving up.
        std::thread::sleep(std::time::Duration::from_millis(30));
        if fs::rename(&temp, &path).is_err() {
            let _ = fs::remove_file(&temp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_names_round_trip() {
        for hotkey in Hotkey::ALL {
            assert_eq!(Hotkey::from_name(hotkey.name()), Some(hotkey));
        }
        assert_eq!(Hotkey::from_name("nope"), None);
    }

    #[test]
    fn language_names_round_trip() {
        for language in Language::ALL {
            assert_eq!(Language::from_name(language.name()), Some(language));
        }
        assert_eq!(Language::from_name("EN"), Some(Language::English));
        assert_eq!(Language::from_name("Automatic"), Some(Language::Auto));
        assert_eq!(Language::from_name("de"), None);
    }

    #[test]
    fn parse_settings_reads_all_fields_and_ignores_junk() {
        let settings = parse_settings(
            "hotkey=F9\nlanguage=auto\nidle_unload_sec=90\noverlay=0\nui_language=en\nauto_last_lang=en\nunknown=1\nbroken line\n",
        );
        assert_eq!(settings.hotkey, Hotkey::F9);
        assert_eq!(settings.language, Language::Auto);
        assert_eq!(settings.idle_unload_sec, 90);
        assert!(!settings.overlay);
        assert_eq!(settings.ui_language, UiLanguage::English);
        assert_eq!(settings.auto_last_lang, Language::English);
    }

    #[test]
    fn config_without_new_fields_keeps_persian_defaults_and_round_trips() {
        let old = parse_settings("hotkey=F9\nlanguage=auto\nidle_unload_sec=45\noverlay=1\n");
        assert_eq!(old.ui_language, UiLanguage::Persian);
        assert_eq!(old.auto_last_lang, Language::Persian);

        let custom = Settings {
            hotkey: Hotkey::F9,
            language: Language::English,
            idle_unload_sec: 12,
            overlay: false,
            ui_language: UiLanguage::English,
            auto_last_lang: Language::English,
        };
        let text = render_settings(custom);
        assert!(text.contains("ui_language=en\n"));
        assert!(text.contains("auto_last_lang=en\n"));
        assert_eq!(parse_settings(&text), custom);
    }

    #[test]
    fn auto_last_lang_ignores_auto_and_invalid_values() {
        assert_eq!(
            parse_settings("auto_last_lang=auto\n").auto_last_lang,
            Language::Persian
        );
        assert_eq!(
            parse_settings("auto_last_lang=de\n").auto_last_lang,
            Language::Persian
        );
        assert_eq!(
            parse_settings("auto_last_lang=en\n").auto_last_lang,
            Language::English
        );
        assert_eq!(
            parse_settings("auto_last_lang=fa\n").auto_last_lang,
            Language::Persian
        );
    }

    #[test]
    fn dictation_language_labels_follow_interface_language() {
        assert_eq!(Language::Auto.label(UiLanguage::Persian), "تشخیص خودکار");
        assert_eq!(Language::Auto.label(UiLanguage::English), "Auto-detect");
        assert_eq!(Language::Persian.label(UiLanguage::English), "Persian");
        assert_eq!(Language::English.label(UiLanguage::Persian), "English");
    }

    #[test]
    fn parse_settings_falls_back_on_invalid_values() {
        let settings =
            parse_settings("hotkey=NoSuchKey\nlanguage=xx\nidle_unload_sec=-5\noverlay=maybe\n");
        let defaults = Settings::default();
        assert_eq!(settings, defaults);
        assert_eq!(defaults.idle_unload_sec, DEFAULT_IDLE_UNLOAD_SEC);
        assert!(defaults.overlay);
    }

    #[test]
    fn config_path_prefers_portable_when_file_exists() {
        let portable = PathBuf::from(r"C:\Portable\TinyDictate\config.txt");
        let appdata = Some(PathBuf::from(r"C:\AppData\Roaming\TinyDictate\config.txt"));
        let chosen = choose_config_file(Some(&portable), true, appdata.clone());
        assert_eq!(chosen, Some(portable));
        // Portable path without an existing file falls back to APPDATA.
        let portable_missing = PathBuf::from(r"C:\Elsewhere\config.txt");
        assert_eq!(
            choose_config_file(Some(&portable_missing), false, appdata.clone()),
            appdata
        );
        // No executable directory information at all: use APPDATA.
        assert_eq!(choose_config_file(None, false, appdata.clone()), appdata);
        // Neither source available: no config file.
        assert_eq!(choose_config_file(None, false, None), None);
    }

    #[test]
    fn parse_settings_accepts_common_boolean_spellings() {
        assert!(parse_settings("overlay=on").overlay);
        assert!(parse_settings("overlay=true").overlay);
        assert!(!parse_settings("overlay=off").overlay);
        assert!(!parse_settings("overlay=false").overlay);
        assert_eq!(parse_settings("idle_unload_sec=0").idle_unload_sec, 0);
    }
}
