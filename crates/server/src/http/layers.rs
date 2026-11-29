//! Middleware shared by both listeners: request id and log (NFR-OBS-1), security headers
//! (FR-BE-CFG-8, NFR-SEC-7) and the 1 MiB body limit (NFR-SEC-4). There is deliberately no
//! CORS layer: the API is same-origin only.

use std::{
    error::Error,
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

use axum::{
    Router,
    body::{Body, HttpBody, to_bytes},
    extract::{DefaultBodyLimit, Request},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::Response,
};
use http_body_util::LengthLimitError;

use super::{error::error_response, is_api_path, legacy};

/// Largest accepted request body.
pub(super) const MAX_BODY_BYTES: usize = 1024 * 1024;

/// Content-Security-Policy of `index.html` (NFR-SEC-7). Any relaxation needs a `D-n`.
pub(super) const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self'; \
connect-src 'self'; img-src 'self' data: blob:; font-src 'self'; \
style-src 'self' 'unsafe-inline'; frame-ancestors 'self'";

static NEXT_REQUEST_ID: AtomicU64 = AtomicU64::new(1);

/// Wraps `router` with the shared layers. Outermost first: request log, security headers,
/// body-size guard.
pub(super) fn apply(router: Router) -> Router {
    router
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(middleware::from_fn(limit_api_body))
        .layer(middleware::from_fn(security_headers))
        .layer(middleware::from_fn(request_log))
}

/// Logs one line per request: id, method, path without the query, status and latency.
/// Snapshots (`GET`/`HEAD`) log at debug level, mutations at info level.
async fn request_log(request: Request, next: Next) -> Response {
    let id = NEXT_REQUEST_ID.fetch_add(1, Ordering::Relaxed);
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let started = Instant::now();
    let response = next.run(request).await;
    let status = response.status().as_u16();
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if method == Method::GET || method == Method::HEAD {
        tracing::debug!(request_id = id, %method, %path, status, latency_ms, "request");
    } else {
        tracing::info!(request_id = id, %method, %path, status, latency_ms, "request");
    }
    response
}

/// Adds `X-Content-Type-Options` and `Referrer-Policy` to every response, and the CSP to
/// HTML responses.
async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let is_html = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .trim_start()
                .to_ascii_lowercase()
                .starts_with("text/html")
        });
    let headers = response.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    if is_html {
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CONTENT_SECURITY_POLICY),
        );
    }
    response
}

/// Checks declared and streamed lengths, including on handlers that ignore the request body.
async fn limit_api_body(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if !is_api_path(path) {
        return next.run(request).await;
    }
    let is_legacy = matches!(
        path,
        legacy::CHECK_CUDA_PATH | super::downloads::LEG_IMPORT_PATH | super::nodes::LEG_NODE_PATH
    ) || path
        .strip_prefix(super::nodes::LEG_NODE_PATH)
        .is_some_and(|rest| rest.starts_with('/'));
    let respond = |status, code, message| {
        if is_legacy {
            legacy::error(status, message)
        } else {
            error_response(status, code, message)
        }
    };
    let too_large = || {
        respond(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "Request body is larger than 1 MiB.",
        )
    };
    let declared = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());
    if declared.is_some_and(|length| length > MAX_BODY_BYTES as u64) {
        return too_large();
    }
    if request
        .body()
        .size_hint()
        .upper()
        .is_some_and(|length| length <= MAX_BODY_BYTES as u64)
    {
        return next.run(request).await;
    }

    let (parts, body) = request.into_parts();
    match to_bytes(body, MAX_BODY_BYTES).await {
        Ok(bytes) => {
            next.run(Request::from_parts(parts, Body::from(bytes)))
                .await
        }
        Err(error)
            if error
                .source()
                .is_some_and(|source| source.is::<LengthLimitError>()) =>
        {
            too_large()
        }
        Err(_) => respond(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Could not read request body.",
        ),
    }
}
