//! Human-readable `tracing` output to stdout and to `LOG_PATH`, rotated at 10 MiB x 3 and
//! redacted at both sinks (FR-BE-CFG-7, `01-architecture.md` section 6).
//!
//! [`build`] returns the subscriber without installing it, so the server installs it once
//! and tests scope it with `tracing::subscriber::with_default`.

use std::{
    fs::OpenOptions,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use file_rotate::{ContentLimit, FileRotate, compression::Compression, suffix::AppendCount};
use thiserror::Error;
use tracing::{Level, Subscriber};
use tracing_subscriber::{
    filter::LevelFilter, fmt::MakeWriter, layer::SubscriberExt, registry::Registry,
};

use crate::shared::redact::Redactor;

/// Size at which the active log file is rotated.
const ROTATE_BYTES: usize = 10 * 1024 * 1024;
/// Number of rotated files kept next to the active one.
const ROTATED_FILES: usize = 3;

/// Why the log sinks could not be set up.
#[derive(Debug, Error)]
pub enum LoggingError {
    /// The log file or its directory cannot be created or opened for appending.
    #[error("cannot open log file {}: {source}", path.display())]
    LogFile {
        /// The configured `LOG_PATH`.
        path: PathBuf,
        /// The underlying I/O error.
        source: io::Error,
    },
}

/// Builds the subscriber: stdout and `path` (rotating), both redacted through `redactor`,
/// filtered at `level`. Creates the log directory when it is missing.
pub fn build(
    path: &Path,
    level: Level,
    redactor: Arc<Redactor>,
) -> Result<impl Subscriber + Send + Sync + 'static, LoggingError> {
    build_with_stdout(path, level, redactor, io::stdout)
}

fn build_with_stdout<S>(
    path: &Path,
    level: Level,
    redactor: Arc<Redactor>,
    stdout: S,
) -> Result<impl Subscriber + Send + Sync + 'static, LoggingError>
where
    S: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let file = RotatingFile::open(path, ROTATE_BYTES)?;
    let stdout_layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(RedactingMakeWriter::new(stdout, Arc::clone(&redactor)));
    let file_layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(RedactingMakeWriter::new(file, redactor));
    Ok(Registry::default()
        .with(LevelFilter::from_level(level))
        .with(stdout_layer)
        .with(file_layer))
}

/// The active log file with size-based rotation, shared by every event writer.
#[derive(Clone)]
struct RotatingFile(Arc<Mutex<FileRotate<AppendCount>>>);

impl RotatingFile {
    fn open(path: &Path, rotate_bytes: usize) -> Result<Self, LoggingError> {
        let fail = |source| LoggingError::LogFile {
            path: path.to_owned(),
            source,
        };
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).map_err(fail)?;
        }
        // FileRotate opens its file lazily; verify now so a bad LOG_PATH fails at startup.
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(fail)?;
        let rotate = FileRotate::new(
            path,
            AppendCount::new(ROTATED_FILES),
            ContentLimit::BytesSurpassed(rotate_bytes),
            Compression::None,
            None,
        );
        Ok(Self(Arc::new(Mutex::new(rotate))))
    }
}

impl Write for RotatingFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut file = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        file.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut file = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        file.flush()
    }
}

impl<'a> MakeWriter<'a> for RotatingFile {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Wraps a [`MakeWriter`] so that every complete event passes through the [`Redactor`].
struct RedactingMakeWriter<M> {
    inner: M,
    redactor: Arc<Redactor>,
}

impl<M> RedactingMakeWriter<M> {
    fn new(inner: M, redactor: Arc<Redactor>) -> Self {
        Self { inner, redactor }
    }
}

impl<'a, M: MakeWriter<'a>> MakeWriter<'a> for RedactingMakeWriter<M> {
    type Writer = RedactingWriter<M::Writer>;

    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter {
            inner: self.inner.make_writer(),
            redactor: Arc::clone(&self.redactor),
            event: Vec::new(),
        }
    }
}

/// One writer is created per formatted event. Fragments stay buffered until flush or drop, so
/// a secret split across several `write` calls is still redacted as a whole.
struct RedactingWriter<W: Write> {
    inner: W,
    redactor: Arc<Redactor>,
    event: Vec<u8>,
}

impl<W: Write> Write for RedactingWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.event.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.event.is_empty() {
            let event = std::mem::take(&mut self.event);
            let text = String::from_utf8_lossy(&event);
            self.inner
                .write_all(self.redactor.redact(&text).as_bytes())?;
        }
        self.inner.flush()
    }
}

impl<W: Write> Drop for RedactingWriter<W> {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// The canary token of NFR-SEC-1: it must never reach a log sink.
    const CANARY: &str = "canary-token-0123456789abcdef";

