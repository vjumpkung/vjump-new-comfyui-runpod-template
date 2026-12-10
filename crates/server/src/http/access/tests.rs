use std::{net::SocketAddr, sync::Arc};

use application::health::{BuildInfo, GetHealth};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{ConnectInfo, Request},
    http::{HeaderMap, StatusCode, header},
    response::Response,
    routing::post,
};
use infrastructure::system::{System, SystemOptions};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

use super::*;
use crate::http::{AppState, legacy, loopback_router, public_with_access};

const CANARY: &str = "canary-token-0123456789abcdef";

fn state() -> Arc<AppState> {
    let system = System::new(SystemOptions::default());
    Arc::new(AppState::new(
        GetHealth::new(BuildInfo {
            version: "0.1.0".to_owned(),
            commit: "abc1234".to_owned(),
        }),
        move || {
            legacy::present(
                system.snapshot(),
                domain::comfy_runtime::RuntimeState::Stopped,
                "",
            )
        },
    ))
}

/// Stands in for the MCP service: it reports whether the bearer header reached it.
async fn mcp_probe(headers: HeaderMap) -> &'static str {
    if headers.contains_key(header::AUTHORIZATION) {
        "leaked"
    } else {
        "clean"
    }
}

fn public_with(web: &TempDir, access: Access) -> Router {
    let routes = auth_routes(access.clone())
        .route("/api/v1/action", post(|| async { StatusCode::NO_CONTENT }))
        .route("/mcp", post(mcp_probe));
    public_with_access(state(), web.path().to_path_buf(), routes, access)
}

fn public(web: &TempDir) -> Router {
    public_with(web, Access::new(Some(CANARY)))
}

async fn send(
    router: &Router,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: String,
) -> Response {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, "manager.test:8000")
        .extension(ConnectInfo(
            "192.0.2.15:19700".parse::<SocketAddr>().unwrap(),
        ));
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    router
        .clone()
        .oneshot(builder.body(Body::from(body)).unwrap())
        .await
        .unwrap()
}

async fn get(router: &Router, path: &str) -> Response {
    send(router, "GET", path, &[], String::new()).await
}

async fn login_json(router: &Router, token: &str, extra: &[(&str, &str)]) -> Response {
    let headers = [&[("content-type", "application/json")][..], extra].concat();
    send(
        router,
        "POST",
        "/api/v1/auth/login",
        &headers,
        json!({ "token": token }).to_string(),
    )
    .await
}

