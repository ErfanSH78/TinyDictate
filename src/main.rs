//! TinyDictate — lightweight push-to-talk Persian/English dictation with TinyASR.
//!
//! The default mode starts a tray icon, a low-level keyboard hook and a warm
//! worker process that keeps the models loaded for a short TTL after each
//! dictation (see `hotkey.rs` and `dictate.rs`).

#![windows_subsystem = "windows"]

mod audio;
mod clipboard;
mod config;
mod dictate;
mod hook;
mod hotkey;
mod i18n;
mod job;
mod keylogic;
mod output;
mod overlay;
mod protocol;
mod tray;
mod wav;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--worker") => {
            let models = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(config::models_dir);
            let language = args.get(2).map(String::as_str).unwrap_or("fa");
            let idle_unload_sec = args
                .get(3)
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(config::DEFAULT_IDLE_UNLOAD_SEC);
            let auto_fallback = args.get(4).map(String::as_str).unwrap_or("fa");
            match dictate::run_worker(&models, language, idle_unload_sec, auto_fallback) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{error}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("--transcribe") => run_transcribe(&args[1..]),
        Some("--job-selftest") => {
            if job::selftest() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        // Hidden helper for `--job-selftest`: a child that simply sleeps.
        Some("--sleep") => {
            let milliseconds = args
                .get(1)
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(30_000);
            std::thread::sleep(std::time::Duration::from_millis(milliseconds));
            ExitCode::SUCCESS
        }
        Some("--overlay-demo") => {
            let duration_ms = args
                .get(1)
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(2_000);
            let ui_language = args
                .get(2)
                .and_then(|value| i18n::UiLanguage::from_name(value))
                .unwrap_or_else(|| config::load_settings().ui_language);
            overlay::run_demo(duration_ms, ui_language);
            ExitCode::SUCCESS
        }
        Some("--paste") => {
            match output::insert_text(args.get(1).map(String::as_str).unwrap_or(""), None) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{error}");
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            tray::run();
            ExitCode::SUCCESS
        }
    }
}

/// Debug command: `tinydictate --transcribe <in.wav> <out.txt> [models_dir] [fa|en|auto]`.
fn run_transcribe(args: &[String]) -> ExitCode {
    let (Some(wav_path), Some(out_path)) = (args.first(), args.get(1)) else {
        return ExitCode::from(2);
    };
    let models = args
        .get(2)
        .map(PathBuf::from)
        .unwrap_or_else(config::models_dir);
    let language = args.get(3).map(String::as_str).unwrap_or("fa");
    match dictate::transcribe_wav(Path::new(wav_path), Path::new(out_path), &models, language) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = std::fs::write(out_path, format!("ERROR: {error}"));
            ExitCode::FAILURE
        }
    }
}