    /// In-memory stdout stand-in.
    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Capture {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Capture {
        type Writer = Self;

        fn make_writer(&'a self) -> Self {
            self.clone()
        }
    }

    fn redactor_with_canary() -> Arc<Redactor> {
        let redactor = Arc::new(Redactor::default());
        redactor.register_secret(CANARY);
        redactor
    }

    #[test]
    fn canary_token_never_reaches_the_log_file_or_stdout() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("backend.log");
        let stdout = Capture::default();
        let subscriber =
            build_with_stdout(&log, Level::TRACE, redactor_with_canary(), stdout.clone()).unwrap();
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("plain {CANARY}");
            tracing::info!("url https://example.test/f?token={CANARY}&keep=1");
            tracing::warn!("Authorization: Bearer {CANARY}");
            tracing::error!(header = %format!("Authorization: Bearer {CANARY}"), "failed");
            tracing::debug!("clone https://user:{CANARY}@github.com/a/b.git");
            tracing::trace!(secret = CANARY, "field value");
        });
        let file = fs::read_to_string(&log).unwrap();
        for (sink, text) in [("file", file), ("stdout", stdout.text())] {
            assert!(!text.contains(CANARY), "{sink} leaked the canary:\n{text}");
            assert!(text.contains("[REDACTED]"), "{sink}:\n{text}");
            assert!(text.contains("keep=1"), "{sink}:\n{text}");
            assert_eq!(text.lines().count(), 6, "{sink}:\n{text}");
        }
    }

    #[test]
    fn events_are_human_readable_without_ansi() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("backend.log");
        let stdout = Capture::default();
        let subscriber = build_with_stdout(
            &log,
            Level::INFO,
            Arc::new(Redactor::default()),
            stdout.clone(),
        )
        .unwrap();
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(answer = 42, "hello manager");
        });
        for text in [fs::read_to_string(&log).unwrap(), stdout.text()] {
            assert!(text.contains("INFO"), "{text}");
            assert!(text.contains("hello manager"), "{text}");
            assert!(text.contains("answer=42"), "{text}");
            assert!(!text.contains('\u{1b}'), "ANSI escape found: {text:?}");
        }
    }

    #[test]
    fn level_comes_from_the_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("backend.log");
        let subscriber = build_with_stdout(
            &log,
            Level::WARN,
            Arc::new(Redactor::default()),
            Capture::default(),
        )
        .unwrap();
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("dropped info");
            tracing::debug!("dropped debug");
            tracing::warn!("kept warn");
            tracing::error!("kept error");
        });
        let text = fs::read_to_string(&log).unwrap();
        assert!(!text.contains("dropped"), "{text}");
        assert!(
            text.contains("kept warn") && text.contains("kept error"),
            "{text}"
        );
    }

    #[test]
    fn creates_the_log_directory_and_appends_to_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("nested").join("deeper").join("backend.log");
        for message in ["first run", "second run"] {
            let subscriber = build_with_stdout(
                &log,
                Level::INFO,
                Arc::new(Redactor::default()),
                Capture::default(),
            )
            .unwrap();
            tracing::subscriber::with_default(subscriber, || tracing::info!("{message}"));
        }
        let text = fs::read_to_string(&log).unwrap();
        assert!(
            text.contains("first run") && text.contains("second run"),
            "{text}"
        );
    }

    #[test]
    fn an_unusable_log_path_fails_at_startup() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("a-file");
        fs::write(&blocker, "x").unwrap();
        let error = build(&blocker.join("backend.log"), Level::INFO, Arc::default())
            .err()
            .expect("a path under a regular file cannot be opened");
        assert!(
            error.to_string().contains("cannot open log file"),
            "{error}"
        );
        // A directory is not a log file either.
        assert!(build(dir.path(), Level::INFO, Arc::default()).is_err());
    }

    #[test]
    fn the_file_rotates_and_keeps_three_old_files() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("backend.log");
        let mut file = RotatingFile::open(&log, 100).unwrap();
        for index in 0..20 {
            file.write_all(format!("line {index:02} {}\n", "x".repeat(60)).as_bytes())
                .unwrap();
        }
        file.flush().unwrap();
        let mut names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "backend.log",
                "backend.log.1",
                "backend.log.2",
                "backend.log.3"
            ]
        );
        assert!(fs::read_to_string(&log).unwrap().contains("line 19"));
    }

    #[test]
    fn fragmented_event_is_redacted_only_when_complete_and_drop_flushes() {
        let redactor = Arc::new(Redactor::default());
        redactor.register_secret("fragmented-private-secret");
        let capture = Capture::default();
        let make = RedactingMakeWriter::new(capture.clone(), redactor);
        {
            let mut writer = make.make_writer();
            for part in [
                "frag",
                "mented-private-",
                "secret",
                " Bear",
                "er ",
                "other-secret",
            ] {
                writer.write_all(part.as_bytes()).unwrap();
            }
            assert!(capture.text().is_empty(), "nothing is written before flush");
        }
        assert_eq!(capture.text(), "[REDACTED] Bearer [REDACTED]");
    }
}
