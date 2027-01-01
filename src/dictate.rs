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

use tinyasr::lid;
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

/// Automatic mode processes audio in 20 ms sub-chunks so pause boundaries never
/// cut a word in the middle.
const AUTO_CHUNK_SAMPLES: usize = SAMPLE_RATE / 50;
/// Minimum speech before tinylid may switch the active segment language during
/// streaming, and the probability required at each speech-length step (the
/// "sure" table from Telegram's tinylid integration): below 1 s detection is
/// never trusted; later checks hear more and may lower the bar.
const CHECKPOINTS: [f32; 5] = [1.0, 2.0, 5.0, 10.0, 20.0];
/// Once a language has been confirmed for the active segment, switching away
/// from it needs this much confidence (the "no flip-flop" rule). Without it
/// fa/en detection bounces back and forth mid-sentence.
const CONFIRMED_SWITCH_THRESHOLD: f32 = 0.80;
/// Auto mode closes the active segment after this much trailing non-speech once
/// it has heard enough speech to identify the segment language.
const SEGMENT_TRAILING_SILENCE: usize = SAMPLE_RATE * 55 / 100; // 0.55 s
/// Minimum voiced speech in a segment before a pause may close it.
const MIN_SEGMENT_SPEECH: usize = SAMPLE_RATE; // 1.0 s
/// Shortest speech accepted for a final language verdict (Telegram: 500 ms).
const MIN_FINAL_SPEECH_SECS: f32 = 0.5;
/// Route-among (decoding both languages) is limited to short segments so a long
/// dictation never pays double CPU at the end.
const MAX_ROUTE_AMONG_AUDIO_SECS: f32 = 8.0;
/// A language must have at least this probability to take part in route-among.
const ROUTE_AMONG_MIN_PROB: f32 = 0.10;

/// Confidence required to call `code` sure after `speech_secs` of voiced
/// speech. `None` below one second: tinylid is not trustworthy there.
fn sure_threshold(speech_secs: f32) -> Option<f32> {
    if speech_secs < 1.0 {
        None
    } else if speech_secs < 2.0 {
        Some(0.85)
    } else if speech_secs < 5.0 {
        Some(0.75)
    } else if speech_secs < 10.0 {
        Some(0.60)
    } else {
        Some(0.50)
    }
}

/// Final verdict threshold for a segment after the microphone was released:
/// at least 500 ms of speech, with the bar capped at 60% (50% after 10 s).
fn final_threshold(speech_secs: f32) -> Option<f32> {
    if speech_secs < MIN_FINAL_SPEECH_SECS {
        None
    } else if speech_secs < 10.0 {
        Some(0.60)
    } else {
        Some(0.50)
    }
}

/// Probability needed to move to another language. Before the active segment
/// has confirmed a language the step threshold applies; afterwards the 80%
/// no-flip-flop rule wins.
fn switch_threshold(confirmed: bool, step_threshold: f32) -> f32 {
    if confirmed {
        CONFIRMED_SWITCH_THRESHOLD
    } else {
        step_threshold
    }
}

/// tinylid probabilities restricted to the two languages TinyDictate supports.
/// `other` mass is deliberately left out: `final_threshold` and
/// `ROUTE_AMONG_MIN_PROB` are meant to see a low top probability when the
/// speech is neither Persian nor English.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct LanguageProbs {
    fa: f32,
    en: f32,
}

impl LanguageProbs {
    fn top(self) -> Option<(&'static str, f32)> {
        if self.fa <= 0.0 && self.en <= 0.0 {
            None
        } else if self.en > self.fa {
            Some(("en", self.en))
        } else {
            Some(("fa", self.fa))
        }
    }

    fn has_both(self) -> bool {
        self.fa >= ROUTE_AMONG_MIN_PROB && self.en >= ROUTE_AMONG_MIN_PROB
    }
}

