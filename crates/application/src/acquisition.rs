//! One submission use case and the provider, destination and engine ports.

use std::{future::Future, path::PathBuf, pin::Pin, sync::Arc, time::Duration};

use domain::{
    acquisition::{
        Category, DownloadFailure, EngineKind, ExpectedHash, FailureCode, JobId, Progress,
        ProviderIdentity, SourceRef,
    },
    shared::SafeName,
};

/// Sendable port result without a dependency on an async runtime.
pub type PortFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Common input for custom downloads, packs and imports.
#[derive(Clone)]
pub struct DownloadInput {
    /// Original private URL.
    pub url: String,
    /// Custom filename (the provider extension is added unless present) or batch display label.
    pub name: Option<String>,
    /// Destination category.
    pub category: Category,
    /// Chosen policy for a custom filename conflict.
    pub on_conflict: Option<ConflictPolicy>,
}

/// How an item entered the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadMode {
    /// A custom single download.
    Custom,
    /// One pack or import item.
    Batch,
}

/// The choice supplied by the user after a custom filename conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictPolicy {
    /// Replace the existing file at atomic finish.
    Overwrite,
    /// Choose the next free numbered filename.
    KeepBoth,
    /// Keep the existing file and skip the job.
    Skip,
}

/// A provider-aware source with a preliminary canonical identity.
#[derive(Clone)]
pub struct IdentifiedSource {
    /// Original private URL and provider.
    pub source: SourceRef,
    /// Identity that can be determined without a network call.
    pub identity: ProviderIdentity,
}

/// Metadata and the exact identity of the selected provider file.
#[derive(Clone)]
pub struct ResolvedDownload {
    /// Canonical identity of the resolved provider file.
    pub identity: ProviderIdentity,
    /// Provider-derived basename.
    pub file_name: SafeName,
    /// Expected number of bytes if known.
    pub expected_size: Option<u64>,
    /// Authoritative SHA-256 if known.
    pub expected_hash: Option<ExpectedHash>,
    /// Private parameters used by the selected engine.
    pub source: TransferSource,
}

/// Private engine parameters that stay in memory.
#[derive(Clone)]
pub enum TransferSource {
    /// An aria2 download.
    Aria2 {
        /// Exact URL sent to aria2 over RPC.
        url: String,
        /// Optional authorization reserved for an HF-hosted fallback.
        hf_bearer: Option<String>,
        /// Whether the URL is a provider signature that can expire.
        signed: bool,
    },
    /// A Hugging Face CLI download with a host-restricted aria2 fallback.
    HuggingFace {
        /// Owner and repository.
        repo: String,
        /// Requested revision.
        revision: String,
        /// File path within the repository.
        path: String,
        /// `dataset` or `space`, if applicable.
        repo_type: Option<String>,
        /// URL for the HF-hosted fallback.
        url: String,
        /// Optional authorization from the token store.
        token: Option<String>,
    },
    /// A Google Drive subprocess download.
    GoogleDrive {
        /// URL understood by the Drive driver.
        url: String,
    },
}

impl TransferSource {
    /// Default engine before the adapter attempts any fallback.
    pub const fn engine(&self) -> EngineKind {
        match self {
            Self::Aria2 { .. } => EngineKind::Aria2,
            Self::HuggingFace { .. } => EngineKind::Hf,
            Self::GoogleDrive { .. } => EngineKind::Gdown,
        }
    }
}

/// Whether the adapter failure admits another attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryDisposition {
    /// A permanent failure, typically 4xx.
    Never,
    /// A connection or 5xx failure.
    Backoff,
    /// An expired signed URL needs fresh provider metadata.
    RefreshSource,
}

/// Why the current provider authentication attempt needs a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenReason {
    /// No token was available.
    Missing,
    /// The provider rejected the available token.
    Rejected,
}

/// An adapter error made entirely from public, typed data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdapterFailure {
    /// Stable job failure.
    pub failure: DownloadFailure,
    /// Automatic retry eligibility.
    pub retry: RetryDisposition,
    /// Present when authentication requires attention.
    pub token_reason: Option<TokenReason>,
}

impl AdapterFailure {
    /// A permanent failure.
    pub const fn permanent(code: FailureCode) -> Self {
        Self {
            failure: DownloadFailure::new(code),
            retry: RetryDisposition::Never,
            token_reason: None,
        }
    }

