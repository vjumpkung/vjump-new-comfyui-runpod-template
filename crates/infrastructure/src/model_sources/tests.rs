use std::sync::{Arc, Mutex};

use application::acquisition::TokenReason;
use domain::acquisition::FailureCode;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    task::JoinHandle,
};

use super::*;

const CANARY: &str = "CANARY_PROVIDER_TOKEN";
const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

struct Fixture {
    origin: Url,
    task: JoinHandle<()>,
}

impl Fixture {
    async fn start(handler: impl Fn(&str) -> String + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let origin = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut reader = BufReader::new(stream);
                let mut request = String::new();
                loop {
                    let length = request.len();
                    if reader.read_line(&mut request).await.unwrap() == 0
                        || &request[length..] == "\r\n"
                    {
                        break;
                    }
                }
                let reply = handler(&request);
                reader
                    .into_inner()
                    .write_all(reply.as_bytes())
                    .await
                    .unwrap();
            }
        });
        Self { origin, task }
    }

    fn route(&self, model_sources: &mut ModelSources, host: &str) {
        model_sources
            .fixture_origins
            .insert(host.into(), self.origin.clone());
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn response(status: &str, headers: &str, body: &str) -> String {
    let length = if headers.to_ascii_lowercase().contains("content-length:") {
        String::new()
    } else {
        format!("Content-Length: {}\r\n", body.len())
    };
    format!("HTTP/1.1 {status}\r\nConnection: close\r\n{length}{headers}\r\n{body}")
}

fn sources(civitai: bool, hf: bool) -> ModelSources {
    let redactor = Arc::new(Redactor::default());
    let credentials = Arc::new(Credentials::new(
        civitai.then(|| CANARY.into()),
        hf.then(|| CANARY.into()),
        redactor.clone(),
    ));
    ModelSources::new(credentials, redactor).unwrap()
}

async fn resolve(fixture: &ModelSources, url: &str) -> Result<ResolvedDownload, AdapterFailure> {
    let source = fixture.identify(url)?;
    fixture.resolve(&source).await
}

#[test]
fn canonical_identity_uses_provider_fields_and_public_urls_drop_private_parameters() {
    let hf = SourceUrl::parse(
        "http://hf.co/datasets/org/models/blob/refs%2Fpr%2F5/folder/a%20b.bin?token=canary#frag",
    )
    .unwrap();
    let alias = SourceUrl::parse(
        "https://huggingface.co/datasets/org/models/resolve/refs%2Fpr%2F5/folder/a%20b.bin",
    )
    .unwrap();
    assert!(hf.identity() == alias.identity());
    assert_eq!(
        hf.public_url(),
        "https://huggingface.co/datasets/org/models/resolve/refs%2Fpr%2F5/folder/a%20b.bin"
    );
    assert_eq!(hf.persistent_url(), Some(hf.public_url()));
    let drive =
        SourceUrl::parse("https://docs.google.com/uc?id=drive_1&resourcekey=drive_secret").unwrap();
    let share = SourceUrl::parse("https://drive.google.com/file/d/drive_1/view").unwrap();
    assert!(drive.identity() == share.identity());
    assert_eq!(drive.public_url(), share.public_url());
    assert_eq!(drive.persistent_url(), None);
    let direct = SourceUrl::parse("http://civitai.com.fixture.test/a.bin?opaque=secret").unwrap();
    assert_eq!(direct.provider(), Provider::Direct);
    assert_eq!(direct.public_url(), "http://civitai.com.fixture.test/a.bin");
    assert_eq!(direct.persistent_url(), None);
    assert!(!format!("{direct:?}").contains("secret"));
    assert_eq!(
        SourceUrl::parse("https://docs.google.com/document/d/id/edit")
            .unwrap()
            .provider(),
        Provider::Direct
    );
}

#[test]
fn rejects_userinfo_traversal_and_cli_option_paths() {
    for url in [
        "file:///a.bin",
        "https://@example.test/a.bin",
        "https://x:y@example.test/a.bin",
        "https://example.test/a\nbin",
        "https://hf.co/org/repo/resolve/main/../a.bin",
        "https://hf.co/org/repo/resolve/main/%2e%2e/a.bin",
        "https://hf.co/org/repo/resolve/main/..%2Fa.bin",
        "https://hf.co/org/repo/resolve/main/a%5Cb.bin",
        "https://hf.co/org/repo/resolve/main/--local-dir=other",
        "https://hf.co/org/repo/resolve/main/con.bin",
    ] {
        assert!(SourceUrl::parse(url).is_err(), "{url}");
    }
    assert_eq!(
        SourceUrl::parse(&format!("https://example.test/{}", "a".repeat(2048))).unwrap_err(),
        ResolveError::InvalidUrl
    );
}

#[tokio::test]
async fn civitai_selects_concrete_files_and_refreshes_signed_urls_without_probing_them() {
    let counter = Arc::new(Mutex::new(0));
    let captured = counter.clone();
    let origin = Fixture::start(move |request| {
        assert!(request.contains(&format!("authorization: Bearer {CANARY}")));
        let line = request.lines().next().unwrap();
        match line {
            "GET /api/v1/models/23 HTTP/1.1" => response("200 OK", "", r#"{"modelVersions":[{"id":400}]}"#),
            "GET /api/v1/model-versions/400 HTTP/1.1" => response("200 OK", "", &format!(r#"{{"files":[
                {{"id":4,"name":"primary.bin","type":"Model","primary":true,"sizeKB":0.125,"hashes":{{"SHA256":"{SHA}"}}}},
                {{"id":7,"name":"alternate.safetensors","type":"Model","metadata":{{"format":"SafeTensor","fp":"fp16","size":"pruned"}},"sizeKB":0.25,"hashes":{{"SHA256":"{SHA}"}}}}
            ]}}"#)),
            "GET /api/download/models/400?fileId=4 HTTP/1.1" | "GET /api/download/models/400?fileId=7 HTTP/1.1" => {
                let mut count = captured.lock().unwrap();
                *count += 1;
                response("307 Temporary Redirect", &format!("Location: https://cdn.fixture.test/model?private=signed-{count}\r\n"), "")
            }
            _ => panic!("unexpected fixture route"),
        }
    }).await;
    let cdn = Fixture::start(|_| panic!("provider resolution contacted the CDN")).await;
    let mut model_sources = sources(true, false);
    origin.route(&mut model_sources, "civitai.red");
    cdn.route(&mut model_sources, "cdn.fixture.test");
    let primary = resolve(&model_sources, "https://civitai.red/models/23/the-model")
        .await
        .unwrap();
    assert_eq!(primary.file_name.as_str(), "primary.bin");

    let filter = "https://civitai.red/models/23/the-model?modelVersionId=400&format=safetensor&fp=FP16&size=pruned&type=model";
    let explicit =
        "https://civitai.red/api/download/models/400?fileId=7&type=ignored&token=ignore-me";
    let picked = resolve(&model_sources, filter).await.unwrap();
    let refreshed = resolve(&model_sources, explicit).await.unwrap();
    assert!(picked.identity == refreshed.identity && picked.identity != primary.identity);
    assert_eq!(picked.expected_hash.unwrap().as_str(), SHA);
    assert_eq!(picked.expected_size, Some(256));
    assert_eq!(picked.file_name.as_str(), "alternate.safetensors");
    for (result, signature) in [(picked.source, "signed-2"), (refreshed.source, "signed-3")] {
        let TransferSource::Aria2 {
            url,
            hf_bearer: None,
            signed: true,
        } = result
        else {
            panic!("signed transfer expected")
        };
        assert!(url.ends_with(signature));
        assert!(!url.contains(CANARY));
        assert_eq!(model_sources.redactor.redact(&url), "[REDACTED]");
    }
    assert_eq!(*counter.lock().unwrap(), 3);
}

#[tokio::test]
async fn civitai_maps_access_failures_and_rejects_token_in_signed_location() {
    let api = Fixture::start(|request| {
        let line = request.lines().next().unwrap();
        match line {
            "GET /api/v1/model-versions/1 HTTP/1.1" => response("403 Forbidden", "", "private provider body"),
            "GET /api/v1/model-versions/2 HTTP/1.1" => response("200 OK", "", r#"{"files":[],"earlyAccessEndsAt":"2999-01-01T00:00:00Z"}"#),
            "GET /api/v1/model-versions/3 HTTP/1.1" => response("200 OK", "", &format!(r#"{{"files":[{{"id":9,"name":"primary.bin","sizeBytes":32,"hashes":{{"SHA256":"{SHA}"}}}}]}}"#)),
            "GET /api/download/models/3?fileId=9 HTTP/1.1" => response("307 Temporary Redirect", "Location: https://cdn.fixture.test/%43ANARY_PROVIDER_TOKEN/weights.bin\r\n", ""),
            _ => panic!("unexpected fixture route"),
        }
    }).await;
    let first = "https://civitai.com/api/download/models/1";
    let error = resolve(&sources(false, false), first).await.err().unwrap();
    assert_eq!(error.token_reason, Some(TokenReason::Missing));
    let mut model_sources = sources(true, false);
    api.route(&mut model_sources, "civitai.com");
    assert_eq!(
        resolve(&model_sources, first)
            .await
            .err()
            .unwrap()
            .token_reason,
        Some(TokenReason::Rejected)
    );
    let restricted = resolve(&model_sources, "https://civitai.com/api/download/models/2")
        .await
        .err()
        .unwrap();
    assert_eq!(restricted.failure.code, FailureCode::Forbidden);
    let injected = resolve(&model_sources, "https://civitai.com/api/download/models/3")
        .await
        .err()
        .unwrap();
    assert_eq!(injected.failure.code, FailureCode::Unsupported);
    assert!(!format!("{injected:?}").contains(CANARY));
}

#[tokio::test]
async fn hugging_face_head_strips_auth_on_origin_change_and_stops_before_cdn() {
    let hub = Fixture::start(|request| {
        assert!(request.starts_with(
            "HEAD /datasets/org/repo/resolve/refs%2Fpr%2F5/diffusion_pytorch_model.bin "
        ));
        assert!(request.contains(&format!("authorization: Bearer {CANARY}")));
        response(
            "307 Temporary Redirect",
            "Location: https://hf.co/metadata\r\n",
            "",
        )
    })
    .await;
    let alias = Fixture::start(|request| {
        assert!(request.starts_with("HEAD /metadata "));
        assert!(!request.contains("authorization:"));
        response("302 Found", &format!("Location: https://cdn.fixture.test/weights?private=not-public\r\nX-Linked-Etag: \"{SHA}\"\r\nX-Linked-Size: 300\r\nContent-Length: 87\r\n"), "")
    }).await;
    let cdn = Fixture::start(|_| panic!("HEAD followed a CDN redirect")).await;
    let mut model_sources = sources(false, true);
    hub.route(&mut model_sources, "huggingface.co");
    alias.route(&mut model_sources, "hf.co");
    cdn.route(&mut model_sources, "cdn.fixture.test");
    let result = resolve(
        &model_sources,
        "https://hf.co/datasets/org/repo/blob/refs%2Fpr%2F5/diffusion_pytorch_model.bin",
    )
    .await
    .unwrap();
    assert_eq!(result.expected_hash.unwrap().as_str(), SHA);
    assert_eq!(result.expected_size, Some(300));
    let name = result.file_name.as_str();
    assert!(name.starts_with("diffusion_pytorch_model-") && name.ends_with(".bin"));
    assert_eq!(name.len(), "diffusion_pytorch_model-12345678.bin".len());
    let TransferSource::HuggingFace {
        repo,
        revision,
        path,
        repo_type,
        url,
        token,
    } = result.source
    else {
        panic!("HF transfer expected")
    };
    assert_eq!(repo, "org/repo");
    assert_eq!(revision, "refs/pr/5");
    assert_eq!(path, "diffusion_pytorch_model.bin");
    assert_eq!(repo_type.as_deref(), Some("dataset"));
    assert!(url.starts_with("https://huggingface.co/datasets/org/repo/resolve/"));
    assert!(!url.contains("not-public"));
    assert_eq!(token.as_deref(), Some(CANARY));
}

#[tokio::test]
async fn hugging_face_sends_files_over_the_hf_http_limit_to_aria2() {
    let hub = Fixture::start(|request| {
        assert!(request.contains(&format!("authorization: Bearer {CANARY}")));
        let size = match request.lines().next().unwrap() {
            "HEAD /org/repo/resolve/main/big.safetensors HTTP/1.1" => 50_000_000_001_u64,
            "HEAD /org/repo/resolve/main/edge.safetensors HTTP/1.1" => 50_000_000_000,
            _ => panic!("unexpected fixture route"),
        };
        response("302 Found", &format!("Location: https://cdn.fixture.test/w?private=not-public\r\nX-Linked-Etag: \"{SHA}\"\r\nX-Linked-Size: {size}\r\n"), "")
    })
    .await;
    let cdn = Fixture::start(|_| panic!("HEAD followed a CDN redirect")).await;
    let mut model_sources = sources(false, true);
    hub.route(&mut model_sources, "huggingface.co");
    cdn.route(&mut model_sources, "cdn.fixture.test");
    let big = resolve(
        &model_sources,
        "https://huggingface.co/org/repo/resolve/main/big.safetensors",
    )
    .await
    .unwrap();
    assert_eq!(big.expected_size, Some(50_000_000_001));
    let TransferSource::Aria2 {
        url,
        hf_bearer,
        signed: false,
    } = big.source
    else {
        panic!("aria2 transfer expected")
    };
    assert_eq!(
        url,
        "https://huggingface.co/org/repo/resolve/main/big.safetensors"
    );
    assert_eq!(hf_bearer.as_deref(), Some(CANARY));
    assert!(!url.contains("not-public") && !url.contains(CANARY));

    let edge = resolve(
        &model_sources,
        "https://huggingface.co/org/repo/resolve/main/edge.safetensors",
    )
    .await
    .unwrap();
    assert_eq!(edge.expected_size, Some(50_000_000_000));
    assert!(matches!(edge.source, TransferSource::HuggingFace { .. }));
}

#[tokio::test]
async fn hugging_face_reads_matching_lfs_api_metadata_and_respects_redirect_limit() {
    let hub = Fixture::start(|request| {
        assert!(!request.contains("authorization:"));
        let line = request.lines().next().unwrap();
        match line {
            "HEAD /spaces/org/repo/resolve/main/weights.bin HTTP/1.1" => response("200 OK", "Content-Length: 75\r\n", ""),
            "POST /api/spaces/org/repo/paths-info/main HTTP/1.1" => response("200 OK", "", &format!(r#"[{{"path":"other","lfs":{{"sha256":"{}"}}}},{{"path":"weights.bin","lfs":{{"sha256":"{SHA}"}}}}]"#, "a".repeat(64))),
            "HEAD /org/loop/resolve/main/model.bin HTTP/1.1" => response("302 Found", "Location: /redirect/1\r\n", ""),
            "HEAD /redirect/1 HTTP/1.1" => response("302 Found", "Location: /redirect/2\r\n", ""),
            "HEAD /redirect/2 HTTP/1.1" => response("302 Found", "Location: /redirect/3\r\n", ""),
            "HEAD /redirect/3 HTTP/1.1" => response("302 Found", "Location: /redirect/4\r\n", ""),
            _ => panic!("unexpected fixture route"),
        }
    }).await;
    let mut model_sources = sources(false, false);
    hub.route(&mut model_sources, "huggingface.co");
    let result = resolve(
        &model_sources,
        "https://huggingface.co/spaces/org/repo/resolve/main/weights.bin",
    )
    .await
    .unwrap();
    assert_eq!(result.expected_hash.unwrap().as_str(), SHA);
    assert_eq!(result.expected_size, Some(75));
    let error = resolve(
        &model_sources,
        "https://huggingface.co/org/loop/resolve/main/model.bin",
    )
    .await
    .err()
    .unwrap();
    assert_eq!(error.failure.code, FailureCode::Unsupported);
}

#[tokio::test]
async fn direct_head_prefers_content_disposition_and_drive_resolves_drive_file_id() {
    let fixture = Fixture::start(|request| {
        assert!(!request.contains("authorization:"));
        let line = request.lines().next().unwrap();
        match line {
            "HEAD /file.bin HTTP/1.1" => response("200 OK", "Content-Disposition: attachment; filename=other.bin; filename*=UTF-8''weights%20%3B%20v2.bin\r\nContent-Length: 1024\r\n", ""),
            "HEAD /no-head.bin HTTP/1.1" => response("405 Method Not Allowed", "", ""),
            "HEAD /unsafe.bin HTTP/1.1" => response("200 OK", "Content-Disposition: attachment; filename*=UTF-8''..%2Fevil.bin\r\n", ""),
            "HEAD /download?id=drive_1&export=download&confirm=t&resourcekey=drive_secret HTTP/1.1" => response("405 Method Not Allowed", "", ""),
            "GET /download?id=drive_1&export=download&confirm=t&resourcekey=drive_secret HTTP/1.1" => response("200 OK", "Content-Disposition: attachment; filename=drive.safetensors\r\nContent-Length: 789\r\n", ""),
            _ => panic!("unexpected fixture route"),
        }
    }).await;
    let mut model_sources = sources(true, true);
    fixture.route(&mut model_sources, "drive.usercontent.google.com");
    let direct = resolve(
        &model_sources,
        fixture.origin.join("file.bin").unwrap().as_str(),
    )
    .await
    .unwrap();
    assert_eq!(direct.file_name.as_str(), "weights ; v2.bin");
    assert_eq!(direct.expected_size, Some(1024));
    let fallback = resolve(
        &model_sources,
        fixture.origin.join("no-head.bin").unwrap().as_str(),
    )
    .await
    .unwrap();
    assert_eq!(fallback.file_name.as_str(), "no-head.bin");
    assert_eq!(fallback.expected_size, None);
    assert!(
        resolve(
            &model_sources,
            fixture.origin.join("unsafe.bin").unwrap().as_str()
        )
        .await
        .is_err()
    );
    let drive = resolve(
        &model_sources,
        "https://drive.google.com/file/d/drive_1/view?resourcekey=drive_secret",
    )
    .await
    .unwrap();
    assert_eq!(drive.file_name.as_str(), "drive.safetensors");
    assert_eq!(drive.expected_size, Some(789));
    let TransferSource::GoogleDrive { url } = drive.source else {
        panic!("Drive transfer expected")
    };
    assert_eq!(
        url,
        "https://drive.google.com/uc?id=drive_1&resourcekey=drive_secret"
    );
}