/// Runs tinylid on the speech-only part of `audio` (Silero VAD removes silence
/// and noise) and restricts the probabilities to `fa` and `en`.
fn language_probs(detector: &lid::Model, audio: &[f32], mode: lid::Mode) -> Option<LanguageProbs> {
    let speech = detector.speech(audio)?;
    if speech.is_empty() {
        return None;
    }
    let all = detector.predict(&speech, mode);
    let restricted = detector.restrict(&all, &["fa", "en"]);
    let mut probs = LanguageProbs::default();
    for (language, probability) in detector.languages().iter().zip(restricted.iter()) {
        match language.as_str() {
            "fa" => probs.fa = *probability,
            "en" => probs.en = *probability,
            _ => {}
        }
    }
    (probs.fa > 0.0 || probs.en > 0.0).then_some(probs)
}

const PERSIAN_MARKERS: &[&str] = &[
    "و",
    "در",
    "به",
    "از",
    "که",
    "این",
    "را",
    "با",
    "است",
    "برای",
    "می",
    "نمی",
    "یک",
    "آن",
    "تا",
    "هم",
    "بر",
    "شود",
    "کرد",
    "شد",
    "بود",
    "باید",
    "هست",
    "نیست",
    "دارد",
    "دارم",
    "داریم",
    "دارند",
    "خواهم",
    "میخواهم",
    "می‌خواهم",
    "کنم",
    "میکنم",
    "می‌کنم",
    "کنیم",
    "میکنیم",
    "می‌کنیم",
    "شده",
    "شوند",
    "های",
    "ها",
    "من",
    "تو",
    "او",
    "ما",
    "شما",
    "آنها",
    "انها",
    "چه",
    "چرا",
    "چطور",
    "کجا",
    "وقتی",
    "اگر",
    "اما",
    "ولی",
    "یا",
    "نه",
    "بله",
    "خیلی",
    "الان",
    "امروز",
    "فردا",
    "بعد",
    "قبل",
    "روی",
    "زیر",
    "بین",
    "همه",
    "هر",
    "دیگر",
    "فقط",
    "نیز",
    "چون",
    "پس",
    "باز",
    "بگیرم",
    "یاد",
    "پروژه",
    "فایل",
    "کن",
    "بده",
    "میکنه",
    "میشه",
    "نمیشه",
    "درباره",
    "طبق",
    "طور",
];

const ENGLISH_MARKERS: &[&str] = &[
    "the", "and", "to", "of", "is", "in", "it", "you", "that", "for", "on", "with", "this", "are",
    "was", "be", "as", "at", "or", "by", "from", "not", "have", "has", "do", "does", "did", "will",
    "would", "can", "could", "should", "i", "we", "they", "he", "she", "my", "your", "our",
    "please", "open", "close", "settings", "today", "tomorrow", "now", "how", "what", "why",
    "when", "where", "good", "morning", "review", "new", "before", "after", "project", "file",
    "run", "tests", "fix", "a", "an", "about", "just", "also", "there", "here", "then", "than",
    "so", "if", "but",
];

fn is_persian_letter(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF
    )
}

/// Heuristic plausibility of `text` as a transcript in `lang`: how much of its
/// alphabetic content uses that language's script plus how often its words are
/// common function words of that language. Used only to break ties when
/// tinylid is unsure and both languages were decoded.
fn transcript_fit(text: &str, lang: &str) -> f32 {
    let text = text.trim();
    if text.is_empty() {
        return -1.0;
    }
    let letters = text.chars().filter(|ch| ch.is_alphabetic()).count();
    if letters == 0 {
        return -1.0;
    }
    let (matching, markers) = if lang == "fa" {
        (
            text.chars().filter(|ch| is_persian_letter(*ch)).count(),
            PERSIAN_MARKERS,
        )
    } else {
        (
            text.chars().filter(|ch| ch.is_ascii_alphabetic()).count(),
            ENGLISH_MARKERS,
        )
    };
    let script_ratio = matching as f32 / letters as f32;
    let words: Vec<String> = text
        .split_whitespace()
        .map(|word| {
            word.trim_matches(|ch: char| !ch.is_alphabetic())
                .to_lowercase()
        })
        .filter(|word| !word.is_empty())
        .collect();
    let marker_ratio = if words.is_empty() {
        0.0
    } else {
        let hits = words
            .iter()
            .filter(|word| markers.iter().any(|marker| marker == &word.as_str()))
            .count();
        hits as f32 / words.len() as f32
    };
    2.0 * script_ratio + 1.5 * marker_ratio
}

