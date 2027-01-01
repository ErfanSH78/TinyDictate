//! Integration tests for the real `tinydictate.exe --worker` process.
//!
//! Audio comes from a WAV file generated in the test itself (microphone-free)
//! through the `TINYDICTATE_MOCK_AUDIO` seam; the warm-worker TTL is shortened
//! with `TINYDICTATE_IDLE_TTL_MS`. No test needs a physical microphone or an
//! external file.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_tinydictate");

fn models_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("models")
}

/// Writes a 16 kHz mono PCM16 WAV of silence to the temp directory.
fn mock_wav(tag: &str, seconds: f32) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "tinydictate_test_{}_{}.wav",
        std::process::id(),
        tag
    ));
    let sample_rate = 16_000u32;
    let samples = (sample_rate as f32 * seconds) as usize;
    let data_len = samples * 2;
    let mut bytes = Vec::with_capacity(44 + data_len);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(data_len as u32).to_le_bytes());
    bytes.resize(44 + data_len, 0);
    fs::write(&path, bytes).expect("write mock wav");
    path
}

fn worker_command(args: &[&str], envs: &[(&str, &str)]) -> Command {
    let mut command = Command::new(EXE);
    command
        .arg("--worker")
        .arg(models_dir())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in envs {
        command.env(key, value);
    }
    command
}

/// Line-oriented harness for protocol tests. Both pipes are drained on
/// background threads, mirroring what the tray controller does.
struct Worker {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    stderr: Arc<Mutex<String>>,
}

impl Worker {
    fn spawn(args: &[&str], envs: &[(&str, &str)]) -> Self {
        let mut child = worker_command(args, envs).spawn().expect("spawn worker");
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("stdout pipe");
        let stderr_pipe = child.stderr.take().expect("stderr pipe");
        let (line_tx, lines) = mpsc::channel::<String>();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if line_tx.send(line).is_err() {
                    break;
                }
            }
        });
        let stderr = Arc::new(Mutex::new(String::new()));
        let stderr_store = Arc::clone(&stderr);
        thread::spawn(move || {
            for line in BufReader::new(stderr_pipe).lines().map_while(Result::ok) {
                if let Ok(mut buffer) = stderr_store.lock() {
                    buffer.push_str(&line);
                    buffer.push('\n');
                }
            }
        });
        Self {
            child,
            stdin,
            lines,
            stderr,
        }
    }

    fn send(&mut self, command: &str) {
        let stdin = self.stdin.as_mut().expect("stdin still open");
        writeln!(stdin, "{command}").expect("write command");
        stdin.flush().expect("flush command");
    }

    fn close_stdin(&mut self) {
        self.stdin.take();
    }

    /// Collects lines until `predicate` matches or `timeout` elapses.
    fn collect_until(&self, predicate: impl Fn(&str) -> bool, timeout: Duration) -> Vec<String> {
        let deadline = Instant::now() + timeout;
        let mut collected = Vec::new();
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            if remaining.is_zero() {
                break;
            }
            match self.lines.recv_timeout(remaining) {
                Ok(line) => {
                    let matched = predicate(&line);
                    collected.push(line);
                    if matched {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        collected
    }

    fn wait_exit(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return Some(status),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        return None;
                    }
                    thread::sleep(Duration::from_millis(15));
                }
                Err(_) => return None,
            }
        }
    }

    fn stderr_text(&self) -> String {
        self.stderr
            .lock()
            .map(|text| text.clone())
            .unwrap_or_default()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn cold_short_press_emits_only_idle_and_exits_without_loading_models() {
    let wav = mock_wav("cold_short", 1.5);
    let wav_str = wav.to_string_lossy().into_owned();
    let mut worker = Worker::spawn(
        &["en", "5"],
        &[("TINYDICTATE_MOCK_AUDIO", wav_str.as_str())],
    );
    thread::sleep(Duration::from_millis(120));

    let started = Instant::now();
    worker.send("start");
    thread::sleep(Duration::from_millis(60));
    worker.send("stop");

    let lines = worker.collect_until(|line| line == "S\tidle", Duration::from_secs(3));
    assert_eq!(lines, vec!["S\tidle".to_string()]);

    let status = worker
        .wait_exit(Duration::from_secs(3))
        .expect("cold short press should exit the worker");
    assert!(status.success(), "worker failed: {status:?}");
    // No model was loaded: the whole exchange finishes far faster than a load.
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "cold short press took {:?}",
        started.elapsed()
    );
    assert!(worker.stderr_text().trim().is_empty());
    let _ = fs::remove_file(wav);
}

