//! Push-to-talk worker: a warm process that keeps TinyASR loaded for a short
//! TTL after each dictation and speaks the line protocol described in
//! `protocol.rs`, so the tray controller can stream live text.
//!
//! One worker handles many dictations: `start` opens the microphone, streams
//! audio (and live partial text) until `stop` (transcribe & emit `F`) or
//! `cancel` (drop everything), then stays alive with the models loaded until
//! `idle_unload_sec` expires without a new `start`.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use tinyasr::{Event, Models, Options, Session, Word};

use crate::audio;
use crate::protocol::{Status, WorkerMessage};

/// Audio is always 16 kHz mono.
pub const SAMPLE_RATE: usize = 16_000;
/// Shorter presses than 200 ms are treated as accidental taps and ignored.
const MIN_SAMPLES: usize = SAMPLE_RATE / 5;
/// Start loading the model once 250 ms of speech were captured; an accidental
/// tap then never pays the model load cost.
const LOAD_AFTER_SAMPLES: usize = SAMPLE_RATE / 4;
/// Minimum interval between live-text (`P`) updates.
const LIVE_TEXT_INTERVAL: Duration = Duration::from_millis(90);
/// Accumulates committed words plus the current provisional partial words.
#[derive(Default)]
pub struct Transcript {
    committed: Vec<Word>,
    partial: Vec<Word>,
}

impl Transcript {
    pub fn apply(&mut self, events: &[Event]) {
        for event in events {
            match event {
                Event::Commit(words) => {
                    self.committed.extend(words.iter().cloned());
                    self.partial.clear();
                }
                Event::Replace(words) => {
                    self.committed = words.clone();
                    self.partial.clear();
                }
                Event::Partial { open, tail } => {
                    self.partial.clear();
                    self.partial.extend(open.iter().cloned());
                    self.partial.extend(tail.iter().cloned());
                }
                Event::Eou { .. } => {}
                Event::Language(_) => {}
            }
        }
    }

    /// Final text: committed words only (a `Replace` at finish has the last word).
    pub fn text(&self) -> String {
        join_words(&self.committed)
    }

    /// Text shown while recording: committed words followed by provisional ones.
    pub fn live_text(&self) -> String {
        join_slices(&[&self.committed, &self.partial])
    }
}

/// Joins words with spaces, honoring TinyASR's `join` flag for punctuation.
pub fn join_words(words: &[Word]) -> String {
    join_slices(&[words])
}

fn join_slices(slices: &[&[Word]]) -> String {
    let mut out = String::new();
    for words in slices {
        for word in *words {
            let piece = word.text.trim();
            if piece.is_empty() {
                continue;
            }
            if !out.is_empty() && !word.join {
                out.push(' ');
            }
            out.push_str(piece);
        }
    }
    out.trim().to_string()
}

fn log(message: &str) {
    let _ = writeln!(std::io::stderr(), "{message}");
}

fn debug_log(message: impl FnOnce() -> String) {
    if std::env::var_os("TINYDICTATE_DEBUG").is_some() {
        log(&message());
    }
}

/// Processes audio in 20 ms sub-chunks so AGC gain changes stay smooth.
const AUTO_CHUNK_SAMPLES: usize = SAMPLE_RATE / 50;

/// Lightweight input AGC for quiet microphones: raises chunks below the target
/// RMS while leaving normal-level speech at unity gain. Gain adapts on every
/// 20 ms chunk (fast on loud onsets, smooth on quiet speech), samples are
/// clipped to [-1, 1].
const AGC_TARGET_RMS: f32 = 0.06;
const AGC_MAX_GAIN: f32 = 8.0;
const AGC_GATE_RMS: f32 = 0.002;

struct InputAgc {
    gain: f32,
}

impl InputAgc {
    fn new() -> Self {
        Self { gain: 1.0 }
    }

