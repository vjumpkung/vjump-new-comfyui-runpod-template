//! Runs one tool process and turns its output into redacted lines (FR-BE-NODE-3/4, NFR-SEC-1).

use std::{
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use application::custom_nodes::{StepError, StepOk};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    time,
};

use crate::{command::GroupGuard, shared::redact::Redactor};

/// Longest log line kept, in bytes.
pub(super) const LOG_LINE_BYTES: usize = 4096;
/// Longest output line quoted inside an error message, in characters.
const QUOTED_LINE_CHARS: usize = 500;
/// How long output may keep arriving after the process exited, for example from a background
/// helper that inherited the pipes.
const DRAIN_GRACE: Duration = Duration::from_secs(2);

/// Which pipe a line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stream {
    Stdout,
    Stderr,
}

/// Receives each redacted output line.
pub(super) type LineSink<'a> = &'a (dyn Fn(Stream, String) + Send + Sync);

/// How to run and describe one process.
pub(super) struct Run<'a> {
    /// Names the step in error messages, such as `git clone`.
    pub step: &'a str,
    /// The program as shown when it cannot start.
    pub program: &'a str,
    /// Longest line delivered, in bytes.
    pub max_line: usize,
    /// Applied to every line and every error message.
    pub redactor: &'a Redactor,
}

/// Runs `command` (built by `CommandSpec::into_command`) to the end, delivering its output
/// line by line.
pub(super) async fn run(
    mut command: Command,
    run: &Run<'_>,
    on_line: LineSink<'_>,
) -> Result<StepOk, StepError> {
    let started = Instant::now();
    let elapsed_ms = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let fail = |message: String| StepError {
        message: run.redactor.redact(&message).into_owned(),
        elapsed_ms: elapsed_ms(),
    };

    let mut child = command
        .spawn()
        .map_err(|error| fail(format!("Could not start {}: {error}", run.program)))?;
    let mut guard = GroupGuard::new(&child);
    let last_line = Mutex::new(None::<String>);
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let status = {
        let readers = async {
            tokio::join!(
                pump(stdout, Stream::Stdout, run, on_line, &last_line),
                pump(stderr, Stream::Stderr, run, on_line, &last_line),
            );
        };
        tokio::pin!(readers);
        tokio::select! {
            status = child.wait() => {
                guard.disarm();
                let _ = time::timeout(DRAIN_GRACE, &mut readers).await;
                status
            }
            () = &mut readers => {
                let status = child.wait().await;
                guard.disarm();
                status
            }
        }
    };
    let status =
        status.map_err(|error| fail(format!("{} could not be awaited: {error}", run.step)))?;
    if status.success() {
        return Ok(StepOk {
            elapsed_ms: elapsed_ms(),
        });
    }
    let last_line = last_line
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);
    Err(fail(match (status.code(), last_line) {
        (Some(code), Some(line)) => format!(
            "{} failed with exit code {code}: {}",
            run.step,
            quote(&line)
        ),
        (Some(code), None) => format!("{} failed with exit code {code}", run.step),
        (None, _) => format!("{} was terminated by a signal", run.step),
    }))
}

fn quote(line: &str) -> String {
    match line.char_indices().nth(QUOTED_LINE_CHARS) {
        Some((end, _)) => format!("{}...", &line[..end]),
        None => line.to_owned(),
    }
}

/// Reads one pipe to its end and delivers the lines.
async fn pump(
    reader: Option<impl AsyncRead + Unpin>,
    stream: Stream,
    run: &Run<'_>,
    on_line: LineSink<'_>,
    last_line: &Mutex<Option<String>>,
) {
    let Some(mut reader) = reader else { return };
    let mut splitter = LineSplitter::new(run.max_line);
    let mut chunk = [0_u8; 8192];
    let mut lines = Vec::new();
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(count) => splitter.push(&chunk[..count], &mut lines),
        }
        deliver(&mut lines, stream, run, on_line, last_line);
    }
    splitter.finish(&mut lines);
    deliver(&mut lines, stream, run, on_line, last_line);
}

