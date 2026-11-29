//! Router-level tests: requests go through `tower::ServiceExt::oneshot`, so the whole layer
//! stack runs. Requests are built from `Uri::from_static` so the raw path reaches the router
//! unnormalized.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use application::health::{BuildInfo, GetHealth};
use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Method, Request, StatusCode, Uri, header},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

use super::{AppState, layers::CONTENT_SECURITY_POLICY, loopback_router, public_router};

const INDEX_HTML: &[u8] = b"<!doctype html><title>manager</title>";
const INDEX_HTML_BR: &[u8] = b"index-br-bytes";
const ASSET_JS: &[u8] = b"console.log('asset');";
const ASSET_JS_BR: &[u8] = b"asset-br-bytes";
const ASSET_JS_GZ: &[u8] = b"asset-gz-bytes";
const BOOT_JS: &[u8] = b"/* boot */";
const SECRET: &[u8] = b"outside-the-web-root";

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .unwrap_or_else(|| panic!("missing header {name}: {:?}", self.headers))
            .to_str()
            .unwrap()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!(
                "body is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&self.body)
            )
        })
    }
}

async fn send(router: &Router, request: Request<Body>) -> Reply {
    let response = router.clone().oneshot(request).await.unwrap();
    let (parts, body) = response.into_parts();
    Reply {
        status: parts.status,
        headers: parts.headers,
        body: body.collect().await.unwrap().to_bytes().to_vec(),
    }
}

fn request(method: Method, uri: &'static str, headers: &[(&str, &str)]) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(Uri::from_static(uri));
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    builder.body(Body::empty()).unwrap()
}

async fn get(router: &Router, uri: &'static str) -> Reply {
    send(router, request(Method::GET, uri, &[])).await
}

async fn get_with(router: &Router, uri: &'static str, headers: &[(&str, &str)]) -> Reply {
    send(router, request(Method::GET, uri, headers)).await
}

fn state(pod_id: &str) -> Arc<AppState> {
    let pod_id = pod_id.to_owned();
    let system =
        infrastructure::system::System::new(infrastructure::system::SystemOptions::default());
    Arc::new(AppState::new(
        GetHealth::new(BuildInfo {
            version: "9.9.9".to_owned(),
            commit: "abc1234".to_owned(),
        }),
        move || {
            super::legacy::present(
                system.snapshot(),
                domain::comfy_runtime::RuntimeState::Stopped,
                &pod_id,
            )
        },
    ))
}

/// `web/{index.html(+.br), boot.js, assets/app-abc123.js(+.br,+.gz)}` plus a file outside it.
fn web_fixture() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let web = dir.path().join("web");
    fs::create_dir_all(web.join("assets")).unwrap();
    fs::write(web.join("index.html"), INDEX_HTML).unwrap();
    fs::write(web.join("index.html.br"), INDEX_HTML_BR).unwrap();
    fs::write(web.join("boot.js"), BOOT_JS).unwrap();
    fs::write(web.join("assets/app-abc123.js"), ASSET_JS).unwrap();
    fs::write(web.join("assets/app-abc123.js.br"), ASSET_JS_BR).unwrap();
    fs::write(web.join("assets/app-abc123.js.gz"), ASSET_JS_GZ).unwrap();
    fs::write(dir.path().join("secret.txt"), SECRET).unwrap();
    (dir, web)
}

fn public(web: &Path) -> Router {
    public_router(state("pod-42"), web.to_owned())
}

fn assert_no_cors(reply: &Reply) {
    for name in reply.headers.keys() {
        assert!(
            !name.as_str().starts_with("access-control-"),
            "unexpected CORS header {name}"
        );
    }
}

fn assert_envelope(reply: &Reply, status: StatusCode, code: &str) {
    assert_eq!(reply.status, status);
    assert!(reply.header("content-type").starts_with("application/json"));
    let body = reply.json();
    assert_eq!(body["error"]["code"], code);
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|m| !m.is_empty())
    );
    assert_eq!(body.as_object().unwrap().len(), 1);
}

#[tokio::test]
async fn health_reports_status_version_and_commit() {
    let (_dir, web) = web_fixture();
    let reply = get(&public(&web), "/api/v1/health").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.header("content-type").starts_with("application/json"));
    assert_eq!(
        reply.json(),
        json!({ "status": "ok", "version": "9.9.9", "commit": "abc1234" })
    );
}