    fn process(&mut self, chunk: &[f32]) -> Vec<f32> {
        if chunk.is_empty() {
            return Vec::new();
        }
        let rms = (chunk.iter().map(|v| v * v).sum::<f32>() / chunk.len() as f32).sqrt();
        let desired = if rms < AGC_GATE_RMS {
            1.0
        } else {
            (AGC_TARGET_RMS / rms).clamp(1.0, AGC_MAX_GAIN)
        };
        self.gain += 0.5 * (desired - self.gain);
        let gain = self.gain;
        chunk.iter().map(|v| (v * gain).clamp(-1.0, 1.0)).collect()
    }
}

fn static_lang(code: &str) -> Option<&'static str> {
    match code {
        "fa" => Some("fa"),
        "en" => Some("en"),
        _ => None,
    }
}

/// Creates a session over `langs`, starting in `start_lang`, and feeds it
/// `audio` (without finishing it).
fn start_with_audio<'m>(
    models: &'m Models,
    langs: &[&str],
    start_lang: &str,
    audio: &[f32],
) -> (Session<'m>, Transcript) {
    let options = Options {
        start_lang: start_lang.to_string(),
        ..Options::default()
    };
    let mut session = Session::new(models, langs, options);
    let mut transcript = Transcript::default();
    if !audio.is_empty() {
        let events = session.push(audio);
        transcript.apply(&events);
    }
    (session, transcript)
}

/// Result of one `auto` (or fixed-language) dictation.
struct RecognizerOutput {
    text: String,
    /// The language the engine's final pass ended in (auto mode, non-empty text).
    confirmed_language: Option<&'static str>,
}

/// Streaming recognizer backed by the multi-language TinyASR engine.
///
/// Fixed modes select exactly one language. `auto` passes both bundled languages
/// (`fa`, `en`) to the engine: every full-context pass decodes in each and keeps
/// the transcript the model is surest of (the same `langs` mechanism Telegram's
/// app uses), starting from the remembered fallback language. Audio gets a
/// lightweight AGC pass first so quiet microphones still reach VAD and the model.
struct Recognizer<'m> {
    session: Session<'m>,
    transcript: Transcript,
    agc: InputAgc,
    auto: bool,
}

impl<'m> Recognizer<'m> {
    fn new(
        models: &'m Models,
        language: &str,
        auto_fallback: &'static str,
    ) -> Result<Self, String> {
        let available = models.langs();
        let fallback = if auto_fallback == "en" { "en" } else { "fa" };
        let (langs, start_lang, auto): (Vec<&str>, String, bool) = match language {
            "auto" => {
                let langs: Vec<&str> = ["fa", "en"]
                    .into_iter()
                    .filter(|code| available.iter().any(|have| have.eq_ignore_ascii_case(code)))
                    .collect();
                if langs.is_empty() {
                    return Err("model has neither fa nor en".to_string());
                }
                let start = if langs.iter().any(|code| code.eq_ignore_ascii_case(fallback)) {
                    fallback.to_string()
                } else {
                    langs[0].to_string()
                };
                (langs, start, true)
            }
            "fa" | "en" => {
                if !available
                    .iter()
                    .any(|have| have.eq_ignore_ascii_case(language))
                {
                    return Err(format!("model has no language {language}"));
                }
                (vec![language], language.to_string(), false)
            }
            other => return Err(format!("unsupported language: {other}")),
        };
        let (session, transcript) = start_with_audio(models, &langs, &start_lang, &[]);
        Ok(Self {
            session,
            transcript,
            agc: InputAgc::new(),
            auto,
        })
    }

    fn push(&mut self, chunk: &[f32]) {
        for raw in chunk.chunks(AUTO_CHUNK_SAMPLES) {
            let part = self.agc.process(raw);
            let events = self.session.push(&part);
            self.transcript.apply(&events);
        }
    }

    fn live_text(&self) -> String {
        self.transcript.live_text()
    }

