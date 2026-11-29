use std::{
    collections::VecDeque,
    fs::Metadata,
    io::{self, SeekFrom},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt},
};

use super::{MAX_BYTES, MAX_LINES, ProgramLogLine, ansi::Ansi};
use crate::shared::redact::Redactor;

pub(super) const WARM_BYTES: u64 = 2 * 1024 * 1024;
const POLL_BYTES: u64 = 64 * 1024;
const ANCHOR_BYTES: usize = 64;
const OVERSIZED_LINE: &str = "[Log line exceeds the tail buffer limit]";

#[derive(Default)]
pub(super) struct Tail {
    identity: Option<FileIdentity>,
    initialized: bool,
    offset: u64,
    anchor: Vec<u8>,
    normalizer: Normalizer,
}

impl Tail {
    pub(super) async fn read(
        &mut self,
        path: &Path,
        redactor: &Redactor,
    ) -> io::Result<Vec<ProgramLogLine>> {
        let mut file = match File::open(path).await {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.identity = None;
                return Ok(Vec::new());
            }
            Err(error) => return Err(error),
        };
        let metadata = file.metadata().await?;
        if !metadata.is_file() {
            return Err(io::Error::other("PROGRAM_LOG is not a regular file"));
        }

        let identity = file_identity(&metadata);
        let warm = !self.initialized;
        let continuing = self.identity == Some(identity)
            && metadata.len() >= self.offset
            && self.anchor_matches(&mut file).await?;
        let offset = if continuing {
            self.offset
        } else if warm {
            metadata.len().saturating_sub(WARM_BYTES)
        } else {
            0
        };
        let partial_start = if !continuing {
            if offset == 0 {
                file.seek(SeekFrom::Start(0)).await?;
                false
            } else {
                file.seek(SeekFrom::Start(offset - 1)).await?;
                file.read_u8().await? != b'\n'
            }
        } else {
            false
        };

        let limit = if warm { WARM_BYTES } else { POLL_BYTES };
        let mut bytes = Vec::new();
        (&mut file)
            .take((metadata.len() - offset).min(limit))
            .read_to_end(&mut bytes)
            .await?;
        if !continuing {
            self.normalizer = Normalizer {
                skip_partial_line: partial_start,
                ..Normalizer::default()
            };
            self.anchor.clear();
        }
        self.identity = Some(identity);
        self.initialized = true;
        self.offset = offset + bytes.len() as u64;
        self.update_anchor(&bytes);
        if bytes.is_empty() {
            return Ok(Vec::new());
        }

