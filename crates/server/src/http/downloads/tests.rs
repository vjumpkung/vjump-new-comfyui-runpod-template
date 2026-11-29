use std::{path::PathBuf, sync::Arc};

use application::acquisition::{
    AdapterFailure, Downloader, IdentifiedSource, PortFuture, ResolvedDownload, Resolver,
    TokenReason, Transfer, TransferRequest,
};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use domain::acquisition::{FailureCode, ProviderIdentity, SourceRef};
use infrastructure::{
    categories::CategoryMap, credentials::Credentials, download_queue::QueueConfig,
};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;
use crate::http::settings;

struct TokenResolver;

impl Resolver for TokenResolver {
    fn identify(&self, url: &str) -> Result<IdentifiedSource, AdapterFailure> {
        let source = SourceRef::CivitAi(url.to_owned());
        let identity = ProviderIdentity::new(source.provider(), url);
        Ok(IdentifiedSource { source, identity })
    }

    fn resolve<'a>(
        &'a self,
        _source: &'a IdentifiedSource,
    ) -> PortFuture<'a, Result<ResolvedDownload, AdapterFailure>> {
        Box::pin(async { Err(AdapterFailure::token_required(TokenReason::Missing)) })
    }
}

struct UnusedEngine;

impl Downloader for UnusedEngine {
    fn start(
        &self,
        _: TransferRequest,
    ) -> PortFuture<'_, Result<Arc<dyn Transfer>, AdapterFailure>> {
        Box::pin(async { Err(AdapterFailure::permanent(FailureCode::Engine)) })
    }
}

async fn test_queue(path: PathBuf, redactor: Arc<Redactor>) -> DownloadQueue {
    let categories = Arc::new(CategoryMap::new(&path.join("comfy"), &path.join("models")));
    DownloadQueue::open(
        QueueConfig {
            state_dir: path.join("state"),
            concurrency: 1,
            autoresume: false,
        },
        Arc::new(TokenResolver),
        categories,
        Arc::new(UnusedEngine),
        redactor,
    )
    .await
    .unwrap()
}

async fn request(router: &Router, method: Method, path: &str, json: Value) -> (StatusCode, Value) {
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let content = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (
        status,
        serde_json::from_slice(&content).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn custom_auth_failure_and_legacy_import_have_their_own_wire_shapes() {
    let temp = tempfile::tempdir().unwrap();
    let redactor = Arc::new(Redactor::default());
    let queue = test_queue(temp.path().to_owned(), Arc::clone(&redactor)).await;
    let catalog = Arc::new(Catalog::new(
        "",
        std::time::Duration::ZERO,
        temp.path(),
        Arc::clone(&redactor),
    ));
    let (public, loopback) = routes(queue.clone(), catalog, redactor);
    let (status, body) = request(
        &public,
        Method::POST,
        BASE,
        json!({
            "url": "https://civitai.com/api/download/models/42", "category": "loras",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["code"], "token_required");
    assert_eq!(body["error"]["details"]["provider"], "civitai");
    assert_eq!(body["error"]["details"]["reason"], "missing");
    assert!(body["error"]["details"]["job_id"].is_string());
    for router in [&public, &loopback] {
        let (status, body) = request(router, Method::POST, LEG_IMPORT_PATH, json!([])).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!({"status":"received","message":"Import Models request received."})
        );
    }
    let (status, _) = request(
        &public,
        Method::POST,
        "/internal/v1/downloads/import",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    queue.shutdown().await.unwrap();
}

#[tokio::test]
async fn credential_settings_expose_presence_and_clear_the_value() {
    const PATH: &str = "/api/v1/settings/credentials/civitai";
    let redactor = Arc::new(Redactor::default());
    let credentials = Arc::new(Credentials::new(None, None, Arc::clone(&redactor)));
    let sources = Arc::new(
        infrastructure::model_sources::ModelSources::new(credentials.clone(), redactor.clone())
            .unwrap(),
    );
    let downloader = Arc::new(
        infrastructure::download_engines::ManagedDownloader::start(1, redactor.clone()).unwrap(),
    );
    let router = settings::routes(credentials, sources, downloader, false);
    let canary = "vjm-fixture-canary-token";
    let (status, _) = request(&router, Method::PUT, PATH, json!({"value":canary})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, snapshot) = request(&router, Method::GET, "/api/v1/settings", Value::Null).await;
    assert_eq!(snapshot["credentials"]["civitai"]["state"], "runtime");
    assert!(!snapshot.to_string().contains(canary));
    assert!(!redactor.redact(canary).contains(canary));
    let (status, _) = request(&router, Method::DELETE, PATH, Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, snapshot) = request(&router, Method::GET, "/api/v1/settings", Value::Null).await;
    assert_eq!(snapshot["credentials"]["civitai"]["state"], "unset");
    let (status, result) = request(
        &router,
        Method::POST,
        "/api/v1/settings/credentials/civitai/test",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result, json!({"result":"rejected"}));
}
