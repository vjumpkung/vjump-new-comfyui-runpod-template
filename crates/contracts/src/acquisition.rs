use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::v1::ResourceItem;

/// Public view of one download job.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct DownloadJob {
    /// Job ID.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Source with sensitive data removed.
    pub url_redacted: String,
    /// Managed category.
    pub category: String,
    /// Source provider.
    pub provider: DownloadProvider,
    /// Selected transfer engine.
    pub engine: DownloadEngine,
    /// Current state.
    pub state: DownloadState,
    /// Last sanitized failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub failure: Option<DownloadFailure>,
    /// Target basename.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub file_name: Option<String>,
    /// Destination relative to its model root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dest_rel: Option<String>,
    /// Bytes downloaded.
    pub bytes_done: u64,
    /// Expected bytes when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bytes_total: Option<u64>,
    /// Bytes per second when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub speed_bps: Option<u64>,
    /// Remaining seconds when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub eta_s: Option<u64>,
    /// Whether the progress is estimated.
    pub estimated: bool,
    /// Completed verification method or null.
    pub verified: Option<DownloadVerification>,
    /// Creation time in epoch milliseconds.
    pub created_ms: u64,
    /// Update time in epoch milliseconds.
    pub updated_ms: u64,
    /// Number of attempts.
    pub attempts: u32,
}

/// A stable code and sanitized download failure description.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct DownloadFailure {
    /// Failure classification.
    pub code: DownloadFailureCode,
    /// Human-readable sanitized description.
    pub message: String,
}

/// Request a custom URL download.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct DownloadRequest {
    /// Provider or direct HTTP(S) URL.
    pub url: String,
    /// Optional custom filename. The provider's extension is added unless the name already ends with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    /// Target model category.
    pub category: String,
    /// Choice after a filename conflict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub on_conflict: Option<ConflictPolicy>,
}

/// Acknowledgment of a single URL submission.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct DownloadResponse {
    /// Submission result.
    pub result: DownloadOutcome,
    /// Associated job if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub job: Option<DownloadJob>,
}

/// Queue selected packs and omit specific items.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct PacksRequest {
    /// Selected pack IDs.
    pub pack_ids: Vec<String>,
    /// Source URLs to skip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub exclude_urls: Option<Vec<String>>,
}

/// Imports either a resource list or a URL to one.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct ImportRequest {
    /// Inline list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub items: Option<Vec<ResourceItem>>,
    /// HTTP(S) URL of a resource list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
}

/// Result of a resource-list or pack submission.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct BatchResponse {
    /// Number of jobs created or queued for retry.
    pub created: usize,
    /// Number of items that did not create a job.
    pub skipped: usize,
    /// Individual results in input order.
    pub results: Vec<BatchItem>,
}

/// One item outcome from a batched submission.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct BatchItem {
    /// Sanitized source URL.
    pub url: String,
    /// Outcome for this item.
    pub result: DownloadOutcome,
    /// Related job if one exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub job_id: Option<String>,
}

/// Safe server settings returned to the client.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct SettingsResponse {
    /// Presence only.
    pub credentials: CredentialsPresence,
    /// Whether the manager uses a shared session token.
    pub auth_enabled: bool,
    /// Global aria2 transfer cap in bytes per second. Zero is unlimited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub bandwidth_limit_bps: Option<u64>,
}

/// Changes the aria2 transfer cap for the current manager session.
#[derive(Deserialize, TS)]
#[ts(export)]
pub struct BandwidthRequest {
    /// Bytes per second. Zero is unlimited.
    #[ts(type = "number")]
    pub bandwidth_limit_bps: u64,
}

/// Result of testing a configured provider credential.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum CredentialTestResult {
    /// The provider accepted the credential.
    Ok,
    /// The credential was absent or refused.
    Rejected,
    /// The provider could not be reached or returned an unexpected response.
    Network,
}

/// Safe response from a credential probe.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct CredentialTestResponse {
    /// Provider outcome without response body or credential values.
    pub result: CredentialTestResult,
}

/// Presence of each provider's credential.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct CredentialsPresence {
    /// CivitAI token presence.
    pub civitai: Presence,
    /// Hugging Face token presence.
    pub huggingface: Presence,
}