/// Route-among decision when tinylid is unsure: compare the full decodes in
/// both languages by script/word plausibility and give tinylid's own
/// probabilities a modest extra vote.
fn choose_route_among(fa_text: &str, en_text: &str, probs: LanguageProbs) -> &'static str {
    let fa_score = transcript_fit(fa_text, "fa") + 1.5 * probs.fa;
    let en_score = transcript_fit(en_text, "en") + 1.5 * probs.en;
    if (en_score - fa_score).abs() < 0.01 {
        if probs.en > probs.fa { "en" } else { "fa" }
    } else if en_score > fa_score {
        "en"
    } else {
        "fa"
    }
}

/// Joins finalized segment transcripts with single spaces.
fn join_segments(segments: &[String]) -> String {
    let mut out = String::new();
    for segment in segments {
        let segment = segment.trim();
        if segment.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(segment);
    }
    out
}

/// Creates a session in `lang` and feeds it `audio` (without finishing it).
fn start_with_audio<'m>(
    models: &'m Models,
    lang: &str,
    audio: &[f32],
) -> Result<(Session<'m>, Transcript), String> {
    let mut session = Session::new(models, lang, Options::default())
        .map_err(|e| format!("session failed: {e}"))?;
    let mut transcript = Transcript::default();
    if !audio.is_empty() {
        let events = session.push(audio);
        transcript.apply(&events);
    }
    Ok((session, transcript))
}

/// Result of one `auto` (or fixed-language) dictation.
struct RecognizerOutput {
    text: String,
    /// The last language tinylid was sure about during this dictation, if any.
    confirmed_language: Option<&'static str>,
}

/// Streaming recognizer. In fixed modes it simply wraps one TinyASR session.
/// In `auto` mode it works on pause-delimited segments:
///
/// - a segment starts in the remembered fallback language (the last language
///   tinylid was sure about, or the configured default);
/// - within a segment, tinylid checks at 1/2/5/10/20 s of **voiced speech**;
///   once a language is confirmed, switching needs 80% (no flip-flop);
/// - after enough speech and a pause, the segment is finalized: an exact-mode
///   tinylid verdict (speech-only) picks the language, and if it is still
///   unsure both `fa` and `en` are decoded once (route-among) and compared;
/// - finalized segment text is kept, so a later language switch no longer
///   rewrites earlier text. The next segment starts from the last sure language.
struct Recognizer<'m, 'd> {
    models: &'m Models,
    session: Session<'m>,
    transcript: Transcript,
    lid: Option<&'d lid::Model>,
    meter: Option<lid::SpeechMeter<'d>>,
    /// Language of the active segment.
    lang: &'static str,
    /// Last language tinylid was sure about (starts the next segment).
    auto_fallback: &'static str,
    /// Whether the active segment's language was already confirmed as sure.
    confirmed: bool,
    /// Completed segment texts, in order.
    segments: Vec<String>,
    /// Audio of the active segment only (for replay / exact detection).
    segment_audio: Vec<f32>,
    next_checkpoint: usize,
    /// Last language tinylid was sure about in this dictation.
    confirmed_language: Option<&'static str>,
}

