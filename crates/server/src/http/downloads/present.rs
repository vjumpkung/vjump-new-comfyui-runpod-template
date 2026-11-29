use application::acquisition::TokenReason as AdapterTokenReason;
use contracts::v1::{
    CredentialKind, DownloadEngine, DownloadFailure, DownloadFailureCode, DownloadJob,
    DownloadProgress, DownloadProvider, DownloadState, DownloadVerification, TokenReason,
    TokenRequired,
};
use domain::acquisition::{
    self, EngineKind, FailureCode, JobId, JobState, Progress, Provider, Verified,
};

pub(crate) fn job(value: acquisition::DownloadJob) -> DownloadJob {
    let DownloadProgress {
        id,
        bytes_done,
        bytes_total,
        speed_bps,
        eta_s,
        estimated,
    } = progress(value.id, value.progress);
    DownloadJob {
        id,
        name: value.name,
        url_redacted: value.url_redacted,
        category: value.category.to_string(),
        provider: match value.provider {
            Provider::CivitAi => DownloadProvider::Civitai,
            Provider::HuggingFace => DownloadProvider::Huggingface,
            Provider::GoogleDrive => DownloadProvider::Gdrive,
            Provider::Direct => DownloadProvider::Direct,
        },
        engine: match value.engine {
            EngineKind::Aria2 => DownloadEngine::Aria2,
            EngineKind::Hf => DownloadEngine::Hf,
            EngineKind::Gdown => DownloadEngine::Gdown,
        },
        state: match value.state {
            JobState::Queued => DownloadState::Queued,
            JobState::Resolving => DownloadState::Resolving,
            JobState::Downloading => DownloadState::Downloading,
            JobState::Verifying => DownloadState::Verifying,
            JobState::Completed => DownloadState::Completed,
            JobState::Paused => DownloadState::Paused,
            JobState::Failed => DownloadState::Failed,
            JobState::Cancelled => DownloadState::Cancelled,
        },
        failure: value.failure.map(failure),
        file_name: value.file_name.map(|name| name.as_str().to_owned()),
        dest_rel: value.dest_rel,
        bytes_done,
        bytes_total,
        speed_bps,
        eta_s,
        estimated,
        verified: value.verified.map(|value| match value {
            Verified::Sha256 => DownloadVerification::Sha256,
            Verified::Size => DownloadVerification::Size,
            Verified::Unverified => DownloadVerification::Unverified,
        }),
        created_ms: value.created_ms,
        updated_ms: value.updated_ms,
        attempts: value.attempts,
    }
}

fn failure(value: acquisition::DownloadFailure) -> DownloadFailure {
    DownloadFailure {
        code: match value.code {
            FailureCode::TokenRequired => DownloadFailureCode::TokenRequired,
            FailureCode::Forbidden => DownloadFailureCode::Forbidden,
            FailureCode::NotFound => DownloadFailureCode::NotFound,
            FailureCode::Network => DownloadFailureCode::Network,
            FailureCode::Integrity => DownloadFailureCode::Integrity,
            FailureCode::DiskFull => DownloadFailureCode::DiskFull,
            FailureCode::Unsupported => DownloadFailureCode::Unsupported,
            FailureCode::Engine => DownloadFailureCode::Engine,
            FailureCode::CancelledByRestart => DownloadFailureCode::CancelledByRestart,
        },
        message: value.message(),
    }
}

pub(crate) fn progress(id: JobId, value: Progress) -> DownloadProgress {
    DownloadProgress {
        id: id.to_string(),
        bytes_done: value.bytes_done,
        bytes_total: value.bytes_total,
        speed_bps: value.speed_bps,
        eta_s: value.eta_s,
        estimated: value.estimated,
    }
}

pub(super) fn credential_kind(provider: Provider) -> Option<CredentialKind> {
    match provider {
        Provider::CivitAi => Some(CredentialKind::Civitai),
        Provider::HuggingFace => Some(CredentialKind::Huggingface),
        Provider::GoogleDrive | Provider::Direct => None,
    }
}

pub(super) fn token_reason(reason: AdapterTokenReason) -> TokenReason {
    match reason {
        AdapterTokenReason::Missing => TokenReason::Missing,
        AdapterTokenReason::Rejected => TokenReason::Rejected,
    }
}

pub(crate) fn token_required(
    value: acquisition::DownloadJob,
    reason: AdapterTokenReason,
) -> Option<TokenRequired> {
    Some(TokenRequired {
        provider: credential_kind(value.provider)?,
        reason: token_reason(reason),
        job_id: Some(value.id.to_string()),
        name: value.name,
        url_redacted: value.url_redacted,
        category: value.category.to_string(),
    })
}
