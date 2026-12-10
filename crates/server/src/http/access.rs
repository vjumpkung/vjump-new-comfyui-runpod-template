//! Authentication for the public listener and server-rendered fallback pages.

mod pages;
mod session;

#[cfg(test)]
mod tests;

use std::net::SocketAddr;

use axum::{
    Form, Json, Router,
    extract::{ConnectInfo, FromRequest, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use infrastructure::{comfy_runtime::ComfyRuntime, system::System, tunnels::Tunnels};
use serde::{Deserialize, Serialize};

use super::{error, error_response, is_api_path, mcp};
use session::{Check, LoginOutcome, matching_origin, request_ip, secure};

pub(crate) use session::Access;

pub(crate) fn routes(
    access: Access,
    runtime: ComfyRuntime,
    system: System,
    tunnels: Tunnels,
) -> Router {
    auth_routes(access).merge(pages::routes(runtime, system, tunnels))
}

fn auth_routes(access: Access) -> Router {
    Router::new()
        .route("/login", get(login_page).post(login))
        .route("/access.css", get(pages::stylesheet))
        .route(
            "/api/v1/auth/login",
            post(login).fallback(error::method_not_allowed),
        )
        .route(
            "/api/v1/auth/logout",
            post(logout).fallback(error::method_not_allowed),
        )
        .route(
            "/api/v1/auth/session",
            get(session_status).fallback(error::method_not_allowed),
        )
        .with_state(access)
}

/// Only the public router uses this layer. The loopback control plane has its own bind address.
pub(crate) fn apply(router: Router, access: Access) -> Router {
    router.layer(middleware::from_fn_with_state(access, guard))
}

async fn guard(State(access): State<Access>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if matches!(
        path,
        "/assets/login-font-latin-400.woff2" | "/assets/login-font-latin-700.woff2"
    ) {
        let mut response = next.run(request).await;
        // These two asset paths are stable for the server-rendered pages.
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        return response;
    }
    if !access.enabled() {
        return next.run(request).await;
    }
    // MCP clients are not browsers: they send the manager token as a bearer header instead
    // of holding a session cookie. No other path accepts one.
    if path == mcp::PATH
        && let Some(token) = bearer_token(request.headers())
    {
        return no_store(bearer(&access, request, &token, next).await);
    }

    let exempt = matches!(path, "/login" | "/access.css" | "/api/v1/health")
        || (path.starts_with("/api/v1/auth/")
            && !(path == "/api/v1/auth/logout" && request.method() == Method::POST));
    let response = if exempt {
        next.run(request).await
    } else if !access.authenticated(request.headers()) {
        if wants_html(&request) {
            Redirect::to("/login").into_response()
        } else {
            access_error(
                path,
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "Sign in first.",
            )
        }
    } else if origin_required(&request) && !matching_origin(request.uri(), request.headers()) {
        access_error(
            path,
            StatusCode::FORBIDDEN,
            "forbidden",
            "Origin must match the manager.",
        )
    } else {
        next.run(request).await
    };
    // Vite assets are ordinarily immutable. An authenticated response must not be reusable
    // by a shared cache or by a browser after the session cookie has been cleared.
    no_store(response)
}

/// The token of an `Authorization: Bearer` header. The scheme is case-insensitive.
fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let (scheme, token) = headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim().to_owned())
}

/// A valid bearer token replaces the session cookie and the mutation Origin requirement. A
/// browser-sent Origin must still match, and the header is dropped before the MCP service.
async fn bearer(access: &Access, mut request: Request, token: &str, next: Next) -> Response {
    let client = request_ip(
        request
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .map(|peer| peer.0.ip()),
        request.headers(),
    );
    match access.verify_bearer(client, token) {
        Check::Accepted => {}
        Check::Rejected => {
            return access_error(
                mcp::PATH,
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "The bearer token is incorrect.",
            );
        }
        Check::Limited(retry_after) => {
            let mut response = access_error(
                mcp::PATH,
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "Too many attempts. Try again in a minute.",
            );
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, retry_after.into());
            return response;
        }
    }
    if request.headers().contains_key(header::ORIGIN)
        && !matching_origin(request.uri(), request.headers())
    {
        return access_error(
            mcp::PATH,
            StatusCode::FORBIDDEN,
            "forbidden",
            "Origin must match the manager.",
        );
    }
    request.headers_mut().remove(header::AUTHORIZATION);
    next.run(request).await
}