#[tokio::test]
async fn leg1_has_six_keys_with_fixed_values_on_both_listeners() {
    let (_dir, web) = web_fixture();
    for router in [public(&web), loopback_router(state("pod-42"))] {
        let reply = get(&router, "/api/checkcuda").await;
        assert_eq!(reply.status, StatusCode::OK);
        let body = reply.json();
        assert_eq!(body.as_object().unwrap().len(), 6);
        assert_eq!(
            body,
            json!({
                "cuda": false,
                "gpu_name": "",
                "pytorch_version": "",
                "runpod_id": "pod-42",
                "status": "NOT_RUNNING",
                "ui": "COMFY",
            })
        );
    }
    let without_pod = public_router(state(""), web);
    assert_eq!(
        get(&without_pod, "/api/checkcuda").await.json()["runpod_id"],
        ""
    );
}

#[tokio::test]
async fn unknown_api_and_internal_paths_get_the_not_found_envelope() {
    let (_dir, web) = web_fixture();
    let router = public(&web);
    for uri in [
        "/api",
        "/api/",
        "/api/v1/nope",
        "/api/nope",
        "/internal",
        "/internal/v1/runtime/status",
        "/ws",
        "/ws/legacy-client",
    ] {
        assert_envelope(&get(&router, uri).await, StatusCode::NOT_FOUND, "not_found");
    }
    let post = send(
        &router,
        request(Method::POST, "/internal/v1/runtime/start", &[]),
    )
    .await;
    assert_envelope(&post, StatusCode::NOT_FOUND, "not_found");
    // A path that only starts with the letters of a prefix is a UI route.
    let lookalike = get(&router, "/apiary").await;
    assert_eq!(lookalike.status, StatusCode::OK);
    assert_eq!(lookalike.body, INDEX_HTML);
}