    fn finish(mut self) -> RecognizerOutput {
        let events = self.session.finish();
        self.transcript.apply(&events);
        let text = self.transcript.text();
        let confirmed_language = if self.auto && !text.trim().is_empty() {
            static_lang(self.session.lang())
        } else {
            None
        };
        debug_log(|| {
            format!(
                "final auto: lang={} text={:?}",
                self.session.lang(),
                text.trim()
            )
        });
        RecognizerOutput {
            text,
            confirmed_language,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Start,
    Stop,
    Cancel,
    Quit,
}

enum WorkerEvent {
    Command(Command),
    Audio(Vec<f32>),
}

enum SessionOutcome {
    Stopped,
    Cancelled,
    /// Press released before 200 ms while no model was loaded: exit quietly.
    ShortCold,
    /// Press released before 200 ms while warm: stay alive, emit nothing.
    ShortWarm,
    Quit,
    Error(String),
}

fn emit(message: WorkerMessage) {
    let line = message.to_line();
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    let _ = writeln!(lock, "{line}");
    let _ = lock.flush();
}

/// Duration a warm worker stays alive after the last dictation.
/// `TINYDICTATE_IDLE_TTL_MS` is a test seam for sub-second TTLs.
fn idle_ttl_from_config(idle_unload_sec: u32) -> Duration {
    if let Ok(value) = std::env::var("TINYDICTATE_IDLE_TTL_MS")
        && let Ok(milliseconds) = value.trim().parse::<u64>()
    {
        return Duration::from_millis(milliseconds);
    }
    Duration::from_secs(u64::from(idle_unload_sec))
}

/// Test seam: with `TINYDICTATE_TEST_FLOOD_BYTES=<n>` the worker writes at
/// least `n` bytes to both stdout and stderr before normal operation. Used by
/// `tests/worker_ipc.rs` to prove concurrent draining avoids the 4 KB pipe
/// deadlock.
fn flood_pipes_from_env() {
    let Ok(value) = std::env::var("TINYDICTATE_TEST_FLOOD_BYTES") else {
        return;
    };
    let Ok(total) = value.trim().parse::<usize>() else {
        return;
    };
    let stdout_line = format!("X\t{}\n", "a".repeat(96));
    let stderr_line = format!("flood stderr payload {}\n", "b".repeat(80));
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut written = 0usize;
    while written < total {
        if out.write_all(stdout_line.as_bytes()).is_err() {
            break;
        }
        written += stdout_line.len();
    }
    let _ = out.flush();
    drop(out);
    let stderr = std::io::stderr();
    let mut err = stderr.lock();
    let mut written = 0usize;
    while written < total {
        if err.write_all(stderr_line.as_bytes()).is_err() {
            break;
        }
        written += stderr_line.len();
    }
    let _ = err.flush();
}

/// Audio source for one recording: the real microphone or, in tests, a WAV.
/// The fields are never read directly; holding the value keeps the capture
/// alive and dropping it closes the microphone / stops the mock feeder.
#[expect(
    dead_code,
    reason = "capture handles are only held as RAII guards until dropped"
)]
enum Capture {
    Live(audio::Capture),
    Mock(MockCapture),
}

