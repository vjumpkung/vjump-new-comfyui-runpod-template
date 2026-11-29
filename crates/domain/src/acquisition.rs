//! Download identities, validated metadata and the job state machine.

use std::{fmt, num::ParseIntError, str::FromStr};

use crate::shared::SafeName;

/// Stable, locally assigned download ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobId(u64);

impl JobId {
    /// Wraps a locally allocated ID.
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// Returns the numeric ID.
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for JobId {
    type Err = ParseIntError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.parse().map(Self)
    }
}

/// Provider selected from the original URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    /// CivitAI.
    CivitAi,
    /// Hugging Face.
    HuggingFace,
    /// Google Drive.
    GoogleDrive,
    /// A direct HTTP or HTTPS source.
    Direct,
}

impl Provider {
    /// Engine used until resolver or engine selection supplies more detail.
    pub const fn default_engine(self) -> EngineKind {
        match self {
            Self::CivitAi | Self::Direct => EngineKind::Aria2,
            Self::HuggingFace => EngineKind::Hf,
            Self::GoogleDrive => EngineKind::Gdown,
        }
    }
}

/// Original input kept in memory for provider resolution.
#[derive(Clone)]
pub enum SourceRef {
    /// A CivitAI URL.
    CivitAi(String),
    /// A Hugging Face URL.
    HuggingFace(String),
    /// A Google Drive URL.
    GoogleDrive(String),
    /// A direct HTTP or HTTPS URL.
    Direct(String),
}

impl SourceRef {
    /// Returns the provider.
    pub const fn provider(&self) -> Provider {
        match self {
            Self::CivitAi(_) => Provider::CivitAi,
            Self::HuggingFace(_) => Provider::HuggingFace,
            Self::GoogleDrive(_) => Provider::GoogleDrive,
            Self::Direct(_) => Provider::Direct,
        }
    }

    /// Returns the original URL for private adapter use.
    pub fn url(&self) -> &str {
        match self {
            Self::CivitAi(url)
            | Self::HuggingFace(url)
            | Self::GoogleDrive(url)
            | Self::Direct(url) => url,
        }
    }
}

/// Canonical provider item key. It may contain private input.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ProviderIdentity {
    /// Provider namespace.
    pub provider: Provider,
    /// Canonical key determined by the provider.
    pub key: String,
}

impl ProviderIdentity {
    /// Wraps a provider's canonical key for deduplication.
    pub fn new(provider: Provider, key: impl Into<String>) -> Self {
        Self {
            provider,
            key: key.into(),
        }
    }
}

/// Model category as used in resource lists and destination lookup.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Category(String);

/// A category outside the permitted ASCII syntax.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid model category")]
pub struct InvalidCategory;

impl Category {
    /// Validates the category without changing its spelling.
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidCategory> {
        let value = value.into();
        if value.is_empty()
            || value.len() > 64
            || matches!(value.as_str(), "." | "..")
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
        {
            return Err(InvalidCategory);
        }
        Ok(Self(value))
    }

    /// Returns the category exactly as supplied.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A validated, lowercase SHA-256 digest in hexadecimal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedHash(String);

/// An invalid SHA-256 value supplied by a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid SHA-256 digest")]
pub struct InvalidHash;

impl ExpectedHash {
    /// Accepts a 64-digit hexadecimal SHA-256 digest.
    pub fn new(value: impl AsRef<str>) -> Result<Self, InvalidHash> {
        let value = value.as_ref();
        if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(InvalidHash);
        }
        Ok(Self(value.to_ascii_lowercase()))
    }

    /// Returns the lowercase digest.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Transfer backend reported in history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineKind {
    /// aria2 RPC.
    Aria2,
    /// Hugging Face CLI.
    Hf,
    /// Google Drive driver.
    Gdown,
}

