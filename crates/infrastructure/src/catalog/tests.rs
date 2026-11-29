use std::{
    fs,
    sync::{
        Mutex as SyncMutex,
        atomic::{AtomicBool, Ordering},
    },
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinHandle,
};

use super::*;

const CANARY: &str = "canary-token-0123456789abcdef";
const INDEX: &str = r#"{
  "Z models": [
    {"name":"Second","url":"https://fixture.invalid/second","ignored":true},
    {"name":"","url":"https://fixture.invalid/empty"},
    {"name":"First","url":"http://fixture.invalid/first"},
    null,
    {"name":"Bad","url":"file:///pack.json"}
  ],
  "A models":[]
}"#;

struct HttpFixture {
    base: String,
    requests: Arc<SyncMutex<Vec<String>>>,
    task: JoinHandle<()>,
}

impl HttpFixture {
    async fn serve(handler: impl Fn(&str) -> String + Send + 'static) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests: Arc<SyncMutex<Vec<String>>> = Arc::default();
        let request_log = Arc::clone(&requests);
        let task = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut input = Vec::new();
                let mut chunk = [0; 1024];
                while !input.ends_with(b"\r\n\r\n") {
                    let count = socket.read(&mut chunk).await.unwrap();
                    if count == 0 {
                        break;
                    }
                    input.extend_from_slice(&chunk[..count]);
                }
                if input.is_empty() {
                    continue;
                }
                let request = String::from_utf8(input).unwrap();
                let response = handler(&request);
                request_log.lock().unwrap().push(request);
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        Self {
            base,
            requests,
            task,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }
}

impl Drop for HttpFixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn reply(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n{body}",
        body.len(),
    )
}

fn catalog(url: &str, ttl: Duration, dir: &Path) -> Catalog {
    Catalog::new(url, ttl, dir, Arc::new(Redactor::default()))
}

#[tokio::test]
async fn preserves_order_and_uses_ttl_etag_and_last_good_cache() {
    let outage = Arc::new(AtomicBool::new(false));
    let unavailable = Arc::clone(&outage);
    let fixture = HttpFixture::serve(move |request| {
        if unavailable.load(Ordering::Relaxed) {
            reply("503 Service Unavailable", "", "")
        } else if request.contains("if-none-match: \"fixture-v1\"") {
            reply("304 Not Modified", "", "")
        } else {
            reply("200 OK", "ETag: \"fixture-v1\"\r\n", INDEX)
        }
    })
    .await;
    let state = tempfile::tempdir().unwrap();
    let ttl = Duration::from_secs(600);
    let source_url = fixture.url("/index");
    let reader = catalog(&source_url, ttl, state.path());

    let first = reader.get().await;
    assert_eq!(first.source, CatalogSource::Remote);
    assert_eq!(first.warnings, 3);
    assert!(first.error.is_none());
    assert!(first.fetched_at_ms.is_some());
    assert_eq!(first.categories[0].name, "Z models");
    assert_eq!(first.categories[1].name, "A models");
    let packs = &first.categories[0].packs;
    assert_eq!(
        packs
            .iter()
            .map(|pack| pack.name.as_str())
            .collect::<Vec<_>>(),
        ["Second", "First"]
    );
    assert_eq!(packs[0].id, url_id("https://fixture.invalid/second"));
    assert_eq!(packs[0].id.len(), 16);
    reader.get().await;
    assert_eq!(fixture.requests.lock().unwrap().len(), 1);

    let validated = reader.refresh().await;
    assert_eq!(validated.source, CatalogSource::Remote);
    assert_eq!(validated.categories[0].packs[0].id, packs[0].id);
    assert!(validated.fetched_at_ms >= first.fetched_at_ms);
    outage.store(true, Ordering::Relaxed);
    let reopened = catalog(&source_url, ttl, state.path()).get().await;
    assert_eq!(reopened.source, CatalogSource::Cache);
    assert_eq!(reopened.fetched_at_ms, validated.fetched_at_ms);
    assert_eq!(reopened.warnings, 3);
    assert_eq!(reopened.categories[0].packs[0].id, packs[0].id);
    assert_eq!(
        reopened.error.as_deref(),
        Some("the catalog source returned HTTP 503")
    );
    let requests = fixture.requests.lock().unwrap();
    assert!(!requests[0].contains("if-none-match"));
    for request in &requests[1..] {
        assert!(request.contains("if-none-match: \"fixture-v1\""));
    }
}