/// Deterministic microphone replacement paced in real time. Dropping it stops
/// the feeder thread, mirroring how dropping the live stream closes the mic.
struct MockCapture {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl MockCapture {
    fn start(path: &Path, tx: Sender<WorkerEvent>) -> Result<Self, String> {
        let bytes = std::fs::read(path)
            .map_err(|e| format!("mock audio: reading {}: {e}", path.display()))?;
        let wav = crate::wav::read_wav(&bytes)?;
        let samples = if wav.rate == audio::TARGET_RATE {
            wav.samples
        } else {
            audio::resample_mono(&wav.samples, wav.rate)
        };
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            // 20 ms chunks (320 samples) paced like a microphone so short-press
            // and warm-start timings behave the same as with real audio.
            for chunk in samples.chunks(320) {
                if thread_stop.load(Ordering::Relaxed) {
                    break;
                }
                if tx.send(WorkerEvent::Audio(chunk.to_vec())).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for MockCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Opens the real microphone, or the WAV named by `TINYDICTATE_MOCK_AUDIO`
/// when tests need a microphone-free audio source.
fn start_capture(tx: Sender<WorkerEvent>) -> Result<Capture, String> {
    if let Ok(path) = std::env::var("TINYDICTATE_MOCK_AUDIO") {
        let path = path.trim();
        if !path.is_empty() {
            return MockCapture::start(Path::new(path), tx).map(Capture::Mock);
        }
    }
    let capture = audio::start_capture(move |chunk| {
        let _ = tx.send(WorkerEvent::Audio(chunk));
    })?;
    Ok(Capture::Live(capture))
}

/// Entry point of the worker process:
/// `tinydictate --worker <models> <fa|en|auto> <idle_unload_sec> [auto_fallback]`.
/// `auto_fallback` is the remembered starting language for auto mode (`fa` or `en`).
pub fn run_worker(
    models_dir: &Path,
    language: &str,
    idle_unload_sec: u32,
    auto_fallback: &str,
) -> Result<(), String> {
    check_language(language)?;
    let idle_ttl = idle_ttl_from_config(idle_unload_sec);
    flood_pipes_from_env();
    let mut auto_fallback: &'static str = if auto_fallback == "en" { "en" } else { "fa" };

    let (event_tx, event_rx) = mpsc::channel::<WorkerEvent>();
    spawn_stdin_commands(event_tx.clone());

    let mut models: Option<Models> = None;
    let mut idle_deadline: Option<Instant> = None;

    loop {
        // Wait for the next `start`; while warm, exit after the idle TTL.
        let command = match idle_deadline {
            Some(deadline) => {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                match event_rx.recv_timeout(deadline - now) {
                    Ok(WorkerEvent::Command(command)) => Some(command),
                    Ok(WorkerEvent::Audio(_)) => continue,
                    Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            None => match event_rx.recv() {
                Ok(WorkerEvent::Command(command)) => Some(command),
                Ok(WorkerEvent::Audio(_)) => continue,
                Err(_) => break,
            },
        };

        match command {
            Some(Command::Start) => {
                let outcome = record_once(
                    &event_tx,
                    &event_rx,
                    models_dir,
                    language,
                    &mut auto_fallback,
                    &mut models,
                );
                match outcome {
                    SessionOutcome::Stopped | SessionOutcome::Cancelled => {
                        emit(WorkerMessage::Status(Status::Idle));
                        if idle_ttl.is_zero() {
                            break;
                        }
                        idle_deadline = Some(Instant::now() + idle_ttl);
                    }
                    SessionOutcome::ShortWarm => {
                        emit(WorkerMessage::Status(Status::Idle));
                        if idle_ttl.is_zero() {
                            break;
                        }
                        idle_deadline = Some(Instant::now() + idle_ttl);
                    }
                    SessionOutcome::ShortCold => {
                        emit(WorkerMessage::Status(Status::Idle));
                        break;
                    }
                    SessionOutcome::Error(message) => {
                        emit(WorkerMessage::Error(message));
                        emit(WorkerMessage::Status(Status::Idle));
                        if models.is_none() || idle_ttl.is_zero() {
                            break;
                        }
                        idle_deadline = Some(Instant::now() + idle_ttl);
                    }
                    SessionOutcome::Quit => break,
                }
            }
            Some(Command::Quit) | None => break,
            // Stray stop/cancel while idle: nothing to do.
            Some(Command::Stop) | Some(Command::Cancel) => {}
        }
    }
    Ok(())
}

/// Handles one `start ... stop/cancel` cycle. Models are loaded on demand and
/// kept in `models` across cycles.
fn record_once(
    event_tx: &Sender<WorkerEvent>,
    event_rx: &Receiver<WorkerEvent>,
    models_dir: &Path,
    language: &str,
    auto_fallback: &mut &'static str,
    models: &mut Option<Models>,
) -> SessionOutcome {
    let capture = match start_capture(event_tx.clone()) {
        Ok(capture) => capture,
        Err(error) => return SessionOutcome::Error(error),
    };
    let mut capture = Some(capture);

    let mut pending: Vec<f32> = Vec::new();
    let mut stop_received = false;
    while pending.len() < LOAD_AFTER_SAMPLES {
        match event_rx.recv() {
            Ok(WorkerEvent::Audio(chunk)) => pending.extend(chunk),
            Ok(WorkerEvent::Command(Command::Stop)) => {
                stop_received = true;
                break;
            }
            Ok(WorkerEvent::Command(Command::Cancel)) => {
                drop(capture.take());
                return SessionOutcome::Cancelled;
            }
            Ok(WorkerEvent::Command(Command::Quit)) => {
                drop(capture.take());
                return SessionOutcome::Quit;
            }
            Ok(WorkerEvent::Command(Command::Start)) => {}
            Err(_) => {
                drop(capture.take());
                return SessionOutcome::Quit;
            }
        }
    }

    // A tap shorter than 200 ms produces nothing. Cold: exit without loading
    // anything; warm: stay alive for the next dictation.
    if stop_received && pending.len() < MIN_SAMPLES {
        drop(capture.take());
        return if models.is_some() {
            SessionOutcome::ShortWarm
        } else {
            SessionOutcome::ShortCold
        };
    }

    if let Err(error) = load_engine(models_dir, language, models) {
        drop(capture.take());
        return SessionOutcome::Error(error);
    }
    let Some(models_ref) = models.as_ref() else {
        drop(capture.take());
        return SessionOutcome::Error("model unavailable".to_string());
    };
    let mut recognizer = match Recognizer::new(models_ref, language, auto_fallback) {
        Ok(recognizer) => recognizer,
        Err(error) => {
            drop(capture.take());
            return SessionOutcome::Error(error);
        }
    };
    recognizer.push(&pending);

    if stop_received {
        // 200-250 ms press: enough audio, stop already received during the
        // initial buffering. Finish right away without entering the loop.
        drop(capture.take());
        emit(WorkerMessage::Status(Status::Processing));
        drain_audio(event_rx, &mut recognizer);
        emit_finished(recognizer.finish(), auto_fallback);
        return SessionOutcome::Stopped;
    }

    emit(WorkerMessage::Status(Status::Listening));
    let mut last_live = String::new();
    let mut last_emit: Option<Instant> = None;
    loop {
        match event_rx.recv_timeout(Duration::from_millis(20)) {
            Ok(WorkerEvent::Audio(chunk)) => {
                recognizer.push(&chunk);
                let live = recognizer.live_text();
                let due = last_emit.is_none_or(|at| at.elapsed() >= LIVE_TEXT_INTERVAL);
                if due && live != last_live {
                    emit(WorkerMessage::Partial(live.clone()));
                    last_live = live;
                    last_emit = Some(Instant::now());
                }
            }
            Ok(WorkerEvent::Command(Command::Stop)) => {
                emit(WorkerMessage::Status(Status::Processing));
                drop(capture.take());
                drain_audio(event_rx, &mut recognizer);
                emit_finished(recognizer.finish(), auto_fallback);
                return SessionOutcome::Stopped;
            }
            Ok(WorkerEvent::Command(Command::Cancel)) => {
                drop(capture.take());
                drop(recognizer);
                return SessionOutcome::Cancelled;
            }
            Ok(WorkerEvent::Command(Command::Quit)) => {
                drop(capture.take());
                drop(recognizer);
                return SessionOutcome::Quit;
            }
            Ok(WorkerEvent::Command(Command::Start)) => {}
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                drop(capture.take());
                drop(recognizer);
                return SessionOutcome::Quit;
            }
        }
    }
}

/// Emits the final transcript, then the language auto mode was sure about (if
/// any) so the tray can remember it for the next dictation.
fn emit_finished(finished: RecognizerOutput, auto_fallback: &mut &'static str) {
    emit(WorkerMessage::Final(finished.text));
    if let Some(language) = finished.confirmed_language {
        *auto_fallback = language;
        emit(WorkerMessage::Language(language.to_string()));
    }
}

/// Consumes audio chunks that were queued before/around the stop command.
fn drain_audio(event_rx: &Receiver<WorkerEvent>, recognizer: &mut Recognizer<'_>) {
    while let Ok(event) = event_rx.try_recv() {
        if let WorkerEvent::Audio(chunk) = event {
            recognizer.push(&chunk);
        }
    }
}

fn load_engine(
    models_dir: &Path,
    language: &str,
    models: &mut Option<Models>,
) -> Result<(), String> {
    let threads = thread_count();
    if models.is_none() {
        let mut loaded = load_models(models_dir, language)?;
        let para_path = models_dir.join("tinypar.tpar");
        if para_path.is_file()
            && let Err(error) = loaded.set_para_file(Some(&para_path))
        {
            log(&format!("tinypar skipped: {error}"));
        }
        loaded.set_threads(threads);
        *models = Some(loaded);
    }
    Ok(())
}

/// Debug helper: transcribe a WAV file and write the text to `out_path`.
/// Uses the same streaming recognizer (and language-detection checkpoints)
/// as the microphone worker.
pub fn transcribe_wav(
    wav_path: &Path,
    out_path: &Path,
    models_dir: &Path,
    language: &str,
) -> Result<(), String> {
    check_language(language)?;
    let bytes =
        std::fs::read(wav_path).map_err(|e| format!("reading {}: {e}", wav_path.display()))?;
    let wav = crate::wav::read_wav(&bytes)?;
    let samples = if wav.rate == audio::TARGET_RATE {
        wav.samples
    } else {
        audio::resample_mono(&wav.samples, wav.rate)
    };

    let mut models = load_models(models_dir, language)?;
    let para_path = models_dir.join("tinypar.tpar");
    if para_path.is_file() {
        let _ = models.set_para_file(Some(&para_path));
    }
    let threads = thread_count();
    models.set_threads(threads);
    let fallback = match std::env::var("TINYDICTATE_AUTO_FALLBACK").as_deref() {
        Ok("en") => "en",
        _ => "fa",
    };
    let mut recognizer = Recognizer::new(&models, language, fallback)?;
    for chunk in samples.chunks(1600) {
        recognizer.push(chunk);
    }
    let output = recognizer.finish();
    std::fs::write(out_path, output.text.as_bytes())
        .map_err(|e| format!("writing {}: {e}", out_path.display()))?;
    Ok(())
}

fn check_language(language: &str) -> Result<(), String> {
    match language {
        "fa" | "en" | "auto" => Ok(()),
        other => Err(format!("unsupported language: {other}")),
    }
}

/// Picks the model file for a language. `en-fa.tzf` holds both languages and is
/// enough on its own; the single-language Persian model is preferred when present.
fn asr_model_path(models_dir: &Path, language: &str) -> Result<PathBuf, String> {
    let candidates: &[&str] = match language {
        "fa" => &["fa.tzf", "en-fa.tzf"],
        "en" => &["en-fa.tzf", "en-ru-uk.tzf"],
        "auto" => &["en-fa.tzf"],
        _ => &[],
    };
    for name in candidates {
        let path = models_dir.join(name);
        if path.is_file() {
            return Ok(path);
        }
    }
    Err(format!(
        "model file missing for '{language}': expected {} in {}",
        candidates.join(" or "),
        models_dir.display()
    ))
}

fn load_models(models_dir: &Path, language: &str) -> Result<Models, String> {
    let asr = asr_model_path(models_dir, language)?;
    let vad = models_dir.join("silero_vad.onnx");
    if !vad.is_file() {
        return Err(format!("model file missing: {}", vad.display()));
    }
    Models::load_file(&asr, &vad).map_err(|e| format!("model load failed: {e}"))
}

fn thread_count() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().min(8))
        .unwrap_or(4)
}

/// Reads worker commands from stdin and forwards them to the worker loop.
fn spawn_stdin_commands(tx: Sender<WorkerEvent>) {
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut reader = BufReader::new(stdin.lock());
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let command = match line.trim() {
                        "start" => Some(Command::Start),
                        "stop" => Some(Command::Stop),
                        "cancel" => Some(Command::Cancel),
                        "quit" => Some(Command::Quit),
                        _ => None,
                    };
                    if let Some(command) = command
                        && tx.send(WorkerEvent::Command(command)).is_err()
                    {
                        break;
                    }
                }
            }
        }
        let _ = tx.send(WorkerEvent::Command(Command::Quit));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, join: bool) -> Word {
        Word {
            text: text.to_string(),
            start: 0.0,
            end: 0.0,
            join,
        }
    }

    #[test]
    fn joins_words_with_spaces_unless_join_is_set() {
        let words = vec![
            word("سلام", false),
            word("دنیا", false),
            word("!", true),
            word(" ", false),
        ];
        assert_eq!(join_words(&words), "سلام دنیا!");
    }

    #[test]
    fn replace_overrides_committed_words() {
        let mut transcript = Transcript::default();
        transcript.apply(&[Event::Commit(vec![word("سلام", false)])]);
        transcript.apply(&[Event::Replace(vec![
            word("سلام", false),
            word("دنیا", false),
        ])]);
        assert_eq!(transcript.text(), "سلام دنیا");
    }

    #[test]
    fn live_text_combines_committed_and_partial_words() {
        let mut transcript = Transcript::default();
        transcript.apply(&[Event::Commit(vec![word("سلام", false), word("دنیا", false)])]);
        transcript.apply(&[Event::Partial {
            open: vec![word("این", false), word("یک", false)],
            tail: vec![word("تست", false)],
        }]);
        assert_eq!(transcript.live_text(), "سلام دنیا این یک تست");
        // A commit clears the previous partial words.
        transcript.apply(&[Event::Commit(vec![word("است", false), word(".", true)])]);
        assert_eq!(transcript.live_text(), "سلام دنیا است.");
        // A partial replaces the previous partial.
        transcript.apply(&[Event::Partial {
            open: vec![word("بعدی", false)],
            tail: vec![],
        }]);
        assert_eq!(transcript.live_text(), "سلام دنیا است. بعدی");
    }

    #[test]
    fn partial_words_never_leak_into_final_text() {
        let mut transcript = Transcript::default();
        transcript.apply(&[Event::Commit(vec![word("سلام", false)])]);
        transcript.apply(&[Event::Partial {
            open: vec![word("ناتمام", false)],
            tail: vec![],
        }]);
        assert_eq!(transcript.text(), "سلام");
    }

    #[test]
    fn language_validation_accepts_bundled_modes() {
        assert!(check_language("fa").is_ok());
        assert!(check_language("en").is_ok());
        assert!(check_language("auto").is_ok());
        assert!(check_language("de").is_err());
    }

    #[test]
    fn input_agc_boosts_quiet_speech_and_leaves_loud_speech_alone() {
        let quiet: Vec<f32> = (0..AUTO_CHUNK_SAMPLES)
            .map(|i| 0.01 * (i as f32 * 0.2).sin())
            .collect();
        let quiet_rms = |samples: &[f32]| {
            (samples.iter().map(|v| v * v).sum::<f32>() / samples.len() as f32).sqrt()
        };
        let in_rms = quiet_rms(&quiet);
        let mut agc = InputAgc::new();
        let mut out = Vec::new();
        for _ in 0..8 {
            out.extend(agc.process(&quiet));
        }
        let out_rms = quiet_rms(&out);
        assert!(
            out_rms > in_rms * 2.0,
            "quiet speech was not boosted enough: {in_rms} -> {out_rms}"
        );
        assert!(out.iter().all(|v| v.abs() <= 1.0));

        let loud: Vec<f32> = (0..AUTO_CHUNK_SAMPLES)
            .map(|i| 0.2 * (i as f32 * 0.2).sin())
            .collect();
        let mut agc = InputAgc::new();
        let processed = agc.process(&loud);
        assert_eq!(processed.len(), loud.len());
        assert!(
            processed
                .iter()
                .zip(&loud)
                .all(|(a, b)| (a - b).abs() < 1e-6)
        );
        assert!(agc.process(&[]).is_empty());
    }

    #[test]
    fn static_language_codes_map_only_fa_and_en() {
        assert_eq!(static_lang("fa"), Some("fa"));
        assert_eq!(static_lang("en"), Some("en"));
        assert_eq!(static_lang("de"), None);
    }
}