/// Public job states (FR-BE-DL-4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    /// Waiting for a worker.
    Queued,
    /// Obtaining provider metadata.
    Resolving,
    /// Transferring data into staging.
    Downloading,
    /// Checking the staged file and committing it.
    Verifying,
    /// The final file is available.
    Completed,
    /// Waiting for an explicit resume.
    Paused,
    /// A typed failure ended the current episode.
    Failed,
    /// A user cancelled the job.
    Cancelled,
}

impl JobState {
    /// Whether no work is scheduled for this job without an explicit retry.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }

    /// Whether this edge is a normal job transition.
    pub const fn allows(self, to: Self) -> bool {
        match self {
            Self::Queued => matches!(to, Self::Resolving | Self::Paused | Self::Cancelled),
            Self::Resolving => matches!(to, Self::Downloading | Self::Failed | Self::Cancelled),
            Self::Downloading => matches!(
                to,
                Self::Verifying | Self::Paused | Self::Failed | Self::Cancelled
            ),
            Self::Verifying => matches!(to, Self::Completed | Self::Failed),
            Self::Paused => matches!(to, Self::Queued | Self::Cancelled),
            Self::Failed | Self::Cancelled => matches!(to, Self::Queued),
            Self::Completed => false,
        }
    }
}

/// Public, stable failure code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureCode {
    /// A provider requires a token.
    TokenRequired,
    /// Access is forbidden.
    Forbidden,
    /// The resource no longer exists.
    NotFound,
    /// A connection or remote server failed.
    Network,
    /// A staged result failed its integrity checks.
    Integrity,
    /// The destination does not have enough available space.
    DiskFull,
    /// The URL or resource is unsupported.
    Unsupported,
    /// The engine or local file operation failed.
    Engine,
    /// A private source could not be reconstructed after restart.
    CancelledByRestart,
}

/// Public failure data. The message is derived from typed data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.message())]
pub struct DownloadFailure {
    /// Stable code.
    pub code: FailureCode,
    /// Total free space needed for a disk-space failure.
    pub needed_bytes: Option<u64>,
}

impl DownloadFailure {
    /// Creates a failure with no additional detail.
    pub const fn new(code: FailureCode) -> Self {
        Self {
            code,
            needed_bytes: None,
        }
    }

    /// Creates a failure that reports the free-space threshold in bytes.
    pub const fn disk_full(needed_bytes: u64) -> Self {
        Self {
            code: FailureCode::DiskFull,
            needed_bytes: Some(needed_bytes),
        }
    }

    /// A credential-free message for display.
    pub fn message(self) -> String {
        if let (FailureCode::DiskFull, Some(needed)) = (self.code, self.needed_bytes) {
            return format!("This download needs {needed} bytes of available space.");
        }
        match self.code {
            FailureCode::TokenRequired => "The provider requires a valid token.",
            FailureCode::Forbidden => "The provider denied access.",
            FailureCode::NotFound => "The resource was not found.",
            FailureCode::Network => "The provider could not be reached.",
            FailureCode::Integrity => "The downloaded file failed verification.",
            FailureCode::DiskFull => "The destination has insufficient space.",
            FailureCode::Unsupported => "This download source or file is unsupported.",
            FailureCode::Engine => "The download engine or local file operation failed.",
            FailureCode::CancelledByRestart => {
                "Submit the original URL again to resume this download."
            }
        }
        .into()
    }
}

/// The current transfer counters, independent of history writes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    /// Bytes already downloaded.
    pub bytes_done: u64,
    /// Expected total bytes.
    pub bytes_total: Option<u64>,
    /// Estimated transfer rate in bytes per second.
    pub speed_bps: Option<u64>,
    /// Estimated time remaining in seconds.
    pub eta_s: Option<u64>,
    /// Counters inferred from staging size instead of engine counters.
    pub estimated: bool,
}

/// Strongest available integrity check that passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verified {
    /// The expected SHA-256 matched.
    Sha256,
    /// Only the expected size was available and matched.
    Size,
    /// No authoritative integrity metadata was available.
    Unverified,
}

