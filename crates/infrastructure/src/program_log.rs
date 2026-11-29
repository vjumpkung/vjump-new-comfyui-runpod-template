//! The combined startup and ComfyUI log (FR-BE-LOG-1 through FR-BE-LOG-5).

mod ansi;
mod tail;

#[cfg(test)]
mod tests;

use std::{
    collections::VecDeque,
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::{
    fs::File,
    io::{AsyncBufReadExt, AsyncReadExt, BufReader, Take},
    sync::watch,
};

use crate::shared::redact::Redactor;

const MAX_LINES: usize = 10_000;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_PAGE: usize = 2_000;
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// A normalized, redacted line or update to the previous displayed line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramLogLine {
    pub seq: u64,
    pub ts_ms: u64,
    pub text: String,
    pub replace_last: bool,
}

/// A page of retained lines. Cursors belong to the current manager process.
pub struct ProgramLogSnapshot {
    pub lines: Vec<ProgramLogLine>,
    /// The sequence that will be assigned to the next observed line.
    pub next_seq: u64,
    /// The oldest sequence still retained, or the next sequence if empty.
    pub first_seq: u64,
}

/// Polls the combined log and provides redacted snapshots and downloads.
pub struct ProgramLog {
    path: PathBuf,
    redactor: Arc<Redactor>,
    ring: Mutex<Ring>,
}

impl ProgramLog {
    pub fn new(path: PathBuf, redactor: Arc<Redactor>) -> Self {
        Self {
            path,
            redactor,
            ring: Mutex::new(Ring::new()),
        }
    }

    /// Pumps the log until shutdown. Start one pump per adapter. Every batch is
    /// committed to the snapshot ring before it is passed to `on_lines`.
    pub async fn run(
        &self,
        mut stop: watch::Receiver<bool>,
        on_lines: impl Fn(Vec<ProgramLogLine>) + Send + Sync,
    ) {
        tokio::select! {
            biased;
            _ = stop.wait_for(|stopped| *stopped) => {}
            () = self.poll(on_lines) => {}
        }
    }

    async fn poll(&self, on_lines: impl Fn(Vec<ProgramLogLine>)) {
        let mut tail = tail::Tail::default();
        let mut last_error = None;
        loop {
            match tail.read(&self.path, &self.redactor).await {
                Ok(lines) => {
                    last_error = None;
                    if !lines.is_empty() {
                        let lines = self.ring().append(lines);
                        on_lines(lines);
                    }
                }
                Err(error) => {
                    if last_error != Some(error.kind()) {
                        tracing::warn!(%error, "could not tail PROGRAM_LOG");
                        last_error = Some(error.kind());
                    }
                }
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Returns the latest page or the next page after an exclusive cursor.
    pub fn snapshot(&self, after_seq: Option<u64>, limit: Option<usize>) -> ProgramLogSnapshot {
        self.ring()
            .snapshot(after_seq, limit.unwrap_or(MAX_PAGE).min(MAX_PAGE))
    }

    /// The sequence that will be assigned to the next observed line.
    pub fn next_seq(&self) -> u64 {
        self.ring().next_seq
    }

    /// Opens a streaming view of the whole file as sized when opened.
    pub async fn download(&self) -> io::Result<ProgramLogDownload> {
        let file = File::open(&self.path).await?;
        let metadata = file.metadata().await?;
        if !metadata.is_file() {
            return Err(io::Error::other("PROGRAM_LOG is not a regular file"));
        }
        Ok(ProgramLogDownload {
            file: BufReader::new(file.take(metadata.len())),
            redactor: Arc::clone(&self.redactor),
            raw: Vec::new(),
        })
    }

    fn ring(&self) -> std::sync::MutexGuard<'_, Ring> {
        self.ring
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Reads and redacts the file incrementally, preserving its line delimiters.
pub struct ProgramLogDownload {
    file: BufReader<Take<File>>,
    redactor: Arc<Redactor>,
    raw: Vec<u8>,
}

impl ProgramLogDownload {
    pub async fn next_chunk(&mut self) -> io::Result<Option<String>> {
        self.raw.clear();
        if self.file.read_until(b'\n', &mut self.raw).await? == 0 {
            return Ok(None);
        }

        let mut ansi = ansi::Ansi::default();
        self.raw.retain(|byte| ansi.keep(*byte));
        let decoded = String::from_utf8_lossy(&self.raw);
        let mut text = String::with_capacity(decoded.len());
        for segment in decoded.split_inclusive(['\r', '\n']) {
            let line = segment.trim_end_matches(['\r', '\n']);
            text.push_str(&self.redactor.redact(line));
            text.push_str(&segment[line.len()..]);
        }
        Ok(Some(text))
    }
}

struct Ring {
    lines: VecDeque<ProgramLogLine>,
    bytes: usize,
    next_seq: u64,
}

impl Ring {
    fn new() -> Self {
        Self {
            lines: VecDeque::new(),
            bytes: 0,
            next_seq: 1,
        }
    }

    fn append(&mut self, mut lines: Vec<ProgramLogLine>) -> Vec<ProgramLogLine> {
        for line in &mut lines {
            line.seq = self.next_seq;
            self.next_seq += 1;
            self.bytes += line.text.len();
            self.lines.push_back(line.clone());
            while self.lines.len() > MAX_LINES || self.bytes > MAX_BYTES {
                let oldest = self.lines.pop_front().expect("over capacity with no lines");
                self.bytes -= oldest.text.len();
            }
        }
        lines
    }

    fn snapshot(&self, after_seq: Option<u64>, limit: usize) -> ProgramLogSnapshot {
        let first_seq = self.lines.front().map_or(self.next_seq, |line| line.seq);
        let start = match after_seq {
            None => self.next_seq.saturating_sub(limit as u64).max(first_seq),
            Some(seq) => seq.saturating_add(1).clamp(first_seq, self.next_seq),
        };
        let lines: Vec<_> = self
            .lines
            .iter()
            .skip((start - first_seq) as usize)
            .take(limit)
            .cloned()
            .collect();
        ProgramLogSnapshot {
            next_seq: self.next_seq,
            first_seq,
            lines,
        }
    }
}