impl<'m, 'd> Recognizer<'m, 'd> {
    fn new(
        models: &'m Models,
        language: &str,
        lid: Option<&'d lid::Model>,
        auto_fallback: &'static str,
    ) -> Result<Self, String> {
        let auto_fallback = if auto_fallback == "en" { "en" } else { "fa" };
        let lang = match language {
            "auto" => auto_fallback,
            "fa" => "fa",
            "en" => "en",
            other => return Err(format!("unsupported language: {other}")),
        };
        let (session, transcript) = start_with_audio(models, lang, &[])?;
        let meter = lid.and_then(|detector| detector.speech_meter());
        Ok(Self {
            models,
            session,
            transcript,
            lid,
            meter,
            lang,
            auto_fallback,
            confirmed: false,
            segments: Vec::new(),
            segment_audio: Vec::new(),
            next_checkpoint: 0,
            confirmed_language: None,
        })
    }

    fn auto_mode(&self) -> bool {
        self.lid.is_some()
    }

    fn push(&mut self, chunk: &[f32]) {
        if self.auto_mode() {
            for part in chunk.chunks(AUTO_CHUNK_SAMPLES) {
                self.push_auto(part);
            }
        } else {
            let events = self.session.push(chunk);
            self.transcript.apply(&events);
        }
    }

    fn push_auto(&mut self, part: &[f32]) {
        if part.is_empty() {
            return;
        }
        self.segment_audio.extend_from_slice(part);
        if let Some(meter) = self.meter.as_mut() {
            meter.push(part);
        }
        let events = self.session.push(part);
        self.transcript.apply(&events);

        let boundary = self.meter.as_ref().is_some_and(|meter| {
            meter.speech_samples() >= MIN_SEGMENT_SPEECH
                && meter.trailing_silence_samples() >= SEGMENT_TRAILING_SILENCE
        });
        if boundary {
            debug_log(|| {
                let meter = self.meter.as_ref().unwrap();
                format!(
                    "segment boundary: speech={}ms trailing={}ms lang={} confirmed={} segments={}",
                    meter.speech_samples() * 1000 / SAMPLE_RATE,
                    meter.trailing_silence_samples() * 1000 / SAMPLE_RATE,
                    self.lang,
                    self.confirmed,
                    self.segments.len()
                )
            });
            self.finish_active_segment();
            self.reset_active_segment();
            return;
        }
        self.check_checkpoints();
    }

    fn live_text(&self) -> String {
        if !self.auto_mode() {
            return self.transcript.live_text();
        }
        let finished = join_segments(&self.segments);
        let active = self.transcript.live_text();
        match (finished.is_empty(), active.trim().is_empty()) {
            (true, _) => active,
            (false, true) => finished,
            (false, false) => format!("{finished} {}", active.trim()),
        }
    }

    /// Runs tinylid at 1/2/5/10/20 s of voiced speech in the active segment.
    fn check_checkpoints(&mut self) {
        let Some(detector) = self.lid else {
            return;
        };
        let speech_ms = self
            .meter
            .as_ref()
            .map(|meter| meter.speech_samples() * 1000 / SAMPLE_RATE)
            .unwrap_or(0);
        while let Some(&seconds) = CHECKPOINTS.get(self.next_checkpoint) {
            if (speech_ms as f32) < seconds * 1000.0 {
                break;
            }
            self.next_checkpoint += 1;
            let Some(threshold) = sure_threshold(seconds) else {
                continue;
            };
            let Some(probs) = language_probs(detector, &self.segment_audio, lid::Mode::Fast) else {
                continue;
            };
            let Some((code, probability)) = probs.top() else {
                continue;
            };
            let required = switch_threshold(self.confirmed, threshold);
            debug_log(|| {
                format!(
                    "checkpoint {seconds}s: speech_ms={speech_ms} lang={} probs=({:.3},{:.3}) top={code}:{probability:.3} required={required:.2} confirmed={}",
                    self.lang, probs.fa, probs.en, self.confirmed
                )
            });
            if probability < required {
                continue;
            }
            if code == self.lang {
                self.confirmed = true;
            } else {
                debug_log(|| format!("streaming switch {} -> {code}", self.lang));
                let _ = self.switch_active_language(code, true);
            }
        }
    }

