//! Line protocol between the tray controller and the warm worker process.
//!
//! Controller -> worker (stdin, one command per line): `start`, `stop`,
//! `cancel`, `quit`.
//!
//! Worker -> controller (stdout, one message per line, tab separated fields
//! with `\\`, `\t`, `\n`, `\r` escaped):
//! - `S\tlistening` / `S\tprocessing` / `S\tidle`
//! - `P\t<live text>`
//! - `F\t<final text>`
//! - `E\t<error message>`
//! - `L\t<fa|en>` (auto mode's final pass ended in this language; remember it)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Listening,
    Processing,
    Idle,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Listening => "listening",
            Status::Processing => "processing",
            Status::Idle => "idle",
        }
    }

    pub fn parse(text: &str) -> Option<Status> {
        match text {
            "listening" => Some(Status::Listening),
            "processing" => Some(Status::Processing),
            "idle" => Some(Status::Idle),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerMessage {
    Status(Status),
    Partial(String),
    Final(String),
    Error(String),
    /// Auto mode's final pass ended in this spoken language; remember it for
    /// the next dictation (`fa` or `en`).
    Language(String),
}

impl WorkerMessage {
    /// Formats the message as one protocol line (without the trailing newline).
    pub fn to_line(&self) -> String {
        match self {
            WorkerMessage::Status(status) => format!("S\t{}", status.as_str()),
            WorkerMessage::Partial(text) => format!("P\t{}", escape_field(text)),
            WorkerMessage::Final(text) => format!("F\t{}", escape_field(text)),
            WorkerMessage::Error(text) => format!("E\t{}", escape_field(text)),
            WorkerMessage::Language(code) => format!("L\t{}", escape_field(code)),
        }
    }
}

/// Parses one stdout line from the worker. Unknown or malformed lines are ignored.
pub fn parse_worker_line(line: &str) -> Option<WorkerMessage> {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let (tag, field) = match line.split_once('\t') {
        Some((tag, field)) => (tag, field),
        None => (line, ""),
    };
    match tag {
        "S" => Status::parse(field).map(WorkerMessage::Status),
        "P" => Some(WorkerMessage::Partial(unescape_field(field))),
        "F" => Some(WorkerMessage::Final(unescape_field(field))),
        "E" => Some(WorkerMessage::Error(unescape_field(field))),
        "L" => {
            let code = unescape_field(field);
            matches!(code.as_str(), "fa" | "en").then_some(WorkerMessage::Language(code))
        }
        _ => None,
    }
}

/// Escapes backslash and control characters so a field stays on one line.
pub fn escape_field(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out
}

/// Inverse of [`escape_field`]. Unknown escapes are kept literally.
pub fn unescape_field(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_round_trips_special_characters() {
        let original = "خط اول\nخط\tدوم \\ مسیر\rپایان";
        let escaped = escape_field(original);
        assert!(!escaped.contains('\n'));
        assert!(!escaped.contains('\t'));
        assert!(!escaped.contains('\r'));
        assert_eq!(unescape_field(&escaped), original);
    }

    #[test]
    fn unescape_keeps_unknown_escapes_literally() {
        assert_eq!(unescape_field("a\\qb"), "a\\qb");
        assert_eq!(unescape_field("tail\\"), "tail\\");
    }

    #[test]
    fn status_lines_parse() {
        assert_eq!(
            parse_worker_line("S\tlistening"),
            Some(WorkerMessage::Status(Status::Listening))
        );
        assert_eq!(
            parse_worker_line("S\tprocessing"),
            Some(WorkerMessage::Status(Status::Processing))
        );
        assert_eq!(
            parse_worker_line("S\tidle\r"),
            Some(WorkerMessage::Status(Status::Idle))
        );
        assert_eq!(parse_worker_line("S\tunknown"), None);
        assert_eq!(parse_worker_line(""), None);
        assert_eq!(parse_worker_line("X\tfoo"), None);
    }

    #[test]
    fn text_messages_round_trip() {
        for message in [
            WorkerMessage::Partial("سلام دنیا\tزنده".to_string()),
            WorkerMessage::Final("سلام\nدنیا \\ تست".to_string()),
            WorkerMessage::Error("model file missing: x".to_string()),
            WorkerMessage::Final(String::new()),
            WorkerMessage::Language("en".to_string()),
            WorkerMessage::Language("fa".to_string()),
        ] {
            let line = message.to_line();
            assert!(!line.contains('\n'));
            assert_eq!(parse_worker_line(&line), Some(message));
        }
        assert_eq!(parse_worker_line("L\tde"), None);
        assert_eq!(parse_worker_line("L\t"), None);
    }
}