#[tokio::test]
async fn system_and_links_are_cached_and_only_public() {
    use contracts::v1::{
        LinkKind, ServiceLink, ServiceName, SystemInfo, SystemPlatform, TorchState,
    };
    use infrastructure::{
        system::{System, SystemOptions},
        tunnels::Tunnels,
    };

    let (_dir, web) = web_fixture();
    let system = System::new(SystemOptions {
        comfy_url: Some("https://comfy.example/".to_owned()),
        jupyter_port: 18888,
        ..SystemOptions::default()
    });
    let router = super::public_with_routes(
        state(""),
        web,
        super::system::routes(system, Tunnels::default()),
    );
    let reply = get(&router, "/api/v1/system").await;
    assert_eq!(reply.status, StatusCode::OK);
    let snapshot: SystemInfo = serde_json::from_value(reply.json()).unwrap();
    assert_eq!(snapshot.platform, SystemPlatform::Local);
    assert_eq!(snapshot.torch.state, TorchState::Pending);
    assert!(snapshot.gpus.is_empty());

    let reply = get(&router, "/api/v1/links").await;
    assert_eq!(reply.status, StatusCode::OK);
    let links: Vec<ServiceLink> = serde_json::from_value(reply.json()).unwrap();
    let comfy = links
        .iter()
        .find(|link| link.service == ServiceName::Comfyui)
        .unwrap();
    assert_eq!(comfy.url.as_deref(), Some("https://comfy.example/"));
    assert_eq!(comfy.kind, LinkKind::Absolute);
    let jupyter = links
        .iter()
        .find(|link| link.service == ServiceName::Jupyter)
        .unwrap();
    assert_eq!(jupyter.port, 18888);
    assert_eq!(jupyter.kind, LinkKind::SameHost);

    let loopback = loopback_router(state(""));
    assert_eq!(
        get(&loopback, "/api/v1/system").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(&loopback, "/api/v1/links").await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn every_response_has_nosniff_and_referrer_policy_and_no_cors() {
    let (_dir, web) = web_fixture();
    let router = public(&web);
    let oversized = Request::builder()
        .method(Method::POST)
        .uri(Uri::from_static("/api/v1/health"))
        .header(header::CONTENT_LENGTH, "2097152")
        .body(Body::empty())
        .unwrap();
    let mut replies = vec![send(&router, oversized).await];
    for uri in [
        "/api/v1/health",
        "/api/checkcuda",
        "/api/nope",
        "/",
        "/some/spa/path",
        "/../etc/passwd",
        "/assets/nope.js",
        "/assets/app-abc123.js",
        "/boot.js",
    ] {
        replies.push(get(&router, uri).await);
    }
    let cors_probe = send(
        &router,
        request(
            Method::OPTIONS,
            "/api/v1/health",
            &[
                ("origin", "https://evil.example"),
                ("access-control-request-method", "POST"),
            ],
        ),
    )
    .await;
    replies.push(cors_probe);
    replies.push(
        get_with(
            &router,
            "/api/v1/health",
            &[("origin", "https://evil.example")],
        )
        .await,
    );
    let statuses: Vec<u16> = replies.iter().map(|r| r.status.as_u16()).collect();
    assert!(statuses.contains(&413) && statuses.contains(&404) && statuses.contains(&200));
    for reply in &replies {
        assert_eq!(reply.header("x-content-type-options"), "nosniff");
        assert_eq!(reply.header("referrer-policy"), "same-origin");
        assert_no_cors(reply);
    }
    let loopback = loopback_router(state(""));
    for uri in ["/api/checkcuda", "/", "/api/v1/health"] {
        let reply = get(&loopback, uri).await;
        assert_eq!(reply.header("x-content-type-options"), "nosniff");
        assert_eq!(reply.header("referrer-policy"), "same-origin");
        assert_no_cors(&reply);
    }
}

#[tokio::test]
async fn csp_is_set_on_html_responses_only() {
    let (_dir, web) = web_fixture();
    let router = public(&web);
    assert_eq!(
        CONTENT_SECURITY_POLICY,
        "default-src 'self'; script-src 'self'; connect-src 'self'; img-src 'self' data: blob:; \
         font-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'self'"
    );
    for uri in ["/", "/index.html", "/some/spa/path"] {
        let reply = get(&router, uri).await;
        assert!(
            reply.header("content-type").starts_with("text/html"),
            "{uri}"
        );
        assert_eq!(
            reply.header("content-security-policy"),
            CONTENT_SECURITY_POLICY
        );
    }
    let compressed_html = get_with(&router, "/", &[("accept-encoding", "br")]).await;
    assert!(
        compressed_html
            .header("content-type")
            .starts_with("text/html")
    );
    assert_eq!(
        compressed_html.header("content-security-policy"),
        CONTENT_SECURITY_POLICY
    );
    for uri in [
        "/api/v1/health",
        "/api/checkcuda",
        "/api/nope",
        "/boot.js",
        "/assets/app-abc123.js",
        "/assets/nope.js",
        "/../etc/passwd",
    ] {
        let reply = get(&router, uri).await;
        assert!(
            reply.headers.get("content-security-policy").is_none(),
            "{uri} must not carry a CSP"
        );
    }
}

#[tokio::test]
async fn root_and_spa_paths_serve_index_html_with_no_cache() {
    let (_dir, web) = web_fixture();
    let router = public(&web);
    for uri in ["/", "/index.html", "/some/spa/path", "/downloads/"] {
        let reply = get(&router, uri).await;
        assert_eq!(reply.status, StatusCode::OK, "{uri}");
        assert_eq!(reply.body, INDEX_HTML, "{uri}");
        assert_eq!(reply.header("cache-control"), "no-cache", "{uri}");
    }
    let head = send(&router, request(Method::HEAD, "/some/spa/path", &[])).await;
    assert_eq!(head.status, StatusCode::OK);
    assert!(head.body.is_empty());
}

#[tokio::test]
async fn index_html_uses_the_precompressed_variant_when_accepted() {
    let (_dir, web) = web_fixture();
    let reply = get_with(
        &public(&web),
        "/some/spa/path",
        &[("accept-encoding", "gzip, br")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.header("content-encoding"), "br");
    assert_eq!(reply.body, INDEX_HTML_BR);
    assert_eq!(reply.header("cache-control"), "no-cache");
}

#[tokio::test]
async fn hashed_assets_are_immutable_and_precompressed() {
    let (_dir, web) = web_fixture();
    let router = public(&web);

    let br = get_with(
        &router,
        "/assets/app-abc123.js",
        &[("accept-encoding", "br")],
    )
    .await;
    assert_eq!(br.status, StatusCode::OK);
    assert_eq!(br.header("content-encoding"), "br");
    assert!(br.header("content-type").starts_with("text/javascript"));
    assert!(br.headers.contains_key("vary"));
    assert_eq!(
        br.header("cache-control"),
        "public, max-age=31536000, immutable"
    );
    assert_eq!(br.body, ASSET_JS_BR);

    let gzip = get_with(
        &router,
        "/assets/app-abc123.js",
        &[("accept-encoding", "gzip")],
    )
    .await;
    assert_eq!(gzip.header("content-encoding"), "gzip");
    assert_eq!(gzip.body, ASSET_JS_GZ);

    let plain = get(&router, "/assets/app-abc123.js").await;
    assert_eq!(plain.status, StatusCode::OK);
    assert!(plain.headers.get("content-encoding").is_none());
    assert!(plain.headers.contains_key("vary"));
    assert_eq!(plain.body, ASSET_JS);
    assert_eq!(
        plain.header("cache-control"),
        "public, max-age=31536000, immutable"
    );
}

#[tokio::test]
async fn a_missing_asset_is_404_not_index_html_and_never_immutable() {
    let (_dir, web) = web_fixture();
    let router = public(&web);
    for uri in [
        "/assets/nope.js",
        "/assets/",
        "/assets",
        "/assets/sub/nope.css",
    ] {
        let reply = get(&router, uri).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{uri}");
        assert_ne!(reply.body, INDEX_HTML, "{uri}");
        assert_eq!(reply.header("cache-control"), "no-cache", "{uri}");
    }
}

#[tokio::test]
async fn non_hashed_files_are_no_cache() {
    let (_dir, web) = web_fixture();
    let reply = get(&public(&web), "/boot.js").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body, BOOT_JS);
    assert_eq!(reply.header("cache-control"), "no-cache");
}

#[tokio::test]
async fn traversal_vectors_are_404() {
    let (_dir, web) = web_fixture();
    let router = public(&web);
    for uri in [
        "/../secret.txt",
        "/../etc/passwd",
        "/%2e%2e/secret.txt",
        "/%2E%2E%2Fsecret.txt",
        "/%2e%2e%2fsecret.txt",
        "/a/..%5c..%5csecret.txt",
        "/a\\b",
        "/..\\secret.txt",
        "//etc/passwd",
        "//secret.txt",
        "/a%00b",
        "/%00",
        "/assets/../../secret.txt",
        "/assets/%2e%2e/%2e%2e/secret.txt",
    ] {
        let reply = get(&router, uri).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{uri}");
        assert_ne!(reply.body, SECRET, "{uri}");
        assert_ne!(reply.body, INDEX_HTML, "{uri}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn symlinks_pointing_outside_the_web_root_are_not_served() {
    use std::os::unix::fs::symlink;

    let (dir, web) = web_fixture();
    symlink(dir.path().join("secret.txt"), web.join("leak.txt")).unwrap();
    symlink(dir.path().join("secret.txt"), web.join("assets/leak.js")).unwrap();
    symlink(dir.path().join("missing.txt"), web.join("dangling")).unwrap();
    symlink(dir.path(), web.join("up")).unwrap();
    let router = public(&web);
    for uri in [
        "/assets/leak.js",
        "/leak.txt",
        "/dangling",
        "/up/secret.txt",
        "/up/missing",
        "/up/secret.txt/extra",
    ] {
        let reply = get(&router, uri).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{uri}");
        assert!(reply.body.is_empty(), "{uri}");
    }
    symlink(dir.path().join("secret.txt"), web.join("boot.js.gz")).unwrap();
    fs::remove_file(web.join("index.html.br")).unwrap();
    symlink(dir.path().join("secret.txt"), web.join("index.html.br")).unwrap();
    for (uri, encoding) in [("/boot.js", "gzip"), ("/", "br"), ("/some/spa/path", "br")] {
        for method in [Method::GET, Method::HEAD] {
            let reply = send(
                &router,
                request(method, uri, &[("accept-encoding", encoding)]),
            )
            .await;
            assert_eq!(reply.status, StatusCode::NOT_FOUND, "{uri}");
            assert!(reply.body.is_empty(), "{uri}");
            assert!(
                !reply.headers.contains_key(header::CONTENT_ENCODING),
                "{uri}"
            );
        }
    }
}

#[tokio::test]
async fn a_missing_web_dist_answers_404_without_panicking() {
    let dir = tempfile::tempdir().unwrap();
    let router = public_router(state(""), dir.path().join("no-such-dist"));
    for uri in [
        "/",
        "/index.html",
        "/some/spa/path",
        "/assets/app.js",
        "/boot.js",
    ] {
        assert_eq!(
            get(&router, uri).await.status,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
    assert_eq!(get(&router, "/api/v1/health").await.status, StatusCode::OK);
}

#[tokio::test]
async fn bodies_above_one_mebibyte_get_the_413_envelope() {
    let (_dir, web) = web_fixture();
    let router = public(&web);
    let post = |length: &str| {
        Request::builder()
            .method(Method::POST)
            .uri(Uri::from_static("/api/v1/health"))
            .header(header::CONTENT_LENGTH, length.to_owned())
            .body(Body::empty())
            .unwrap()
    };
    let too_large = send(&router, post("2097152")).await;
    assert_envelope(
        &too_large,
        StatusCode::PAYLOAD_TOO_LARGE,
        "payload_too_large",
    );
    assert_eq!(too_large.header("x-content-type-options"), "nosniff");

    let just_over = send(&router, post("1048577")).await;
    assert_eq!(just_over.status, StatusCode::PAYLOAD_TOO_LARGE);

    // Exactly 1 MiB passes the guard (and then meets a route that only allows GET).
    let at_limit = send(&router, post("1048576")).await;
    assert_eq!(at_limit.status, StatusCode::METHOD_NOT_ALLOWED);

    let loopback = send(&loopback_router(state("")), post("2097152")).await;
    assert_eq!(loopback.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn the_limit_covers_streamed_api_bodies_and_preserves_legacy_errors() {
    let (_dir, web) = web_fixture();
    let router = public(&web);
    let stream = |uri, size| {
        Request::post(uri)
            .body(Body::from_stream(
                Body::from(vec![0; size]).into_data_stream(),
            ))
            .unwrap()
    };

    let reply = send(&router, stream("/api/v1/health", 1024 * 1024 + 1)).await;
    assert_envelope(&reply, StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large");

    let reply = send(&router, stream("/api/v1/health", 1024 * 1024)).await;
    assert_envelope(&reply, StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed");
    assert!(reply.header("allow").contains("GET"));

    for router in [router, loopback_router(state(""))] {
        let reply = send(&router, stream("/api/checkcuda", 1024 * 1024 + 1)).await;
        assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(
            reply.json(),
            json!({ "detail": "Request body is larger than 1 MiB." })
        );

        let reply = send(&router, request(Method::POST, "/api/checkcuda", &[])).await;
        assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(reply.json(), json!({ "detail": "Method Not Allowed" }));
        assert!(reply.header("allow").contains("GET"));

        for uri in ["/api/install_custom_node", "/api/install_custom_node/job"] {
            let reply = send(&router, stream(uri, 1024 * 1024 + 1)).await;
            assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
            let body = reply.json();
            assert_eq!(
                body,
                json!({ "detail": "Request body is larger than 1 MiB." })
            );
            assert!(body.get("error").is_none());
        }
    }
}

#[tokio::test]
async fn the_loopback_router_never_serves_static_files() {
    let (_dir, _web) = web_fixture();
    let router = loopback_router(state(""));
    for uri in [
        "/",
        "/index.html",
        "/boot.js",
        "/assets/app-abc123.js",
        "/api/v1/health",
    ] {
        assert_envelope(&get(&router, uri).await, StatusCode::NOT_FOUND, "not_found");
    }
    let post = send(
        &router,
        request(Method::POST, "/internal/v1/runtime/start", &[]),
    )
    .await;
    assert_envelope(&post, StatusCode::NOT_FOUND, "not_found");
}