#[test]
fn warm_worker_serves_two_cycles_then_exits_after_short_ttl() {
    let wav = mock_wav("warm_cycles", 2.0);
    let wav_str = wav.to_string_lossy().into_owned();
    let mut worker = Worker::spawn(
        &["auto", "45"],
        &[
            ("TINYDICTATE_MOCK_AUDIO", wav_str.as_str()),
            ("TINYDICTATE_IDLE_TTL_MS", "500"),
        ],
    );
    thread::sleep(Duration::from_millis(120));

    // Cycle 1: cold start, stop after enough audio for a real session.
    let cold_started = Instant::now();
    worker.send("start");
    let lines = worker.collect_until(|line| line == "S\tlistening", Duration::from_secs(15));
    assert!(
        lines.iter().any(|line| line == "S\tlistening"),
        "cold start lines: {lines:?}"
    );
    let cold_elapsed = cold_started.elapsed();
    thread::sleep(Duration::from_millis(350));
    worker.send("stop");
    let lines = worker.collect_until(|line| line == "S\tidle", Duration::from_secs(15));
    assert!(
        lines.iter().any(|line| line == "S\tprocessing"),
        "stop lines: {lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.starts_with("F\t")),
        "missing final line: {lines:?}"
    );
    assert_eq!(lines.last().map(String::as_str), Some("S\tidle"));

    // Cycle 2: the same (still warm) worker serves another dictation.
    let warm_started = Instant::now();
    worker.send("start");
    let lines = worker.collect_until(|line| line == "S\tlistening", Duration::from_secs(5));
    assert!(
        lines.iter().any(|line| line == "S\tlistening"),
        "warm start lines: {lines:?}"
    );
    let warm_elapsed = warm_started.elapsed();
    assert!(
        warm_elapsed < cold_elapsed,
        "warm start ({warm_elapsed:?}) should be faster than cold start ({cold_elapsed:?})"
    );
    thread::sleep(Duration::from_millis(60));
    worker.send("cancel");
    let lines = worker.collect_until(|line| line == "S\tidle", Duration::from_secs(5));
    assert!(
        !lines.iter().any(|line| line.starts_with("F\t")),
        "cancel must not emit a final transcript: {lines:?}"
    );
    assert_eq!(lines.last().map(String::as_str), Some("S\tidle"));

    // TTL (500 ms) after idle: the warm worker exits on its own.
    let idle_at = Instant::now();
    let status = worker
        .wait_exit(Duration::from_secs(5))
        .expect("warm worker should exit after the idle TTL");
    assert!(status.success(), "warm worker failed: {status:?}");
    let idle_for = idle_at.elapsed();
    assert!(
        idle_for >= Duration::from_millis(350),
        "worker exited before the TTL elapsed: {idle_for:?}"
    );
    assert!(worker.stderr_text().trim().is_empty());
    let _ = fs::remove_file(wav);
}

#[test]
fn closing_stdin_exits_cleanly_idle_and_during_recording() {
    let wav = mock_wav("stdin_eof", 2.0);
    let wav_str = wav.to_string_lossy().into_owned();
    let envs = [("TINYDICTATE_MOCK_AUDIO", wav_str.as_str())];

    // Idle worker: EOF on stdin is a clean quit.
    let mut idle_worker = Worker::spawn(&["auto", "30"], &envs);
    thread::sleep(Duration::from_millis(120));
    idle_worker.close_stdin();
    let status = idle_worker
        .wait_exit(Duration::from_secs(5))
        .expect("idle worker should exit after stdin EOF");
    assert!(status.success(), "idle EOF exit failed: {status:?}");

    // Recording worker: EOF mid-recording must also terminate cleanly.
    let mut recording_worker = Worker::spawn(&["auto", "30"], &envs);
    thread::sleep(Duration::from_millis(120));
    recording_worker.send("start");
    thread::sleep(Duration::from_millis(120));
    recording_worker.close_stdin();
    let status = recording_worker
        .wait_exit(Duration::from_secs(5))
        .expect("recording worker should exit after stdin EOF");
    assert!(status.success(), "recording EOF exit failed: {status:?}");

    let _ = fs::remove_file(wav);
}

#[test]
fn pipe_flood_over_64kb_on_both_streams_does_not_deadlock() {
    let mut child = worker_command(
        &["auto", "30"],
        &[("TINYDICTATE_TEST_FLOOD_BYTES", "80000")],
    )
    .spawn()
    .expect("spawn flood worker");

    let stdout = child.stdout.take().expect("stdout pipe");
    let stderr = child.stderr.take().expect("stderr pipe");
    let stdout_reader = thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut buffer = [0u8; 4096];
        let mut total = 0usize;
        while let Ok(read) = reader.read(&mut buffer) {
            if read == 0 {
                break;
            }
            total += read;
        }
        total
    });
    let stderr_reader = thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut buffer = [0u8; 4096];
        let mut total = 0usize;
        while let Ok(read) = reader.read(&mut buffer) {
            if read == 0 {
                break;
            }
            total += read;
        }
        total
    });

    // Commands can be queued on stdin while the worker is still flooding; it
    // spawns its stdin reader after the flood finishes.
    let mut stdin = child.stdin.take().expect("stdin pipe");
    stdin.write_all(b"quit\n").expect("write quit");
    stdin.flush().expect("flush quit");
    drop(stdin);

    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("worker deadlocked while flooding both pipes");
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(error) => panic!("waiting for flood worker: {error}"),
        }
    };
    assert!(status.success(), "flood worker failed: {status:?}");
    let stdout_bytes = stdout_reader.join().expect("stdout reader thread");
    let stderr_bytes = stderr_reader.join().expect("stderr reader thread");
    assert!(
        stdout_bytes > 65_536,
        "expected >64 KiB on stdout, got {stdout_bytes}"
    );
    assert!(
        stderr_bytes > 65_536,
        "expected >64 KiB on stderr, got {stderr_bytes}"
    );
}

#[test]
fn job_object_kills_assigned_child_when_closed() {
    let mut child = Command::new(EXE)
        .arg("--job-selftest")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn job selftest");
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("--job-selftest timed out");
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(error) => panic!("waiting for job selftest: {error}"),
        }
    };
    assert!(status.success(), "--job-selftest failed: {status:?}");
}
