//! Credential settings expose presence only.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, put},
};
use contracts::v1::{
    CredentialRequest, CredentialsPresence, Presence, PresenceState, SettingsResponse,
};
use infrastructure::credentials::{self, CredentialKind, Credentials};

use super::{error, error_response};

pub(crate) fn routes(credentials: Arc<Credentials>) -> Router {
    Router::new()
        .route(
            "/api/v1/settings",
            get(snapshot).fallback(error::method_not_allowed),
        )
        .route(
            "/api/v1/settings/credentials/{kind}",
            put(set).delete(clear).fallback(error::method_not_allowed),
        )
        .with_state(credentials)
}

async fn snapshot(State(credentials): State<Arc<Credentials>>) -> Json<SettingsResponse> {
    Json(SettingsResponse {
        credentials: CredentialsPresence {
            civitai: present(credentials.presence(CredentialKind::Civitai)),
            huggingface: present(credentials.presence(CredentialKind::HuggingFace)),
        },
        auth_enabled: false,
    })
}

async fn set(
    State(credentials): State<Arc<Credentials>>,
    Path(kind): Path<String>,
    body: Result<Json<CredentialRequest>, JsonRejection>,
) -> Response {
    let Some(kind) = parse_kind(&kind) else {
        return error::not_found();
    };
    if let Ok(Json(body)) = body
        && credentials.set(kind, body.value).is_ok()
    {
        return StatusCode::NO_CONTENT.into_response();
    }
    error_response(
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid",
        "Supply a credential between 1 and 512 characters.",
    )
}

async fn clear(State(credentials): State<Arc<Credentials>>, Path(kind): Path<String>) -> Response {
    let Some(kind) = parse_kind(&kind) else {
        return error::not_found();
    };
    credentials.clear(kind);
    StatusCode::NO_CONTENT.into_response()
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