/// Token presence without the token value.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct Presence {
    /// Whether a credential is available and where it came from.
    pub state: PresenceState,
}

/// Sets one provider credential for this manager session.
#[derive(Deserialize, TS)]
#[ts(export)]
pub struct CredentialRequest {
    /// Credential supplied by the user.
    pub value: String,
}

/// Byte counters and rate for an existing job.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct DownloadProgress {
    /// Existing job ID.
    pub id: String,
    /// Bytes read so far.
    pub bytes_done: u64,
    /// Expected bytes when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bytes_total: Option<u64>,
    /// Current rate in bytes per second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub speed_bps: Option<u64>,
    /// Estimated seconds remaining.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub eta_s: Option<u64>,
    /// Whether the values are estimates.
    pub estimated: bool,
}

/// A job was removed from the queue or history.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct DownloadRemoved {
    /// Removed job ID.
    pub id: String,
}

/// A provider credential is missing or was rejected.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct TokenRequired {
    /// Provider requiring a credential.
    pub provider: CredentialKind,
    /// Reason the transfer needs a credential.
    pub reason: TokenReason,
    /// Failed job to retry if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub job_id: Option<String>,
    /// Display label of the failed resource.
    pub name: String,
    /// Redacted source URL.
    pub url_redacted: String,
    /// Target category.
    pub category: String,
}

/// Service hosting the file.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum DownloadProvider {
    /// CivitAI.
    Civitai,
    /// Hugging Face.
    Huggingface,
    /// Google Drive.
    Gdrive,
    /// Direct HTTP(S).
    Direct,
}

/// Transfer engine for a job.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum DownloadEngine {
    /// The aria2 RPC daemon.
    Aria2,
    /// Hugging Face CLI.
    Hf,
    /// Google Drive helper.
    Gdown,
}

/// Download job lifecycle.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    /// Waiting for capacity.
    Queued,
    /// Looking up metadata.
    Resolving,
    /// Transferring data.
    Downloading,
    /// Checking and placing the file.
    Verifying,
    /// Target is ready.
    Completed,
    /// Paused by the user or restart policy.
    Paused,
    /// An error stopped the job.
    Failed,
    /// Cancelled by the user.
    Cancelled,
}

/// Stable values for download failures.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum DownloadFailureCode {
    /// Provider token is required.
    TokenRequired,
    /// Provider refused access.
    Forbidden,
    /// Resource was not found.
    NotFound,
    /// Transient network or provider error.
    Network,
    /// File failed verification.
    Integrity,
    /// Destination has insufficient free space.
    DiskFull,
    /// Unsupported download input.
    Unsupported,
    /// Local engine failure.
    Engine,
    /// Private or incompatible transfer interrupted by restart.
    CancelledByRestart,
}

/// Verification performed during finalization.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum DownloadVerification {
    /// Verified SHA-256.
    Sha256,
    /// Matched the expected byte count.
    Size,
    /// No expected size or hash was available.
    Unverified,
}

/// What to do with an existing file when hashes are unavailable.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    /// Replace the existing file at finalization.
    Overwrite,
    /// Choose another basename.
    KeepBoth,
    /// Keep the existing file and skip the transfer.
    Skip,
}

/// Result of queue submission.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum DownloadOutcome {
    /// Created a new job.
    Created,
    /// Queued an existing job again.
    Retrying,
    /// An active job already exists.
    Duplicate,
    /// The existing destination can be used.
    AlreadyDownloaded,
    /// The input item failed validation.
    Invalid,
    /// A provider requires a credential.
    TokenRequired,
    /// Could not accept the item.
    Failed,
}

/// Source of a credential, if available.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum PresenceState {
    /// No credential is set.
    Unset,
    /// Loaded from the startup environment.
    Env,
    /// Set for this session.
    Runtime,
}

/// A provider accepting user credentials.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum CredentialKind {
    /// CivitAI API token.
    Civitai,
    /// Hugging Face token.
    Huggingface,
}

/// Why a provider needs a token.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum TokenReason {
    /// No token was supplied.
    Missing,
    /// The supplied token was rejected.
    Rejected,
}