/// Public job snapshot containing display-safe data only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadJob {
    /// Job ID.
    pub id: JobId,
    /// Display name.
    pub name: String,
    /// Redacted original URL.
    pub url_redacted: String,
    /// Destination category.
    pub category: Category,
    /// Original provider.
    pub provider: Provider,
    /// Selected transfer backend.
    pub engine: EngineKind,
    /// Current state.
    pub state: JobState,
    /// Present only in the failed state.
    pub failure: Option<DownloadFailure>,
    /// Final filename, when resolved and safe to display.
    pub file_name: Option<SafeName>,
    /// Display path relative to model storage, when available.
    pub dest_rel: Option<String>,
    /// Current counters.
    pub progress: Progress,
    /// Verification result after completion.
    pub verified: Option<Verified>,
    /// Creation timestamp in Unix milliseconds.
    pub created_ms: u64,
    /// Last state change timestamp in Unix milliseconds.
    pub updated_ms: u64,
    /// Number of attempts started.
    pub attempts: u32,
}

/// The requested state transition is not permitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid download transition from {from:?} to {to:?}")]
pub struct TransitionError {
    /// Starting state.
    pub from: JobState,
    /// Requested state.
    pub to: JobState,
}

impl DownloadJob {
    /// Applies a normal state transition. Use `fail` to attach a typed failure.
    pub fn transition(&mut self, to: JobState, now_ms: u64) -> Result<(), TransitionError> {
        if to == JobState::Failed || !self.state.allows(to) {
            return Err(TransitionError {
                from: self.state,
                to,
            });
        }
        if to == JobState::Resolving {
            self.attempts = self.attempts.saturating_add(1);
        }
        self.set_state(to, now_ms, None);
        Ok(())
    }

    /// Ends the current episode with a typed failure.
    pub fn fail(&mut self, failure: DownloadFailure, now_ms: u64) -> Result<(), TransitionError> {
        if !self.state.allows(JobState::Failed) {
            return Err(TransitionError {
                from: self.state,
                to: JobState::Failed,
            });
        }
        self.set_state(JobState::Failed, now_ms, Some(failure));
        Ok(())
    }

    /// Schedules another attempt after an adapter failure.
    pub fn requeue_attempt(&mut self, now_ms: u64) -> Result<(), TransitionError> {
        if !matches!(self.state, JobState::Resolving | JobState::Downloading) {
            return Err(TransitionError {
                from: self.state,
                to: JobState::Queued,
            });
        }
        self.set_state(JobState::Queued, now_ms, None);
        Ok(())
    }

    /// Reconciles interrupted work. Verification is reconciled with the file store.
    pub fn recover_interrupted(&mut self, now_ms: u64) {
        match (self.state, self.engine) {
            (JobState::Downloading, EngineKind::Aria2) => {
                self.set_state(JobState::Paused, now_ms, None)
            }
            (JobState::Resolving | JobState::Downloading, _) => {
                self.set_state(JobState::Queued, now_ms, None)
            }
            _ => (),
        }
    }