    /// Replays the active segment in `lang` and keeps the new session open for
    /// further streaming. Returns false (and keeps the current session) when
    /// the session cannot be created.
    fn switch_active_language(&mut self, lang: &'static str, confirmed: bool) -> bool {
        match start_with_audio(self.models, lang, &self.segment_audio) {
            Ok((session, transcript)) => {
                self.session = session;
                self.transcript = transcript;
                self.lang = lang;
                self.confirmed = confirmed;
                true
            }
            Err(error) => {
                log(&error);
                false
            }
        }
    }

    /// Full-context decode of `audio` in `lang` (used for switch replays and
    /// route-among).
    fn decode_full(&self, lang: &'static str, audio: &[f32]) -> Result<String, String> {
        let (mut session, mut transcript) = start_with_audio(self.models, lang, audio)?;
        let events = session.finish();
        transcript.apply(&events);
        Ok(transcript.text())
    }

    /// Pause boundary in auto mode: starts a fresh segment in the remembered
    /// fallback language.
    fn reset_active_segment(&mut self) {
        let lang = self.auto_fallback;
        match start_with_audio(self.models, lang, &[]) {
            Ok((session, transcript)) => {
                self.session = session;
                self.transcript = transcript;
            }
            Err(error) => {
                log(&error);
                self.transcript = Transcript::default();
            }
        }
        self.lang = lang;
        self.confirmed = false;
        self.segment_audio.clear();
        self.next_checkpoint = 0;
        if let Some(meter) = self.meter.as_mut() {
            meter.reset();
        }
    }

    /// Finishes the active segment and appends its finalized text to
    /// `self.segments`. Exact-mode tinylid runs on speech-only audio; when the
    /// verdict is unsure and both languages are plausible, both are decoded and
    /// compared (`route_among`).
    fn finish_active_segment(&mut self) {
        let events = self.session.finish();
        self.transcript.apply(&events);
        let current_text = self.transcript.text();
        let current_lang = self.lang;
        let was_confirmed = self.confirmed;
        let speech_secs = self
            .meter
            .as_ref()
            .map(|meter| meter.speech_samples() as f32 / SAMPLE_RATE as f32)
            .unwrap_or(0.0);
        let audio = std::mem::take(&mut self.segment_audio);

        let mut chosen_text = current_text;
        let mut sure_language = None;

        if let Some(detector) = self.lid
            && !audio.is_empty()
            && speech_secs >= MIN_FINAL_SPEECH_SECS
            && let Some(probs) = language_probs(detector, &audio, lid::Mode::Exact)
            && let Some((top_lang, top_prob)) = probs.top()
        {
            debug_log(|| {
                format!(
                    "finalize: audio={:.2}s speech={:.2}s lang={} confirmed={} text={:?} exact=({:.3},{:.3}) top={top_lang}:{top_prob:.3}",
                    audio.len() as f32 / SAMPLE_RATE as f32,
                    speech_secs,
                    current_lang,
                    was_confirmed,
                    chosen_text,
                    probs.fa,
                    probs.en
                )
            });
            if was_confirmed {
                // No flip-flop: a confirmed language stays unless the other one
                // reaches 80% on the final full-context check.
                if top_lang != current_lang && top_prob >= CONFIRMED_SWITCH_THRESHOLD {
                    if let Ok(text) = self.decode_full(top_lang, &audio) {
                        chosen_text = text;
                        sure_language = Some(top_lang);
                    } else {
                        sure_language = Some(current_lang);
                    }
                } else {
                    sure_language = Some(current_lang);
                }
            } else if final_threshold(speech_secs).is_some_and(|bar| top_prob >= bar) {
                if top_lang == current_lang {
                    sure_language = Some(current_lang);
                } else if let Ok(text) = self.decode_full(top_lang, &audio) {
                    chosen_text = text;
                    sure_language = Some(top_lang);
                }
            } else {
                let audio_secs = audio.len() as f32 / SAMPLE_RATE as f32;
                let current_empty = chosen_text.trim().is_empty();
                if audio_secs <= MAX_ROUTE_AMONG_AUDIO_SECS
                    && (top_lang != current_lang || probs.has_both() || current_empty)
                    && let Some((picked, text)) =
                        self.route_among(&audio, current_lang, &chosen_text, probs)
                {
                    debug_log(|| format!("route_among picked {picked}: {text:?}"));
                    chosen_text = text;
                }
            }
        } else {
            debug_log(|| {
                format!(
                    "finalize skipped: audio={} speech={speech_secs:.2}s lid={}",
                    audio.len(),
                    self.lid.is_some()
                )
            });
        }

        let trimmed = chosen_text.trim();
        debug_log(|| {
            format!(
                "segment finalized: text={trimmed:?} sure={sure_language:?} auto_fallback={}",
                self.auto_fallback
            )
        });
        if !trimmed.is_empty() {
            self.segments.push(trimmed.to_string());
        }
        if let Some(language) = sure_language {
            self.auto_fallback = language;
            self.confirmed_language = Some(language);
        }
    }