#[tokio::test]
async fn loads_operator_file_urls_and_falls_back_to_the_bundled_snapshot() {
    let fixture = tempfile::tempdir().unwrap();
    let index = fixture.path().join("operator index.json");
    let state = fixture.path().join("state");
    fs::write(&index, INDEX).unwrap();
    let file_url = Url::from_file_path(&index).unwrap();
    let reader = catalog(file_url.as_str(), Duration::ZERO, &state);
    assert_eq!(reader.get().await.source, CatalogSource::Remote);

    fs::write(&index, b"{bad index").unwrap();
    let fallback = reader.get().await;
    assert_eq!(fallback.source, CatalogSource::Cache);
    assert_eq!(fallback.categories[0].name, "Z models");
    assert!(fallback.error.is_some());
    assert!(matches!(
        reader.fetch_resource_list(file_url.as_str()).await,
        Err(CatalogError::InvalidUrl)
    ));

    let bundled = catalog(
        "file://relative.json",
        Duration::ZERO,
        &fixture.path().join("empty"),
    )
    .get()
    .await;
    assert_eq!(bundled.source, CatalogSource::Bundled);
    assert_eq!(bundled.fetched_at_ms, None);
    assert_eq!(bundled.categories.len(), 28);
    assert_eq!(
        bundled
            .categories
            .iter()
            .map(|category| category.packs.len())
            .sum::<usize>(),
        127
    );
    assert_eq!(bundled.warnings, 0);
}

#[tokio::test]
async fn previews_keep_invalid_positions_and_expire_lists_after_ten_minutes() {
    let lists = r#"[
        {"name":"A display label","url":"http://fixture.invalid/first","type":"unet"},
        null,
        {"name":"Bad folder","url":"https://fixture.invalid/second","type":"../x"},
        {"name":"A display label","url":"https://fixture.invalid/third","type":"clip"}
    ]"#;
    let fixture = HttpFixture::serve(move |request| {
        if request.starts_with("GET /pack-list ") {
            reply("200 OK", "", lists)
        } else {
            let host_line = request.lines().find(|line| line.starts_with("host: ")).unwrap();
            let hostname = host_line.trim_start_matches("host: ");
            let body = json!({ "Fixture": [{"name":"Pack","url":format!("http://{hostname}/pack-list")}] });
            reply("200 OK", "", &body.to_string())
        }
    })
    .await;
    let state = tempfile::tempdir().unwrap();
    let reader = catalog(
        &fixture.url("/index"),
        Duration::from_secs(600),
        state.path(),
    );
    let id = reader.get().await.categories[0].packs[0].id.clone();
    let parsed = reader.preview(&id).await.unwrap();
    assert_eq!(parsed.pack.id, id);
    assert_eq!(parsed.items[0].category, "unet");
    assert_eq!(parsed.items[1].category, "clip");
    let indices: Vec<_> = parsed.invalid.iter().map(|item| item.index).collect();
    assert_eq!(indices, [1, 2]);
    let cached = reader.preview(&id).await.unwrap();
    assert_eq!(cached.invalid[1].index, 2);
    assert_eq!(fixture.requests.lock().unwrap().len(), 2);
    let cache_file = state.path().join(format!("catalog/lists/{id}.json"));
    let mut saved: Value = serde_json::from_slice(&fs::read(&cache_file).unwrap()).unwrap();
    saved["fetched_at_ms"] = json!(now_ms() - 600_000);
    fs::write(cache_file, saved.to_string()).unwrap();
    reader.preview(&id).await.unwrap();
    assert_eq!(fixture.requests.lock().unwrap().len(), 3);
    assert!(matches!(
        reader.preview("unknown").await,
        Err(CatalogError::PackNotFound)
    ));
}

#[test]
fn resource_list_validation_bounds_count_and_bytes() {
    let items = vec![Value::Null; 2_000];
    let body = serde_json::to_vec(&items).unwrap();
    let parsed = parse_resource_list(&body).unwrap();
    assert_eq!(parsed.invalid.last().unwrap().index, 1_999);
    let body = serde_json::to_vec(&[items.as_slice(), &[Value::Null]].concat()).unwrap();
    assert!(matches!(
        parse_resource_list(&body),
        Err(CatalogError::TooManyItems)
    ));
    assert!(matches!(
        parse_resource_list(&vec![b' '; LIST_LIMIT + 1]),
        Err(CatalogError::TooLarge)
    ));
    assert!(matches!(
        parse_resource_list(b"{}"),
        Err(CatalogError::InvalidJson)
    ));
}