    fn set_state(&mut self, state: JobState, now_ms: u64, failure: Option<DownloadFailure>) {
        self.state = state;
        self.updated_ms = now_ms;
        self.failure = failure;
        self.progress.speed_bps = None;
        self.progress.eta_s = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> DownloadJob {
        DownloadJob {
            id: JobId::new(42),
            name: "Model".into(),
            url_redacted: "https://fixture.invalid/abc".into(),
            category: Category::new("LLM").unwrap(),
            provider: Provider::Direct,
            engine: EngineKind::Aria2,
            state: JobState::Queued,
            failure: None,
            file_name: None,
            dest_rel: None,
            progress: Progress {
                speed_bps: Some(42),
                eta_s: Some(1),
                ..Progress::default()
            },
            verified: None,
            created_ms: 1,
            updated_ms: 1,
            attempts: 0,
        }
    }

    #[test]
    fn source_values_and_provider_engines_preserve_their_meaning() {
        let sources = [
            SourceRef::Direct("direct".into()),
            SourceRef::HuggingFace("hf".into()),
            SourceRef::GoogleDrive("drive".into()),
            SourceRef::CivitAi("civitai".into()),
        ];
        assert_eq!(
            sources.each_ref().map(SourceRef::url),
            ["direct", "hf", "drive", "civitai"]
        );
        assert_eq!(
            sources
                .each_ref()
                .map(|source| source.provider().default_engine()),
            [
                EngineKind::Aria2,
                EngineKind::Hf,
                EngineKind::Gdown,
                EngineKind::Aria2
            ]
        );
        let identity = ProviderIdentity::new(Provider::Direct, "key");
        assert_eq!(identity.key, "key");
        assert_eq!(
            JobId::new(42)
                .to_string()
                .parse::<JobId>()
                .unwrap()
                .as_u64(),
            42
        );
    }

    #[test]
    fn category_and_digest_validation_preserve_safe_values() {
        let category = Category::new("grounding-dino").unwrap();
        assert_eq!(category.as_str(), "grounding-dino");
        assert_eq!(category.to_string(), "grounding-dino");
        for invalid in ["", ".", "..", "x/y", "x\\y", "a b", "é", &"x".repeat(65)] {
            assert_eq!(Category::new(invalid), Err(InvalidCategory));
        }
        let hash = ExpectedHash::new("AB".repeat(32)).unwrap();
        assert_eq!(hash.as_str(), "ab".repeat(32));
        assert_eq!(ExpectedHash::new("x".repeat(64)), Err(InvalidHash));
        assert_eq!(ExpectedHash::new("abcd"), Err(InvalidHash));
    }

    #[test]
    fn job_transitions_and_restart_recovery_keep_attempt_and_failure_data_consistent() {
        use JobState::*;
        let mut value = job();
        assert!(
            value
                .fail(DownloadFailure::new(FailureCode::Engine), 2)
                .is_err()
        );
        assert!(value.transition(Failed, 2).is_err());
        assert!(value.requeue_attempt(2).is_err());
        value.transition(Paused, 2).unwrap();
        value.transition(Queued, 3).unwrap();
        value.transition(Resolving, 4).unwrap();
        assert_eq!(value.attempts, 1);
        assert_eq!(value.progress.speed_bps, None);
        assert_eq!(value.updated_ms, 4);
        value.requeue_attempt(5).unwrap();
        value.transition(Resolving, 6).unwrap();
        value.transition(Downloading, 7).unwrap();
        let mut hf = value.clone();
        hf.engine = EngineKind::Hf;
        hf.recover_interrupted(8);
        assert_eq!(hf.state, Queued);
        let mut aria = value.clone();
        aria.recover_interrupted(8);
        assert_eq!(aria.state, Paused);
        aria.recover_interrupted(9);
        assert_eq!(aria.updated_ms, 8);
        value.transition(Verifying, 8).unwrap();
        let failure = DownloadFailure::disk_full(42);
        value.fail(failure, 9).unwrap();
        assert!(value.state.is_terminal());
        assert_eq!(value.failure, Some(failure));
        assert!(failure.message().contains("42"));
        value.transition(Queued, 10).unwrap();
        assert_eq!(value.failure, None);
        value.transition(Cancelled, 11).unwrap();
        assert!(value.state.is_terminal());
        value.transition(Queued, 12).unwrap();
        assert!(!value.state.is_terminal());
        value.transition(Resolving, 13).unwrap();
        value.transition(Downloading, 14).unwrap();
        value.transition(Verifying, 15).unwrap();
        value.transition(Completed, 16).unwrap();
        assert!(value.state.is_terminal());
        assert!(value.transition(Queued, 17).is_err());
    }

    #[test]
    fn every_failure_has_a_display_message() {
        use FailureCode::*;
        for code in [
            TokenRequired,
            Forbidden,
            NotFound,
            Network,
            Integrity,
            DiskFull,
            Unsupported,
            Engine,
            CancelledByRestart,
        ] {
            assert!(!DownloadFailure::new(code).message().is_empty());
        }
    }
}
