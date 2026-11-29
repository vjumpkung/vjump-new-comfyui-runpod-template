//! Credential settings expose presence only.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use contracts::v1::{
    BandwidthRequest, CredentialRequest, CredentialTestResponse, CredentialTestResult,
    CredentialsPresence, Presence, PresenceState, SettingsResponse,
};
use infrastructure::{
    credentials::{self, CredentialKind, Credentials},
    download_engines::ManagedDownloader,
    model_sources::{CredentialProbe, ModelSources},
};

use super::{error, error_response};

#[derive(Clone)]
struct Settings {
    credentials: Arc<Credentials>,
    sources: Arc<ModelSources>,
    downloader: Arc<ManagedDownloader>,
    auth_enabled: bool,
}

pub(crate) fn routes(
    credentials: Arc<Credentials>,
    sources: Arc<ModelSources>,
    downloader: Arc<ManagedDownloader>,
    auth_enabled: bool,
) -> Router {
    Router::new()
        .route(
            "/api/v1/settings",
            get(snapshot).fallback(error::method_not_allowed),
        )
        .route(
            "/api/v1/settings/credentials/{kind}",
            put(set).delete(clear).fallback(error::method_not_allowed),
        )
        .route(
            "/api/v1/settings/credentials/{kind}/test",
            post(test_credential).fallback(error::method_not_allowed),
        )
        .route(
            "/api/v1/settings/bandwidth",
            put(set_bandwidth).fallback(error::method_not_allowed),
        )
        .with_state(Settings {
            credentials,
            sources,
            downloader,
            auth_enabled,
        })
}

async fn snapshot(State(settings): State<Settings>) -> Json<SettingsResponse> {
    Json(SettingsResponse {
        credentials: CredentialsPresence {
            civitai: present(settings.credentials.presence(CredentialKind::Civitai)),
            huggingface: present(settings.credentials.presence(CredentialKind::HuggingFace)),
        },
        auth_enabled: settings.auth_enabled,
        bandwidth_limit_bps: Some(settings.downloader.bandwidth_limit().await),
    })
}

async fn set(
    State(settings): State<Settings>,
    Path(kind): Path<String>,
    body: Result<Json<CredentialRequest>, JsonRejection>,
) -> Response {
    let Some(kind) = parse_kind(&kind) else {
        return error::not_found();
    };
    if let Ok(Json(body)) = body
        && settings.credentials.set(kind, body.value).is_ok()
    {
        return StatusCode::NO_CONTENT.into_response();
    }
    error_response(
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid",
        "Supply a credential between 1 and 512 characters.",
    )
}

async fn clear(State(settings): State<Settings>, Path(kind): Path<String>) -> Response {
    let Some(kind) = parse_kind(&kind) else {
        return error::not_found();
    };
    settings.credentials.clear(kind);
    StatusCode::NO_CONTENT.into_response()
}

async fn test_credential(State(settings): State<Settings>, Path(kind): Path<String>) -> Response {
    let Some(kind) = parse_kind(&kind) else {
        return error::not_found();
    };
    let result = match settings.sources.test_credential(kind).await {
        CredentialProbe::Ok => CredentialTestResult::Ok,
        CredentialProbe::Rejected => CredentialTestResult::Rejected,
        CredentialProbe::Network => CredentialTestResult::Network,
    };
    Json(CredentialTestResponse { result }).into_response()
}

async fn set_bandwidth(
    State(settings): State<Settings>,
    body: Result<Json<BandwidthRequest>, JsonRejection>,
) -> Response {
    let Ok(Json(body)) = body else {
        return error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
            "Supply a bandwidth limit in bytes per second.",
        );
    };
    if body.bandwidth_limit_bps > (1 << 53) - 1 {
        return error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
            "The bandwidth limit is too large.",
        );
    }
    match settings
        .downloader
        .set_bandwidth_limit(body.bandwidth_limit_bps)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "Could not update aria2's bandwidth limit.",
        ),
    }
}

fn parse_kind(kind: &str) -> Option<CredentialKind> {
    match kind {
        "civitai" => Some(CredentialKind::Civitai),
        "huggingface" => Some(CredentialKind::HuggingFace),
        _ => None,
    }
}

fn present(value: credentials::Presence) -> Presence {
    Presence {
        state: match value {
            credentials::Presence::Unset => PresenceState::Unset,
            credentials::Presence::Env => PresenceState::Env,
            credentials::Presence::Runtime => PresenceState::Runtime,
        },
    }
}
