//! v1 error envelope responses (`04-contracts.md` section 1).

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use contracts::v1::{ErrorBody, ErrorEnvelope};

/// Builds a response with the v1 error envelope.
pub fn error_response(status: StatusCode, code: &str, message: &str) -> Response {
    with_details(status, code, message, None)
}

pub(super) fn with_details(
    status: StatusCode,
    code: &str,
    message: &str,
    details: Option<serde_json::Value>,
) -> Response {
    let envelope = ErrorEnvelope {
        error: ErrorBody {
            code: code.to_owned(),
            message: message.to_owned(),
            details,
        },
    };
    (status, Json(envelope)).into_response()
}

/// `404 not_found` for unknown API and internal routes.
pub(super) fn not_found() -> Response {
    error_response(StatusCode::NOT_FOUND, "not_found", "Resource not found.")
}

/// Handler form of [`not_found`].
pub(super) async fn not_found_handler() -> Response {
    not_found()
}

/// Unsupported methods on v1 routes still use the v1 envelope.
pub(super) async fn method_not_allowed() -> Response {
    error_response(
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "Method not allowed.",
    )
}