#[tokio::test]
async fn bounds_chunked_http_responses_and_follows_at_most_five_redirects() {
    let fixture = HttpFixture::serve(|request| {
        let path = request.split_whitespace().nth(1).unwrap();
        if let Some(hops) = path.strip_prefix("/redirect/") {
            let hops: u8 = hops.parse().unwrap();
            if hops == 0 {
                return reply("200 OK", "", INDEX);
            }
            return reply("302 Found", &format!("Location: /redirect/{}\r\n", hops - 1), "");
        }
        let size = if path == "/large-index" { INDEX_LIMIT + 1 } else { LIST_LIMIT + 1 };
        format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n{size:x}\r\n{}\r\n0\r\n\r\n",
            " ".repeat(size),
        )
    })
    .await;
    let state = tempfile::tempdir().unwrap();
    let source = catalog(&fixture.url("/redirect/5"), Duration::ZERO, state.path());
    assert_eq!(source.get().await.source, CatalogSource::Remote);
    let rejected = catalog(&fixture.url("/redirect/6"), Duration::ZERO, state.path());
    let fallback = rejected.get().await;
    assert_eq!(fallback.source, CatalogSource::Cache);
    assert!(fallback.error.is_some());
    let oversized = catalog(&fixture.url("/large-index"), Duration::ZERO, state.path());
    assert_eq!(
        oversized.get().await.error.as_deref(),
        Some("the catalog document exceeds its size limit")
    );
    assert!(matches!(
        source
            .fetch_resource_list(&fixture.url("/large-list"))
            .await,
        Err(CatalogError::TooLarge)
    ));
}

#[tokio::test]
async fn redacts_cache_files_and_preserves_private_urls_only_in_memory() {
    let fixture = HttpFixture::serve(|request| {
        if request.starts_with("GET /private-list") {
            let list = json!([{
                "name": "display",
                "url": format!("https://fixture.invalid/model?X-Amz-Signature={CANARY}"),
                "type": "LLM"
            }]);
            reply("200 OK", "", &list.to_string())
        } else {
            let index = json!({ format!("name {CANARY}"): [
                {"name": format!("display {CANARY}"),"url":"https://fixture.invalid/clean"},
                {"name":"Private","url":format!("https://fixture.invalid/private?%74oken={CANARY}")}
            ]});
            reply(
                "200 OK",
                &format!("ETag: \"{CANARY}\"\r\n"),
                &index.to_string(),
            )
        }
    })
    .await;
    let state = tempfile::tempdir().unwrap();
    let redactor = Arc::new(Redactor::default());
    redactor.register_secret(CANARY);
    let reader = Catalog::new(
        &fixture.url(&format!("/index?token={CANARY}")),
        Duration::ZERO,
        state.path(),
        Arc::clone(&redactor),
    );
    let index = reader.get().await;
    assert_eq!(index.categories[0].packs.len(), 2);
    assert!(
        public_url(&redactor, &index.categories[0].packs[1].url)
            .starts_with("https://fixture.invalid/private#redacted-")
    );
    assert!(
        public_url(
            &Redactor::default(),
            "https://fixture.invalid/?%74oken=private"
        )
        .starts_with("https://fixture.invalid/#redacted-")
    );
    let cache_dir = state.path().join("catalog");
    for path in ["model_packs.json", "meta.json"] {
        let data = fs::read_to_string(cache_dir.join(path)).unwrap();
        assert!(!data.contains(CANARY));
        assert!(!data.contains("%74oken"));
    }
    let list = reader
        .fetch_resource_list(&fixture.url("/private-list"))
        .await
        .unwrap();
    assert_eq!(list.items[0].category, "LLM");
    assert!(
        public_url(&redactor, &list.items[0].url)
            .starts_with("https://fixture.invalid/model#redacted-")
    );
    assert!(!cache_dir.join("lists").exists());
}

#[tokio::test]
async fn quarantines_future_cache_versions() {
    let state = tempfile::tempdir().unwrap();
    let cache_dir = state.path().join("catalog");
    fs::create_dir(&cache_dir).unwrap();
    let index = cache_dir.join("model_packs.json");
    fs::write(&index, r#"{"version":2,"new_field":[]}"#).unwrap();
    let snapshot = catalog("invalid", Duration::ZERO, state.path()).get().await;
    assert_eq!(snapshot.source, CatalogSource::Bundled);
    assert!(!index.exists());
    let backup = fs::read_dir(&cache_dir).unwrap().next().unwrap().unwrap();
    assert!(
        backup
            .file_name()
            .to_string_lossy()
            .starts_with("model_packs.json.bak-")
    );
    assert_eq!(
        fs::read_to_string(backup.path()).unwrap(),
        r#"{"version":2,"new_field":[]}"#
    );
}