    /// A retryable network or server failure.
    pub const fn network() -> Self {
        Self {
            retry: RetryDisposition::Backoff,
            ..Self::permanent(FailureCode::Network)
        }
    }

    /// A signed URL that should be resolved again before retrying.
    pub const fn expired() -> Self {
        Self {
            retry: RetryDisposition::RefreshSource,
            ..Self::permanent(FailureCode::Forbidden)
        }
    }

    /// A missing or rejected provider token.
    pub const fn token_required(reason: TokenReason) -> Self {
        Self {
            token_reason: Some(reason),
            ..Self::permanent(FailureCode::TokenRequired)
        }
    }
}

/// Provider metadata adapter.
pub trait Resolver: Send + Sync {
    /// Validates the URL, detects its provider and computes a preliminary identity.
    fn identify(&self, url: &str) -> Result<IdentifiedSource, AdapterFailure>;

    /// Identifies the concrete file and produces private engine parameters.
    fn resolve<'a>(
        &'a self,
        source: &'a IdentifiedSource,
    ) -> PortFuture<'a, Result<ResolvedDownload, AdapterFailure>>;
}

/// Model destination adapter.
pub trait Destination: Send + Sync {
    /// Returns the model folder for the category.
    fn directory<'a>(
        &'a self,
        category: &'a Category,
    ) -> PortFuture<'a, Result<PathBuf, AdapterFailure>>;
}

/// Paths and private source for one engine attempt.
pub struct TransferRequest {
    /// Stable ID, reused across engine restarts.
    pub job_id: JobId,
    /// Same-filesystem staging directory owned by the queue.
    pub staging_dir: PathBuf,
    /// Exact regular file the engine must produce before returning success.
    pub output_path: PathBuf,
    /// True when the engine may reuse the existing aria2 partial.
    pub resume: bool,
    /// Private data used only by the engine.
    pub source: TransferSource,
    /// Sends an engine sample to the queue.
    pub report_progress: Arc<dyn Fn(Progress) + Send + Sync>,
}

/// Requested disposition for an in-flight transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopTransfer {
    /// Pause aria2 or stop an engine that restarts on resume.
    Pause,
    /// Remove aria2 or stop the subprocess before deleting staged files.
    Cancel,
}

/// A transfer that can be awaited concurrently with a pause or cancellation.
pub trait Transfer: Send + Sync {
    /// The effective engine after any startup fallback.
    fn engine(&self) -> EngineKind;

    /// Waits for the engine to finish writing its output.
    fn wait(&self) -> PortFuture<'_, Result<EngineKind, AdapterFailure>>;

    /// Stops writes before returning success. A stopped handle can still be cancelled.
    fn stop(&self, action: StopTransfer) -> PortFuture<'_, Result<(), AdapterFailure>>;
}

/// Transfer engine adapter.
pub trait Downloader: Send + Sync {
    /// Starts or resumes a transfer, returning any startup failure.
    fn start(
        &self,
        request: TransferRequest,
    ) -> PortFuture<'_, Result<Arc<dyn Transfer>, AdapterFailure>>;
}

/// Legacy resource-list item for history export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceItem {
    /// Display name.
    pub name: String,
    /// Display-safe source URL.
    pub url: String,
    /// Model category, serialized as `type` by the HTTP adapter.
    pub category: Category,
}

/// The queue boundary shared by every submission entry point.
pub trait DownloadSubmission: Send + Sync {
    /// Public outcome.
    type Outcome;
    /// Public admission error.
    type Error;

    /// Admits one validated, identified item.
    fn submit(
        &self,
        input: DownloadInput,
        mode: DownloadMode,
        source: IdentifiedSource,
    ) -> PortFuture<'_, Result<Self::Outcome, Self::Error>>;
}

/// Common enqueue use case for all download entry points (FR-BE-DL-1).
pub struct EnqueueDownload<'a, Q> {
    resolver: &'a dyn Resolver,
    queue: &'a Q,
}

impl<'a, Q: DownloadSubmission> EnqueueDownload<'a, Q> {
    /// Wires the resolver and queue boundary.
    pub fn new(resolver: &'a dyn Resolver, queue: &'a Q) -> Self {
        Self { resolver, queue }
    }

    /// Identifies and submits one item.
    pub async fn execute(
        &self,
        input: DownloadInput,
        mode: DownloadMode,
    ) -> Result<Q::Outcome, Q::Error>
    where
        Q::Error: From<AdapterFailure>,
    {
        let source = self.resolver.identify(&input.url)?;
        self.queue.submit(input, mode, source).await
    }
}