    /// Telegram's `routeAmong` in a single-language engine: decode the segment
    /// in both languages (reusing the current language's transcript) and let
    /// the script/word heuristic choose. Only called when tinylid is unsure and
    /// both languages have at least 10% probability.
    fn route_among(
        &self,
        audio: &[f32],
        current_lang: &'static str,
        current_text: &str,
        probs: LanguageProbs,
    ) -> Option<(&'static str, String)> {
        let fa_text = if current_lang == "fa" {
            current_text.to_string()
        } else {
            self.decode_full("fa", audio).ok()?
        };
        let en_text = if current_lang == "en" {
            current_text.to_string()
        } else {
            self.decode_full("en", audio).ok()?
        };
        let language = choose_route_among(&fa_text, &en_text, probs);
        let text = if language == "fa" { fa_text } else { en_text };
        Some((language, text))
    }

    fn finish(mut self) -> RecognizerOutput {
        if !self.auto_mode() {
            let events = self.session.finish();
            self.transcript.apply(&events);
            return RecognizerOutput {
                text: self.transcript.text(),
                confirmed_language: None,
            };
        }
        if !self.segment_audio.is_empty() {
            self.finish_active_segment();
        }
        RecognizerOutput {
            text: join_segments(&self.segments),
            confirmed_language: self.confirmed_language,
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
/// `auto_fallback` is the last language tinylid was sure about (`fa` or `en`).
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
    let mut detector: Option<lid::Model> = None;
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
                    &mut detector,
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
/// kept in `models`/`detector` across cycles.
fn record_once(
    event_tx: &Sender<WorkerEvent>,
    event_rx: &Receiver<WorkerEvent>,
    models_dir: &Path,
    language: &str,
    auto_fallback: &mut &'static str,
    models: &mut Option<Models>,
    detector: &mut Option<lid::Model>,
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

    if let Err(error) = load_engine(models_dir, language, models, detector) {
        drop(capture.take());
        return SessionOutcome::Error(error);
    }
    let Some(models_ref) = models.as_ref() else {
        drop(capture.take());
        return SessionOutcome::Error("model unavailable".to_string());
    };
    let mut recognizer =
        match Recognizer::new(models_ref, language, detector.as_ref(), auto_fallback) {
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
fn drain_audio(event_rx: &Receiver<WorkerEvent>, recognizer: &mut Recognizer<'_, '_>) {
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
    detector: &mut Option<lid::Model>,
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
    if language == "auto" && detector.is_none() {
        *detector = Some(load_lid_model(models_dir, threads)?);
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
    let detector = if language == "auto" {
        Some(load_lid_model(models_dir, threads)?)
    } else {
        None
    };
    let fallback = match std::env::var("TINYDICTATE_AUTO_FALLBACK").as_deref() {
        Ok("en") => "en",
        _ => "fa",
    };
    let mut recognizer = Recognizer::new(&models, language, detector.as_ref(), fallback)?;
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

/// Loads tinylid (spoken language identification) and attaches the VAD model so
/// only actual speech is considered.
fn load_lid_model(models_dir: &Path, threads: usize) -> Result<lid::Model, String> {
    let lid_path = models_dir.join("tinylid.bin");
    if !lid_path.is_file() {
        return Err(format!("model file missing: {}", lid_path.display()));
    }
    let vad_path = models_dir.join("silero_vad.onnx");
    let vad =
        std::fs::read(&vad_path).map_err(|e| format!("reading {}: {e}", vad_path.display()))?;
    let mut model = lid::Model::from_file(&lid_path)
        .map_err(|e| format!("language detector load failed: {e}"))?;
    model
        .set_vad(&vad)
        .map_err(|e| format!("language detector VAD failed: {e}"))?;
    model.set_threads(threads);
    Ok(model)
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
    fn sure_thresholds_follow_voiced_speech() {
        assert_eq!(sure_threshold(0.99), None);
        assert_eq!(sure_threshold(1.0), Some(0.85));
        assert_eq!(sure_threshold(1.99), Some(0.85));
        assert_eq!(sure_threshold(2.0), Some(0.75));
        assert_eq!(sure_threshold(5.0), Some(0.60));
        assert_eq!(sure_threshold(10.0), Some(0.50));
        assert_eq!(final_threshold(0.49), None);
        assert_eq!(final_threshold(0.50), Some(0.60));
        assert_eq!(final_threshold(9.99), Some(0.60));
        assert_eq!(final_threshold(10.0), Some(0.50));
        assert_eq!(switch_threshold(false, 0.75), 0.75);
        assert_eq!(switch_threshold(true, 0.60), 0.80);
        assert_eq!(switch_threshold(true, 0.85), 0.80);
    }

    #[test]
    fn transcript_fit_prefers_matching_script_and_words() {
        let persian = "من فردا به پروژه می‌روم";
        let english = "Please open the settings.";
        assert!(transcript_fit(persian, "fa") > transcript_fit(persian, "en"));
        assert!(transcript_fit(english, "en") > transcript_fit(english, "fa"));
        assert!(transcript_fit("", "fa") < 0.0);
        assert!(transcript_fit("12345", "en") < 0.0);
    }

    #[test]
    fn route_among_prefers_plausible_decode_when_lid_is_unsure() {
        // tinylid slightly prefers Persian, but the Persian decode is gibberish
        // while the English decode is clean English.
        let leaning_fa = LanguageProbs { fa: 0.55, en: 0.45 };
        assert_eq!(
            choose_route_among("اوپن ده ستینگس", "Open the settings.", leaning_fa),
            "en"
        );
        // Conversely a Persian sentence wins over its Latin transliteration.
        let meshed = LanguageProbs { fa: 0.55, en: 0.45 };
        assert_eq!(
            choose_route_among(
                "من فردا به پروژه می‌روم",
                "man farda be prozhe miravam",
                meshed
            ),
            "fa"
        );
    }

    #[test]
    fn language_probs_top_and_route_among_gate() {
        let both = LanguageProbs { fa: 0.42, en: 0.38 };
        assert_eq!(both.top(), Some(("fa", 0.42)));
        assert!(both.has_both());
        let only_fa = LanguageProbs { fa: 0.80, en: 0.05 };
        assert_eq!(only_fa.top(), Some(("fa", 0.80)));
        assert!(!only_fa.has_both());
        assert_eq!(LanguageProbs::default().top(), None);
    }

    #[test]
    fn finalized_segments_join_with_single_spaces() {
        let segments = vec![
            "  سلام دنیا  ".to_string(),
            String::new(),
            "Open the settings.".to_string(),
        ];
        assert_eq!(join_segments(&segments), "سلام دنیا Open the settings.");
        assert_eq!(join_segments(&[]), "");
    }
}
