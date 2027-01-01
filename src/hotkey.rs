//! Push-to-talk controller: owns the warm worker process, handles the line
//! protocol, watchdogs, overlay updates and text insertion.
//!
//! Key events arrive from the low-level hook thread over a channel (see
//! `hook.rs`); the controller never blocks inside the hook callback. Every
//! Shell_NotifyIconW / overlay update goes through `tray.rs`, which posts them
//! to the tray UI thread so there are no cross-thread races with Win32.

use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use crate::config::{self, Hotkey, Language};
use crate::hook;
use crate::i18n::{self, UiLanguage};
use crate::job::JobObject;
use crate::keylogic::KeyEvent;
use crate::overlay::OverlayState;
use crate::protocol::{self, Status, WorkerMessage};
use crate::{output, tray};

/// Maximum length of one recording; when exceeded the worker is killed.
pub const MAX_RECORDING: Duration = Duration::from_secs(180);
/// Maximum time the worker may take to answer `stop` / `cancel` with `idle`.
pub const STOP_RESPONSE_TIMEOUT: Duration = Duration::from_secs(15);
/// How often the controller wakes up to check deadlines and worker liveness.
const TICK: Duration = Duration::from_millis(50);

static HOTKEY_INDEX: AtomicU8 = AtomicU8::new(0);
static LANG_INDEX: AtomicU8 = AtomicU8::new(0);

/// The hotkey currently selected in the tray menu / config file.
pub fn current() -> Hotkey {
    Hotkey::ALL
        .get(usize::from(HOTKEY_INDEX.load(Ordering::Relaxed)))
        .copied()
        .unwrap_or(Hotkey::RightCtrl)
}

/// Changes the active hotkey (the tray menu persists it to the config file).
pub fn set_current(hotkey: Hotkey) {
    if let Some(index) = Hotkey::ALL
        .iter()
        .position(|candidate| *candidate == hotkey)
    {
        HOTKEY_INDEX.store(index as u8, Ordering::Relaxed);
        hook::set_hotkey(hotkey.vk());
    }
}

/// The dictation language currently selected in the tray menu / config file.
pub fn current_language() -> Language {
    Language::ALL
        .get(usize::from(LANG_INDEX.load(Ordering::Relaxed)))
        .copied()
        .unwrap_or(Language::Auto)
}

/// Changes the dictation language for the next dictation.
pub fn set_current_language(language: Language) {
    if let Some(index) = Language::ALL.iter().position(|l| *l == language) {
        LANG_INDEX.store(index as u8, Ordering::Relaxed);
    }
}

/// Writes the current hotkey and language, keeping the other settings intact.
pub fn save_current_settings() {
    let mut settings = config::load_settings();
    settings.hotkey = current();
    settings.language = current_language();
    // A language picked by hand is also the best fallback for the next auto
    // dictation (Telegram remembers the last sure/hand-picked language too).
    if settings.language != Language::Auto {
        settings.auto_last_lang = settings.language;
    }
    config::save_settings(settings);
}

/// Persists the language auto mode was sure about so the next worker starts
/// from it instead of always falling back to Persian.
fn remember_auto_language(code: &str) {
    let Some(language) = Language::from_name(code) else {
        return;
    };
    if language == Language::Auto {
        return;
    }
    let mut settings = config::load_settings();
    if settings.auto_last_lang != language {
        settings.auto_last_lang = language;
        config::save_settings(settings);
    }
}

/// Events handled by the controller thread.
enum Event {
    Key(KeyEvent),
    WorkerLine(String),
}

/// A running (possibly warm-idle) worker process plus its stdin pipe.
struct WorkerProc {
    child: Child,
    stdin: ChildStdin,
    lang: &'static str,
    stderr: Arc<Mutex<String>>,
}

impl WorkerProc {
    fn send(&mut self, command: &str) -> bool {
        writeln!(self.stdin, "{command}").is_ok() && self.stdin.flush().is_ok()
    }