        let mut batch = Batch::new(redactor, warm);
        for byte in bytes {
            self.normalizer.push(byte, &mut batch);
        }
        self.normalizer
            .finish_poll(&mut batch, self.offset == metadata.len());
        Ok(batch.lines.into())
    }

    async fn anchor_matches(&self, file: &mut File) -> io::Result<bool> {
        // Detect copy-truncate followed by regrowth between two polls.
        file.seek(SeekFrom::Start(self.offset - self.anchor.len() as u64))
            .await?;
        let mut actual = [0; ANCHOR_BYTES];
        let actual = &mut actual[..self.anchor.len()];
        match file.read_exact(actual).await {
            Ok(_) => Ok(actual == self.anchor),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn update_anchor(&mut self, bytes: &[u8]) {
        let trailing = &bytes[bytes.len().saturating_sub(ANCHOR_BYTES)..];
        let discard = (self.anchor.len() + trailing.len()).saturating_sub(ANCHOR_BYTES);
        self.anchor.drain(..discard);
        self.anchor.extend_from_slice(trailing);
    }
}

#[cfg(unix)]
type FileIdentity = (u64, u64);

#[cfg(unix)]
fn file_identity(metadata: &Metadata) -> FileIdentity {
    use std::os::unix::fs::MetadataExt;

    (metadata.dev(), metadata.ino())
}

#[cfg(not(unix))]
type FileIdentity = Option<SystemTime>;

#[cfg(not(unix))]
fn file_identity(metadata: &Metadata) -> FileIdentity {
    metadata.created().ok()
}

#[derive(Default)]
struct Normalizer {
    ansi: Ansi,
    sgr: Vec<u8>,
    segment: Segment,
    update: Option<Segment>,
    pending_cr: bool,
    progress: bool,
    displayed: bool,
    segment_changed: bool,
    skip_partial_line: bool,
}

impl Normalizer {
    fn push(&mut self, byte: u8, batch: &mut Batch<'_>) {
        if self.skip_partial_line {
            self.skip_partial_line = byte != b'\n';
            return;
        }
        let was_text = matches!(self.ansi, Ansi::Text);
        if !self.ansi.keep(byte) {
            if was_text {
                self.sgr.clear();
                self.sgr.push(byte);
            } else if !self.sgr.is_empty() {
                match (self.sgr.len(), byte) {
                    (1, b'[') => self.sgr.push(byte),
                    (2..=64, b'0'..=b'9' | b';' | b':') => self.sgr.push(byte),
                    (2..=65, b'm') if matches!(self.ansi, Ansi::Text) => {
                        if self.pending_cr {
                            self.remember_update();
                            self.pending_cr = false;
                            self.progress = true;
                        }
                        self.sgr.push(byte);
                        self.segment.push_style(&self.sgr);
                        self.sgr.clear();
                    }
                    _ => self.sgr.clear(),
                }
            }
            return;
        }
        self.sgr.clear();
        match byte {
            b'\n' => {
                if self.segment_changed || (!self.displayed && self.update.is_none()) {
                    batch.push(&self.segment, self.displayed);
                } else if let Some(update) = &self.update {
                    batch.push(update, self.displayed);
                }
                self.segment.clear();
                self.update = None;
                self.pending_cr = false;
                self.progress = false;
                self.displayed = false;
                self.segment_changed = false;
            }
            b'\r' => {
                if self.pending_cr {
                    self.remember_update();
                }
                self.pending_cr = true;
            }
            _ => {
                if self.pending_cr {
                    self.remember_update();
                    self.pending_cr = false;
                    self.progress = true;
                }
                if !self.segment.oversized {
                    self.segment.push(byte);
                    self.segment_changed = true;
                }
            }
        }
    }

    fn remember_update(&mut self) {
        if !self.segment.is_empty() {
            if self.segment_changed {
                self.update = Some(std::mem::take(&mut self.segment));
            } else {
                self.segment.clear();
            }
            self.segment_changed = false;
        }
    }

    fn finish_poll(&mut self, batch: &mut Batch<'_>, at_file_end: bool) {
        if self.pending_cr {
            self.remember_update();
        }
        // tqdm writes CR before the new progress text and may leave it
        // unterminated until its next refresh. Keep the bytes for later input.
        if at_file_end
            && self.progress
            && self.segment_changed
            && matches!(self.ansi, Ansi::Text)
            && std::str::from_utf8(&self.segment.bytes).is_ok()
        {
            batch.push(&self.segment, self.displayed);
            self.segment_changed = false;
            self.update = None;
            self.displayed = true;
        } else if let Some(update) = self.update.take() {
            batch.push(&update, self.displayed);
            self.displayed = true;
        }
    }
}

#[derive(Default)]
struct Segment {
    bytes: Vec<u8>,
    styled: Vec<u8>,
    oversized: bool,
}

impl Segment {
    fn is_empty(&self) -> bool {
        self.bytes.is_empty() && !self.oversized
    }

    fn clear(&mut self) {
        self.bytes.clear();
        self.styled.clear();
        self.oversized = false;
    }

    fn push(&mut self, byte: u8) {
        self.push_style(&[byte]);
        if !self.oversized {
            self.bytes.push(byte);
        }
    }

    fn push_style(&mut self, bytes: &[u8]) {
        if self.oversized {
            return;
        }
        if self.styled.len() + bytes.len() > MAX_BYTES {
            self.clear();
            self.oversized = true;
        } else {
            self.styled.extend_from_slice(bytes);
        }
    }
}

struct Batch<'a> {
    redactor: &'a Redactor,
    ts_ms: u64,
    warm: bool,
    bytes: usize,
    lines: VecDeque<ProgramLogLine>,
}

impl<'a> Batch<'a> {
    fn new(redactor: &'a Redactor, warm: bool) -> Self {
        Self {
            redactor,
            ts_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            warm,
            bytes: 0,
            lines: VecDeque::new(),
        }
    }

    fn push(&mut self, segment: &Segment, replace_last: bool) {
        let text = if segment.oversized {
            OVERSIZED_LINE.to_owned()
        } else {
            let mut decoded = String::from_utf8_lossy(&segment.bytes);
            if decoded.chars().any(is_log_control) {
                decoded
                    .to_mut()
                    .retain(|character| !is_log_control(character));
            }
            let redacted = self.redactor.redact(&decoded);
            if redacted.len() > MAX_BYTES {
                OVERSIZED_LINE.to_owned()
            } else if redacted == decoded && segment.styled.len() != segment.bytes.len() {
                let mut styled = String::from_utf8_lossy(&segment.styled).into_owned();
                styled.retain(|character| character == '\x1b' || !is_log_control(character));
                if self.redactor.redact(&styled) == styled {
                    styled
                } else {
                    redacted.into_owned()
                }
            } else {
                redacted.into_owned()
            }
        };
        self.bytes += text.len();
        self.lines.push_back(ProgramLogLine {
            seq: 0,
            ts_ms: self.ts_ms,
            text,
            replace_last,
        });
        if self.warm {
            while self.lines.len() > MAX_LINES || self.bytes > MAX_BYTES {
                let oldest = self.lines.pop_front().expect("over capacity with no lines");
                self.bytes -= oldest.text.len();
            }
        }
    }
}

fn is_log_control(character: char) -> bool {
    character.is_control() && character != '\t'
}