async fn body(response: Response) -> String {
    String::from_utf8(
        to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap()
}

#[tokio::test]
async fn auth_protects_public_html_assets_api_and_ws_while_loopback_legacy_stays_open() {
    let web = TempDir::new().unwrap();
    std::fs::write(web.path().join("index.html"), "<html>private app</html>").unwrap();
    std::fs::create_dir(web.path().join("assets")).unwrap();
    std::fs::write(
        web.path().join("assets/login-font-latin-400.woff2"),
        b"font",
    )
    .unwrap();
    let public = public(&web);

    let response = get(&public, "/").await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(response.headers()[header::LOCATION], "/login");
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    for path in [
        "/assets/app.js",
        "/assets/app.css",
        "/boot.js",
        "/api/v1/system",
        "/api/v1/ws",
    ] {
        assert_eq!(
            get(&public, path).await.status(),
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
    }
    let login = body(get(&public, "/login").await).await;
    assert!(login.contains(r#"type="password""#));
    assert!(login.contains(r#"autocomplete="current-password""#));
    assert!(!login.contains("<script"));
    assert_eq!(get(&public, "/access.css").await.status(), StatusCode::OK);
    assert_eq!(
        get(&public, "/assets/login-font-latin-400.woff2")
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        get(&public, "/assets/login-font-latin-700.woff2")
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(&public, "/api/v1/health").await.status(),
        StatusCode::OK
    );
    let public_legacy = get(&public, legacy::CHECK_CUDA_PATH).await;
    assert_eq!(public_legacy.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        serde_json::from_str::<Value>(&body(public_legacy).await).unwrap(),
        json!({"detail": "Sign in first."})
    );
    let legacy = get(&loopback_router(state()), legacy::CHECK_CUDA_PATH).await;
    assert_eq!(legacy.status(), StatusCode::OK);
}

#[tokio::test]
async fn session_cookie_and_origin_are_required_for_public_mutations() {
    let web = TempDir::new().unwrap();
    let router = public(&web);
    let response = login_json(&router, CANARY, &[("x-forwarded-proto", "https")]).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let set_cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(set_cookie.starts_with("vjm_session="));
    assert!(!set_cookie.contains(CANARY));
    for attr in [
        "Path=/",
        "HttpOnly",
        "SameSite=Lax",
        "Max-Age=2592000",
        "Secure",
    ] {
        assert!(set_cookie.contains(attr), "{attr}");
    }
    let cookie = set_cookie.split(';').next().unwrap();
    let response = send(
        &router,
        "GET",
        "/api/v1/auth/session",
        &[("cookie", cookie)],
        String::new(),
    )
    .await;
    assert_eq!(
        serde_json::from_str::<Value>(&body(response).await).unwrap(),
        json!({"authenticated": true, "auth_enabled": true})
    );
    for origin in [
        None,
        Some("https://elsewhere.test:8000"),
        Some("http://manager.test:8000"),
        Some("https://manager.test:8001"),
        Some("https://manager.test:8000/"),
        Some("https://elsewhere.test@manager.test:8000"),
    ] {
        let mut headers = vec![("cookie", cookie), ("x-forwarded-proto", "https")];
        if let Some(origin) = origin {
            headers.push(("origin", origin));
        }
        assert_eq!(
            send(&router, "POST", "/api/v1/action", &headers, String::new())
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    let headers = [
        ("cookie", cookie),
        ("origin", "https://Manager.test:8000"),
        ("x-forwarded-proto", "https"),
    ];
    assert_eq!(
        send(&router, "POST", "/api/v1/action", &headers, String::new())
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    let ws_headers = [
        ("cookie", cookie),
        ("origin", "https://elsewhere.test:8000"),
        ("x-forwarded-proto", "https"),
        ("upgrade", "websocket"),
    ];
    assert_eq!(
        send(&router, "GET", "/api/v1/ws", &ws_headers, String::new())
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let logout = send(
        &router,
        "POST",
        "/api/v1/auth/logout",
        &headers,
        String::new(),
    )
    .await;
    assert_eq!(logout.status(), StatusCode::NO_CONTENT);
    let expired = logout.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(expired.starts_with("vjm_session=;"));
    assert!(expired.contains("Max-Age=0"));
}

#[tokio::test]
async fn native_login_redirects_and_limits_failed_logins_by_observed_peer() {
    let web = TempDir::new().unwrap();
    let router = public(&web);
    let response = send(
        &router,
        "POST",
        "/login",
        &[
            ("content-type", "application/x-www-form-urlencoded"),
            ("origin", "http://manager.test:8000"),
        ],
        format!("token={CANARY}"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(response.headers()[header::LOCATION], "/");
    assert!(
        !response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Secure")
    );
    for _ in 0..10 {
        assert_eq!(
            login_json(&router, "wrong-canary-token", &[])
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let response = login_json(&router, CANARY, &[("x-forwarded-for", "192.0.2.4")]).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(response.headers().contains_key(header::RETRY_AFTER));
}

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

#[tokio::test]
async fn a_bearer_token_replaces_the_cookie_and_origin_on_mcp_and_is_dropped_before_the_service() {
    let web = TempDir::new().unwrap();
    let router = public(&web);
    let authorization = bearer(CANARY);
    let response = send(
        &router,
        "POST",
        "/mcp",
        &[("authorization", &authorization)],
        String::new(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(body(response).await, "clean");
    // The scheme is case-insensitive, and a matching browser Origin is fine.
    let lower = format!("bearer {CANARY}");
    let response = send(
        &router,
        "POST",
        "/mcp",
        &[
            ("authorization", &lower),
            ("origin", "http://manager.test:8000"),
        ],
        String::new(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body(response).await, "clean");
}

#[tokio::test]
async fn a_bearer_with_a_cross_site_origin_is_forbidden() {
    let web = TempDir::new().unwrap();
    let router = public(&web);
    let authorization = bearer(CANARY);
    for origin in [
        "https://elsewhere.test:8000",
        "null",
        "http://manager.test:8001",
    ] {
        let response = send(
            &router,
            "POST",
            "/mcp",
            &[("authorization", &authorization), ("origin", origin)],
            String::new(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{origin}");
    }
}

#[tokio::test]
async fn a_wrong_or_missing_bearer_on_mcp_is_unauthorized() {
    let web = TempDir::new().unwrap();
    let router = public(&web);
    let wrong = bearer("wrong-canary-token");
    let response = send(
        &router,
        "POST",
        "/mcp",
        &[("authorization", &wrong)],
        String::new(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let text = body(response).await;
    assert!(!text.contains(CANARY) && !text.contains("wrong-canary-token"));
    for headers in [
        &[][..],
        &[("authorization", "Basic Y2FuYXJ5OnRva2Vu")],
        &[("authorization", "Bearer")],
    ] {
        assert_eq!(
            send(&router, "POST", "/mcp", headers, String::new())
                .await
                .status(),
            StatusCode::UNAUTHORIZED,
            "{headers:?}"
        );
    }
}

#[tokio::test]
async fn bearer_failures_share_the_login_rate_limit() {
    let web = TempDir::new().unwrap();
    let router = public(&web);
    let wrong = bearer("wrong-canary-token");
    for _ in 0..10 {
        assert_eq!(
            send(
                &router,
                "POST",
                "/mcp",
                &[("authorization", &wrong)],
                String::new()
            )
            .await
            .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let right = bearer(CANARY);
    let response = send(
        &router,
        "POST",
        "/mcp",
        &[("authorization", &right)],
        String::new(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(response.headers().contains_key(header::RETRY_AFTER));
    // Wrong logins and wrong bearers draw on one budget.
    let response = login_json(&router, CANARY, &[]).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn a_bearer_is_not_accepted_outside_mcp() {
    let web = TempDir::new().unwrap();
    let router = public(&web);
    let authorization = bearer(CANARY);
    let headers = [("authorization", authorization.as_str())];
    for (method, path) in [
        ("GET", "/api/v1/system"),
        ("POST", "/api/v1/action"),
        ("GET", "/mcp/"),
        ("GET", "/"),
    ] {
        let response = send(&router, method, path, &headers, String::new()).await;
        assert_ne!(response.status(), StatusCode::OK, "{method} {path}");
        assert_ne!(response.status(), StatusCode::NO_CONTENT, "{method} {path}");
    }
    assert_eq!(
        send(&router, "GET", "/api/v1/system", &headers, String::new())
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(&router, "POST", "/api/v1/action", &headers, String::new())
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn mcp_without_a_bearer_keeps_the_cookie_and_origin_rules() {
    let web = TempDir::new().unwrap();
    let router = public(&web);
    assert_eq!(
        send(&router, "POST", "/mcp", &[], String::new())
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let login = login_json(&router, CANARY, &[]).await;
    let set_cookie = login.headers()[header::SET_COOKIE].to_str().unwrap();
    let cookie = set_cookie.split(';').next().unwrap();
    assert_eq!(
        send(
            &router,
            "POST",
            "/mcp",
            &[("cookie", cookie)],
            String::new()
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    let response = send(
        &router,
        "POST",
        "/mcp",
        &[("cookie", cookie), ("origin", "http://manager.test:8000")],
        String::new(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn mcp_is_open_when_no_token_is_configured() {
    let web = TempDir::new().unwrap();
    let router = public_with(&web, Access::new(None));
    let response = send(&router, "POST", "/mcp", &[], String::new()).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body(response).await, "clean");
}