    fn try_exit(&mut self) -> Option<std::process::ExitStatus> {
        self.child.try_wait().ok().flatten()
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn stderr_text(&self) -> String {
        self.stderr
            .lock()
            .map(|buffer| buffer.clone())
            .unwrap_or_default()
    }
}

/// Starts the low-level hook thread and the controller thread.
pub fn spawn(models_dir: PathBuf, idle_unload_sec: u32) {
    let exe = std::env::current_exe().unwrap_or_default();
    let (event_tx, event_rx) = mpsc::channel::<Event>();
    let hook_tx = event_tx.clone();
    if let Err(error) = hook::install(current().vk(), move |event| {
        let _ = hook_tx.send(Event::Key(event));
    }) {
        tray::notify(
            "TinyDictate",
            &localized(
                || format!("نصب قلاب کیبورد ناموفق بود: {error}"),
                || format!("Failed to install the keyboard hook: {error}"),
            ),
            true,
        );
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("dictate-controller".to_string())
        .spawn(move || run_controller(exe, models_dir, idle_unload_sec, event_tx, event_rx));
    if let Err(error) = spawned {
        tray::notify(
            "TinyDictate",
            &localized(
                || format!("راه‌اندازی کنترلر ناموفق بود: {error}"),
                || format!("Failed to start the controller: {error}"),
            ),
            true,
        );
    }
}

fn run_controller(
    exe: PathBuf,
    models_dir: PathBuf,
    idle_unload_sec: u32,
    event_tx: Sender<Event>,
    event_rx: Receiver<Event>,
) {
    let mut controller = Controller {
        exe,
        models_dir,
        idle_unload_sec,
        job: JobObject::new(),
        worker: None,
        event_tx,
        recording_started: None,
        response_deadline: None,
        final_text: None,
        worker_error: None,
        cancel_pending: false,
        target_hwnd: None,
        overlay_text: String::new(),
        worker_responded: false,
        start_retries: 0,
    };
    loop {
        match event_rx.recv_timeout(TICK) {
            Ok(Event::Key(event)) => controller.on_key(event),
            Ok(Event::WorkerLine(line)) => controller.on_worker_line(&line),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        controller.tick();
    }
    if let Some(mut worker) = controller.worker.take() {
        worker.kill();
    }
}

struct Controller {
    exe: PathBuf,
    models_dir: PathBuf,
    idle_unload_sec: u32,
    job: Option<JobObject>,
    worker: Option<WorkerProc>,
    event_tx: Sender<Event>,
    recording_started: Option<Instant>,
    response_deadline: Option<Instant>,
    final_text: Option<String>,
    worker_error: Option<String>,
    cancel_pending: bool,
    /// Foreground window at the moment the hotkey was released.
    target_hwnd: Option<HWND>,
    overlay_text: String,
    /// Whether the current worker sent any message for the current `start`.
    worker_responded: bool,
    /// How many times the current `start` was retried after losing a warm
    /// worker that hit its idle TTL exactly as the hotkey went down.
    start_retries: u8,
}

impl Controller {
    fn is_busy(&self) -> bool {
        self.recording_started.is_some() || self.response_deadline.is_some()
    }

    fn clear_session(&mut self) {
        self.recording_started = None;
        self.response_deadline = None;
        self.final_text = None;
        self.worker_error = None;
        self.cancel_pending = false;
        self.target_hwnd = None;
        self.overlay_text.clear();
    }

    fn on_key(&mut self, event: KeyEvent) {
        match event {
            KeyEvent::Start => self.on_start(),
            KeyEvent::Stop { short } => self.on_stop(short),
            KeyEvent::Cancel => self.on_cancel(),
        }
    }

    fn on_start(&mut self) {
        // Show feedback immediately on key-down, before any process spawn or
        // pipe work, so the overlay does not wait for microphone startup.
        tray::update_overlay(OverlayState::preparing(""));
        tray::set_tooltip(tr_static(
            "TinyDictate — در حال آماده‌سازی…",
            "TinyDictate — Preparing…",
        ));
        // A warm worker for a different language is replaced before starting.
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.lang != current_language().code())
            && let Some(mut worker) = self.worker.take()
        {
            worker.kill();
        }
        self.recording_started = Some(Instant::now());
        self.response_deadline = None;
        self.final_text = None;
        self.worker_error = None;
        self.cancel_pending = false;
        self.target_hwnd = None;
        self.overlay_text.clear();
        self.worker_responded = false;
        self.start_retries = 0;

        if self.worker.is_none()
            && let Err(error) = self.spawn_worker()
        {
            self.abort_with_error(&error);
            return;
        }
        let sent = self
            .worker
            .as_mut()
            .is_some_and(|worker| worker.send("start"));
        if !sent {
            self.abort_with_error(tr_static(
                "موتور پردازش در دسترس نیست",
                "The speech engine is not available",
            ));
        }
        // The overlay stays in "preparing" until the worker reports
        // `S listening` or the first partial text.
    }

    fn on_stop(&mut self, short: bool) {
        self.recording_started = None;
        // SAFETY: GetForegroundWindow has no preconditions and may return null.
        self.target_hwnd = Some(unsafe { GetForegroundWindow() });
        let sent = self
            .worker
            .as_mut()
            .is_some_and(|worker| worker.send("stop"));
        if sent {
            self.response_deadline = Some(Instant::now() + STOP_RESPONSE_TIMEOUT);
            self.cancel_pending = false;
            if short {
                // Accidental tap: hide at once instead of flashing "processing".
                tray::update_overlay(OverlayState::hidden());
                tray::set_tooltip(&tray::idle_tooltip());
            } else {
                tray::set_tooltip(tr_static(
                    "TinyDictate — در حال تبدیل به متن…",
                    "TinyDictate — Transcribing…",
                ));
                tray::update_overlay(OverlayState::processing(self.overlay_text.clone()));
            }
        } else {
            self.abort_with_error(tr_static(
                "موتور پردازش در دسترس نیست",
                "The speech engine is not available",
            ));
        }
    }

    fn on_cancel(&mut self) {
        self.recording_started = None;
        self.final_text = None;
        self.cancel_pending = true;
        tray::update_overlay(OverlayState::hidden());
        tray::set_tooltip(&tray::idle_tooltip());
        let sent = self
            .worker
            .as_mut()
            .is_some_and(|worker| worker.send("cancel"));
        if sent {
            // Wait for `S idle`; the deadline watchdog kills a stuck worker.
            self.response_deadline = Some(Instant::now() + STOP_RESPONSE_TIMEOUT);
        } else {
            self.clear_session();
            hook::force_idle();
        }
    }

    fn on_worker_line(&mut self, line: &str) {
        let Some(message) = protocol::parse_worker_line(line) else {
            return;
        };
        self.worker_responded = true;
        match message {
            WorkerMessage::Status(Status::Listening) => {
                if self.recording_started.is_some() {
                    tray::set_tooltip(tr_static(
                        "TinyDictate — در حال ضبط…",
                        "TinyDictate — Listening…",
                    ));
                    tray::update_overlay(OverlayState::listening(self.overlay_text.clone()));
                }
            }
            WorkerMessage::Status(Status::Processing) => {
                tray::update_overlay(OverlayState::processing(self.overlay_text.clone()));
            }
            WorkerMessage::Status(Status::Idle) => self.on_worker_idle(),
            WorkerMessage::Partial(text) => {
                self.overlay_text = text;
                if !self.cancel_pending {
                    let state = if self.recording_started.is_some() {
                        OverlayState::listening(self.overlay_text.clone())
                    } else {
                        OverlayState::processing(self.overlay_text.clone())
                    };
                    tray::update_overlay(state);
                }
            }
            WorkerMessage::Final(text) => {
                self.final_text = Some(text);
            }
            WorkerMessage::Error(message) => {
                self.worker_error = Some(message);
            }
            WorkerMessage::Language(language) => remember_auto_language(&language),
        }
    }

    fn on_worker_idle(&mut self) {
        if !self.is_busy() {
            return;
        }
        let cancelled = std::mem::take(&mut self.cancel_pending);
        let final_text = self.final_text.take();
        let worker_error = self.worker_error.take();
        let target = self.target_hwnd.take();
        self.recording_started = None;
        self.response_deadline = None;
        self.overlay_text.clear();

        if !cancelled {
            if let Some(message) = worker_error {
                tray::notify(
                    "TinyDictate",
                    &localized(
                        || format!("خطا در پردازش: {}", truncate(&message, 220)),
                        || format!("Processing error: {}", truncate(&message, 220)),
                    ),
                    true,
                );
            } else if let Some(text) = final_text {
                let text = text.trim();
                if !text.is_empty()
                    && let Err(error) = output::insert_text(text, target)
                {
                    tray::notify("TinyDictate", &error.to_string(), true);
                }
            }
        }

        // Keep the state machine in Processing until pasting finished so a
        // new hotkey press cannot overlap with the previous dictation.
        hook::worker_idle();
        tray::set_tooltip(&tray::idle_tooltip());
        tray::update_overlay(OverlayState::hidden());
    }

    fn abort_with_error(&mut self, message: &str) {
        if let Some(mut worker) = self.worker.take() {
            worker.kill();
        }
        self.clear_session();
        hook::force_idle();
        tray::set_tooltip(&tray::idle_tooltip());
        tray::update_overlay(OverlayState::hidden());
        tray::notify("TinyDictate", message, true);
    }

    fn spawn_worker(&mut self) -> Result<(), String> {
        let lang = current_language().code();
        let auto_fallback = config::load_settings().auto_last_lang.fallback_code();
        let mut command = Command::new(&self.exe);
        command
            .arg("--worker")
            .arg(&self.models_dir)
            .arg(lang)
            .arg(self.idle_unload_sec.to_string())
            .arg(auto_fallback)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW);
        let mut child = command.spawn().map_err(|e| {
            localized(
                || format!("اجرای موتور ناموفق بود: {e}"),
                || format!("Failed to start the speech engine: {e}"),
            )
        })?;
        if let Some(job) = &self.job {
            let _ = job.assign(&child);
        }
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(tr_static(
                "اتصال به موتور پردازش ناموفق بود",
                "Failed to connect to the speech engine",
            )
            .to_string());
        };

        let stderr_buffer = Arc::new(Mutex::new(String::new()));
        let stdout_tx = self.event_tx.clone();
        std::thread::spawn(move || {
            // Drain stdout continuously so the worker can never block on a full
            // 4 KB pipe buffer while the controller waits for something else.
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if stdout_tx.send(Event::WorkerLine(line)).is_err() {
                    break;
                }
            }
        });
        let stderr_store = Arc::clone(&stderr_buffer);
        std::thread::spawn(move || {
            // Drain stderr in parallel for the same reason.
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Ok(mut buffer) = stderr_store.lock()
                    && buffer.len() < 4000
                {
                    buffer.push_str(&line);
                    buffer.push('\n');
                }
            }
        });

        self.worker = Some(WorkerProc {
            child,
            stdin,
            lang,
            stderr: stderr_buffer,
        });
        Ok(())
    }

    fn tick(&mut self) {
        // 1) Worker process exited on its own?
        let exited = self.worker.as_mut().and_then(|worker| worker.try_exit());
        if let Some(status) = exited {
            let stderr = self
                .worker
                .as_ref()
                .map(WorkerProc::stderr_text)
                .unwrap_or_default();
            let worker_error = self.worker_error.take();
            self.worker = None;
            if self.is_busy() {
                // If a warm worker hit its idle TTL exactly as the hotkey went
                // down, it may have exited before reading `start`. Respawn and
                // retry once transparently instead of failing the dictation.
                let lost_start = self.recording_started.is_some()
                    && self.response_deadline.is_none()
                    && !self.worker_responded
                    && !self.cancel_pending
                    && self.start_retries == 0;
                if lost_start {
                    self.start_retries += 1;
                    self.recording_started = Some(Instant::now());
                    if self.spawn_worker().is_ok()
                        && self
                            .worker
                            .as_mut()
                            .is_some_and(|worker| worker.send("start"))
                    {
                        return;
                    }
                }
                let detail = worker_error
                    .filter(|message| !message.trim().is_empty())
                    .or_else(|| {
                        let trimmed = stderr.trim();
                        (!trimmed.is_empty()).then(|| trimmed.to_string())
                    })
                    .unwrap_or_else(|| {
                        localized(
                            || format!("کد خروج {:?}", status.code()),
                            || format!("exit code {:?}", status.code()),
                        )
                    });
                self.abort_with_error(&localized(
                    || format!("موتور پردازش متوقف شد: {}", truncate(&detail, 200)),
                    || format!("The speech engine stopped: {}", truncate(&detail, 200)),
                ));
            }
        }

        // 2) Language changed while a warm worker is idle: close it so the
        //    next dictation spawns with the new language.
        if !self.is_busy()
            && self
                .worker
                .as_ref()
                .is_some_and(|worker| worker.lang != current_language().code())
            && let Some(mut worker) = self.worker.take()
        {
            worker.kill();
        }

        // 3) Maximum recording length.
        if self
            .recording_started
            .is_some_and(|started| started.elapsed() >= MAX_RECORDING)
        {
            if let Some(mut worker) = self.worker.take() {
                worker.kill();
            }
            self.clear_session();
            hook::on_max_recording_timeout();
            tray::set_tooltip(&tray::idle_tooltip());
            tray::update_overlay(OverlayState::hidden());
            tray::notify(
                "TinyDictate",
                tr_static(
                    "مدت ضبط بیش از حد مجاز (۳ دقیقه) شد و لغو شد.",
                    "Recording exceeded the 3-minute limit and was cancelled.",
                ),
                true,
            );
            return;
        }

        // 4) Worker did not answer stop/cancel in time.
        if self
            .response_deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            let was_cancel = self.cancel_pending;
            if let Some(mut worker) = self.worker.take() {
                worker.kill();
            }
            self.clear_session();
            hook::on_stop_timeout();
            tray::set_tooltip(&tray::idle_tooltip());
            tray::update_overlay(OverlayState::hidden());
            if !was_cancel {
                tray::notify(
                    "TinyDictate",
                    tr_static(
                        "پردازش بیش از حد طول کشید و لغو شد.",
                        "Processing took too long and was cancelled.",
                    ),
                    true,
                );
            }
        }
    }
}

fn localized(fa: impl FnOnce() -> String, en: impl FnOnce() -> String) -> String {
    match i18n::current() {
        UiLanguage::Persian => fa(),
        UiLanguage::English => en(),
    }
}

fn tr_static(fa: &'static str, en: &'static str) -> &'static str {
    match i18n::current() {
        UiLanguage::Persian => fa,
        UiLanguage::English => en,
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    let mut out: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::truncate;

    #[test]
    fn truncate_adds_ellipsis_only_when_needed() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("abcdef", 5), "abcde…");
        assert_eq!(truncate("سلام دنیا", 4), "سلام…");
        assert_eq!(truncate("سلام دنیا", 5), "سلام …");
    }
}