/// Retry delay after the current attempt, or no retry once the budget is spent.
pub const fn retry_delay(attempts: u32, disposition: RetryDisposition) -> Option<Duration> {
    match (disposition, attempts) {
        (RetryDisposition::Backoff, 1) => Some(Duration::from_secs(5)),
        (RetryDisposition::Backoff, 2) => Some(Duration::from_secs(20)),
        (RetryDisposition::Backoff, 3) => Some(Duration::from_secs(60)),
        (RetryDisposition::RefreshSource, 1..=3) => Some(Duration::ZERO),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::acquisition::{Provider, SourceRef};
    use std::task::{Context, Poll, Waker};

    struct FixtureResolver;

    impl Resolver for FixtureResolver {
        fn identify(&self, url: &str) -> Result<IdentifiedSource, AdapterFailure> {
            if url.is_empty() {
                return Err(AdapterFailure::permanent(FailureCode::Unsupported));
            }
            Ok(IdentifiedSource {
                source: SourceRef::Direct(url.to_owned()),
                identity: ProviderIdentity::new(Provider::Direct, url),
            })
        }

        fn resolve<'a>(
            &'a self,
            _: &'a IdentifiedSource,
        ) -> PortFuture<'a, Result<ResolvedDownload, AdapterFailure>> {
            panic!("submission leaves metadata resolution to the queue")
        }
    }

    struct FixtureQueue;

    impl DownloadSubmission for FixtureQueue {
        type Outcome = (String, DownloadMode);
        type Error = AdapterFailure;

        fn submit(
            &self,
            input: DownloadInput,
            mode: DownloadMode,
            source: IdentifiedSource,
        ) -> PortFuture<'_, Result<Self::Outcome, Self::Error>> {
            Box::pin(async move {
                assert_eq!(input.category.as_str(), "loras");
                assert_eq!(source.source.url(), input.url);
                Ok((source.identity.key, mode))
            })
        }
    }

    #[test]
    fn validates_before_forwarding_the_input_and_mode_to_the_queue() {
        let use_case = EnqueueDownload::new(&FixtureResolver, &FixtureQueue);
        let input = |url: &str| DownloadInput {
            url: url.to_owned(),
            name: None,
            category: Category::new("loras").unwrap(),
            on_conflict: None,
        };
        let mut cx = Context::from_waker(Waker::noop());
        let url = "https://fixture.invalid/model.bin";
        assert_eq!(
            std::pin::pin!(use_case.execute(input(url), DownloadMode::Batch)).poll(&mut cx),
            Poll::Ready(Ok((url.to_owned(), DownloadMode::Batch)))
        );
        assert_eq!(
            std::pin::pin!(use_case.execute(input(""), DownloadMode::Custom)).poll(&mut cx),
            Poll::Ready(Err(AdapterFailure::permanent(FailureCode::Unsupported)))
        );
    }

    #[test]
    fn retry_policy_limits_network_and_signature_refreshes() {
        let network = AdapterFailure::network();
        assert_eq!(network.failure.code, FailureCode::Network);
        assert_eq!(
            [1, 2, 3, 4].map(|attempts| retry_delay(attempts, network.retry)),
            [
                Some(Duration::from_secs(5)),
                Some(Duration::from_secs(20)),
                Some(Duration::from_secs(60)),
                None
            ]
        );
        assert_eq!(
            retry_delay(3, AdapterFailure::expired().retry),
            Some(Duration::ZERO)
        );
        assert_eq!(retry_delay(4, AdapterFailure::expired().retry), None);
        let auth = AdapterFailure::token_required(TokenReason::Rejected);
        assert_eq!(auth.token_reason, Some(TokenReason::Rejected));
        assert_eq!(retry_delay(1, auth.retry), None);
    }

    #[test]
    fn default_engine_matches_the_transfer_source() {
        let aria = TransferSource::Aria2 {
            url: String::new(),
            hf_bearer: None,
            signed: false,
        };
        let hub = TransferSource::HuggingFace {
            repo: String::new(),
            revision: String::new(),
            path: String::new(),
            repo_type: None,
            url: String::new(),
            token: None,
        };
        let drive = TransferSource::GoogleDrive { url: String::new() };
        assert_eq!(
            [aria.engine(), hub.engine(), drive.engine()],
            [EngineKind::Aria2, EngineKind::Hf, EngineKind::Gdown]
        );
    }
}