fn deliver(
    lines: &mut Vec<String>,
    stream: Stream,
    run: &Run<'_>,
    on_line: LineSink<'_>,
    last_line: &Mutex<Option<String>>,
) {
    for line in lines.drain(..) {
        let line = run.redactor.redact(&line).into_owned();
        *last_line.lock().unwrap_or_else(PoisonError::into_inner) = Some(line.clone());
        on_line(stream, line);
    }
}

/// Splits raw output into lines the way the legacy backend did: a line ends at `\n`, only the
/// text after the last `\r` of a progress-style line is kept, trailing blanks go, empty lines
/// are skipped and a line is cut at a character boundary below the byte limit.
struct LineSplitter {
    max: usize,
    /// Bytes since the last `\r` or `\n`.
    current: Vec<u8>,
    /// The last non-blank segment that a `\r` ended, for lines such as `done\r\n`.
    kept: Vec<u8>,
}

impl LineSplitter {
    fn new(max: usize) -> Self {
        Self {
            max,
            current: Vec::new(),
            kept: Vec::new(),
        }
    }

    fn push(&mut self, bytes: &[u8], lines: &mut Vec<String>) {
        for &byte in bytes {
            match byte {
                b'\n' => self.end_line(lines),
                b'\r' => {
                    if is_blank(&self.current) {
                        self.current.clear();
                    } else {
                        self.kept = std::mem::take(&mut self.current);
                    }
                }
                _ if self.current.len() < self.max => self.current.push(byte),
                _ => {}
            }
        }
    }

    /// Delivers the unfinished last line at the end of the stream.
    fn finish(&mut self, lines: &mut Vec<String>) {
        self.end_line(lines);
    }

    fn end_line(&mut self, lines: &mut Vec<String>) {
        let bytes = if is_blank(&self.current) {
            std::mem::take(&mut self.kept)
        } else {
            std::mem::take(&mut self.current)
        };
        self.current.clear();
        self.kept.clear();
        if is_blank(&bytes) {
            return;
        }
        let mut line = String::from_utf8_lossy(&bytes).trim_end().to_owned();
        if line.len() > self.max {
            let mut end = self.max;
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            line.truncate(end);
        }
        lines.push(line);
    }
}

fn is_blank(bytes: &[u8]) -> bool {
    bytes.iter().all(u8::is_ascii_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(max: usize, chunks: &[&[u8]]) -> Vec<String> {
        let mut splitter = LineSplitter::new(max);
        let mut lines = Vec::new();
        for chunk in chunks {
            splitter.push(chunk, &mut lines);
        }
        splitter.finish(&mut lines);
        lines
    }

    #[test]
    fn lines_split_on_newlines_across_chunks_and_skip_empty_ones() {
        assert_eq!(
            split(64, &[b"one\ntw", b"o\n\n  \nthree"]),
            ["one", "two", "three"]
        );
    }

    #[test]
    fn a_progress_line_keeps_the_text_after_its_last_carriage_return() {
        assert_eq!(split(64, &[b"10%\r20%\r30%\nnext\r\n"]), ["30%", "next"]);
        assert_eq!(split(64, &[b"10%\r20%\r\ndone"]), ["20%", "done"]);
    }

    #[test]
    fn long_lines_are_cut_at_a_character_boundary() {
        let lines = split(5, &["ab\u{e9}\u{e9}\u{e9}\n".as_bytes()]);
        assert_eq!(lines, ["ab\u{e9}"]);
        assert!(lines[0].len() <= 5);
        assert_eq!(split(4, &[b"abcdefgh\nij"]), ["abcd", "ij"]);
    }

    #[test]
    fn invalid_utf8_is_replaced_and_trailing_blanks_trimmed() {
        assert_eq!(split(64, &[b"bad\xff byte   \t\n"]), ["bad\u{fffd} byte"]);
    }

    #[test]
    fn quoting_shortens_only_very_long_lines() {
        assert_eq!(quote("short"), "short");
        let long = "x".repeat(QUOTED_LINE_CHARS + 10);
        assert_eq!(quote(&long).len(), QUOTED_LINE_CHARS + 3);
    }
}