fn origin_required(request: &Request) -> bool {
    !request.method().is_safe()
        // Browser WebSocket clients always send Origin, including same-site cross-origin pages.
        || (request.uri().path() == "/api/v1/ws"
            && request.headers().contains_key(header::ORIGIN))
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn wants_html(request: &Request) -> bool {
    let path = request.uri().path();
    !is_api_path(path)
        && path != "/ws"
        && !path.starts_with("/ws/")
        && !path.starts_with("/assets/")
        && !request.headers().contains_key(header::UPGRADE)
        && (request.method() == Method::GET || request.method() == Method::HEAD)
        && (path == "/"
            || path == "/safe"
            || request
                .headers()
                .get(header::ACCEPT)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.contains("text/html")))
}

fn access_error(path: &str, status: StatusCode, code: &str, message: &str) -> Response {
    if super::legacy::is_path(path) {
        super::legacy::error(status, message)
    } else {
        error_response(status, code, message)
    }
}

async fn login_page(State(access): State<Access>, headers: HeaderMap) -> Response {
    if access.authenticated(&headers) {
        Redirect::to("/").into_response()
    } else {
        pages::login(None).into_response()
    }
}

#[derive(Deserialize)]
struct LoginRequest {
    token: String,
}

async fn login(State(access): State<Access>, request: Request) -> Response {
    let page = request.uri().path() == "/login";
    if !access.enabled() {
        return login_success(page, None);
    }

    let headers = request.headers();
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next());
    let form = content_type == Some("application/x-www-form-urlencoded");
    // Browser login submissions must be same-origin. JSON clients can log in without an
    // Origin header because browsers require a preflight to send JSON across origins.
    if (form || headers.contains_key(header::ORIGIN)) && !matching_origin(request.uri(), headers) {
        return login_error(
            page,
            StatusCode::FORBIDDEN,
            "forbidden",
            "Origin must match the manager.",
        );
    }
    let secure = secure(request.uri(), headers);
    let client = request_ip(
        request
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .map(|peer| peer.0.ip()),
        headers,
    );
    let submitted = if form {
        Form::<LoginRequest>::from_request(request, &())
            .await
            .map(|Form(value)| value)
            .ok()
    } else {
        Json::<LoginRequest>::from_request(request, &())
            .await
            .map(|Json(value)| value)
            .ok()
    };
    let Some(submitted) = submitted else {
        return login_error(
            page,
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Supply the manager access token.",
        );
    };
    match access.login(client, &submitted.token) {
        LoginOutcome::Accepted(session) => {
            login_success(page, Some(session::cookie(&session, secure)))
        }
        LoginOutcome::Rejected => login_error(
            page,
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "The access token is incorrect.",
        ),
        LoginOutcome::Limited(retry_after) => {
            let mut response = login_error(
                page,
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "Too many attempts. Try again in a minute.",
            );
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, retry_after.into());
            response
        }
    }
}

fn login_success(page: bool, cookie: Option<HeaderValue>) -> Response {
    let mut response = if page {
        Redirect::to("/").into_response()
    } else {
        StatusCode::NO_CONTENT.into_response()
    };
    if let Some(cookie) = cookie {
        response.headers_mut().insert(header::SET_COOKIE, cookie);
    }
    no_store(response)
}

fn login_error(page: bool, status: StatusCode, code: &str, message: &str) -> Response {
    if page {
        (status, pages::login(Some(message))).into_response()
    } else {
        error_response(status, code, message)
    }
}

async fn logout(request: Request) -> Response {
    let cookie = session::cookie("", secure(request.uri(), request.headers()));
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    no_store(response)
}

#[derive(Serialize)]
struct SessionStatus {
    authenticated: bool,
    auth_enabled: bool,
}

async fn session_status(State(access): State<Access>, headers: HeaderMap) -> Response {
    no_store(
        Json(SessionStatus {
            authenticated: access.authenticated(&headers),
            auth_enabled: access.enabled(),
        })
        .into_response(),
    )
}
