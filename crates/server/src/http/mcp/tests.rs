use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use application::{
    acquisition::{
        AdapterFailure, Downloader, IdentifiedSource, PortFuture, ResolvedDownload, Resolver,
        TokenReason, Transfer, TransferRequest,
    },
    health::{BuildInfo, GetHealth},
};
use axum::{
    Json, Router,
    body::{Body, Bytes, to_bytes},
    extract::{ConnectInfo, DefaultBodyLimit, Path, RawQuery, State},
    http::{Request, StatusCode, header},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use domain::{
    acquisition::{FailureCode, ProviderIdentity, SourceRef},
    comfy_runtime::RuntimeState,
};
use infrastructure::{
    categories::CategoryMap,
    comfy_api::ComfyApi,
    download_queue::{DownloadQueue, QueueConfig},
    shared::redact::Redactor,
    system::{System, SystemOptions},
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{net::TcpListener, sync::watch, task::JoinHandle};
use tower::ServiceExt;

use super::*;
use crate::http::{AppState, access::Access, legacy, public_with_access};

const CANARY: &str = "canary-token-0123456789abcdef";
const TEN_MIB: usize = 10 * 1024 * 1024;
const COMFY_URL: &str = "https://pod-8188.proxy.runpod.net/";

/// What the fake ComfyUI answers and what it saw.
struct Fake {
    prompt: (StatusCode, Value),
    prompts: Vec<Value>,
    history: Value,
    queue: Value,
    view: Vec<u8>,
    view_queries: Vec<String>,
    uploads: Vec<usize>,
    interrupts: usize,
    frees: Vec<Value>,
}

type Shared = Arc<Mutex<Fake>>;

fn fake_router(shared: Shared) -> Router {
    Router::new()
        .route(
            "/system_stats",
            get(|| async { Json(json!({"system": {"os": "posix"}, "devices": []})) }),
        )
        .route(
            "/queue",
            get(|State(fake): State<Shared>| async move {
                Json(fake.lock().unwrap().queue.clone())
            }),
        )
        .route(
            "/object_info",
            get(|| async {
                Json(json!({"KSampler": {}, "CheckpointLoaderSimple": {}, "SaveImage": {}}))
            }),
        )
        .route(
            "/object_info/{class}",
            get(|Path(class): Path<String>| async move {
                if class == "KSampler" {
                    Json(json!({"KSampler": {"input": {"required": {"seed": ["INT"]}}}}))
                } else {
                    Json(json!({}))
                }
            }),
        )
        .route(
            "/models",
            get(|| async { Json(json!(["checkpoints", "loras"])) }),
        )
        .route(
            "/models/{folder}",
            get(|Path(folder): Path<String>| async move {
                if folder == "checkpoints" {
                    (StatusCode::OK, Json(json!(["a.safetensors"])))
                } else {
                    (StatusCode::NOT_FOUND, Json(json!(null)))
                }
            }),
        )
        .route(
            "/prompt",
            post(
                |State(fake): State<Shared>, Json(body): Json<Value>| async move {
                    let mut fake = fake.lock().unwrap();
                    fake.prompts.push(body);
                    (fake.prompt.0, Json(fake.prompt.1.clone()))
                },
            ),
        )
        .route(
            "/history/{id}",
            get(
                |State(fake): State<Shared>, Path(id): Path<String>| async move {
                    let fake = fake.lock().unwrap();
                    Json(match fake.history.get(&id) {
                        Some(entry) => json!({ id: entry }),
                        None => json!({}),
                    })
                },
            ),
        )
        .route(
            "/view",
            get(
                |State(fake): State<Shared>, RawQuery(query): RawQuery| async move {
                    let mut fake = fake.lock().unwrap();
                    fake.view_queries.push(query.unwrap_or_default());
                    ([(header::CONTENT_TYPE, "image/webp")], fake.view.clone())
                },
            ),
        )
        .route(
            "/upload/image",
            post(|State(fake): State<Shared>, body: Bytes| async move {
                fake.lock().unwrap().uploads.push(body.len());
                Json(json!({"name": "photo.png", "subfolder": "", "type": "input"}))
            }),
        )
        .route(
            "/interrupt",
            post(|State(fake): State<Shared>| async move {
                fake.lock().unwrap().interrupts += 1;
            }),
        )
        .route(
            "/free",
            post(
                |State(fake): State<Shared>, Json(body): Json<Value>| async move {
                    fake.lock().unwrap().frees.push(body);
                },
            ),
        )
        .layer(DefaultBodyLimit::disable())
        .with_state(shared)
}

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

/// The public router with the access guard and a fake ComfyUI behind the MCP tools.
struct Harness {
    router: Router,
    fake: Shared,
    runtime: Arc<Mutex<RuntimeState>>,
    stop: watch::Sender<bool>,
    server: JoinHandle<()>,
    _web: TempDir,
    _state: TempDir,
}

impl Harness {
    async fn start() -> Self {
        let fake: Shared = Arc::new(Mutex::new(Fake {
            prompt: (StatusCode::OK, json!({"prompt_id": "p1", "number": 1})),
            prompts: Vec::new(),
            history: json!({}),
            queue: json!({"queue_running": [], "queue_pending": []}),
            view: Vec::new(),
            view_queries: Vec::new(),
            uploads: Vec::new(),
            interrupts: 0,
            frees: Vec::new(),
        }));
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = fake_router(Arc::clone(&fake));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let state_dir = TempDir::new().unwrap();
        let redactor = Arc::new(Redactor::default());
        let categories = Arc::new(CategoryMap::new(
            &state_dir.path().join("comfy"),
            &state_dir.path().join("models"),
        ));
        let downloads = DownloadQueue::open(
            QueueConfig {
                state_dir: state_dir.path().join("state"),
                concurrency: 1,
                autoresume: false,
            },
            Arc::new(TokenResolver),
            categories,
            Arc::new(UnusedEngine),
            redactor,
        )
        .await
        .unwrap();

        let runtime = Arc::new(Mutex::new(RuntimeState::Running));
        let runtime_state = Arc::clone(&runtime);
        let (stop, stop_receiver) = watch::channel(false);
        let mcp = routes(Mcp {
            comfy: Arc::new(ComfyApi::new(port).unwrap()),
            runtime: Arc::new(move || *runtime_state.lock().unwrap()),
            comfy_url: Arc::new(|| Some(COMFY_URL.to_owned())),
            downloads,
            stop: stop_receiver,
        });
        let system = System::new(SystemOptions::default());
        let app_state = Arc::new(AppState::new(
            GetHealth::new(BuildInfo {
                version: "0.1.0".to_owned(),
                commit: "abc1234".to_owned(),
            }),
            move || legacy::present(system.snapshot(), RuntimeState::Stopped, ""),
        ));
        let web = TempDir::new().unwrap();
        let router = public_with_access(
            app_state,
            web.path().to_path_buf(),
            mcp,
            Access::new(Some(CANARY)),
        );
        Self {
            router,
            fake,
            runtime,
            stop,
            server,
            _web: web,
            _state: state_dir,
        }
    }

    /// POST one JSON-RPC message to `/mcp` with the bearer token.
    async fn post(&self, body: Body) -> (StatusCode, Vec<u8>) {
        let response = self
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "manager.test:8000")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ACCEPT, "application/json, text/event-stream")
                    .header(header::AUTHORIZATION, format!("Bearer {CANARY}"))
                    .extension(ConnectInfo(
                        "192.0.2.15:19700".parse::<SocketAddr>().unwrap(),
                    ))
                    .body(body)
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 32 * 1024 * 1024)
            .await
            .unwrap();
        (status, bytes.to_vec())
    }

    async fn rpc(&self, method: &str, params: Value) -> Value {
        let message = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let (status, bytes) = self.post(Body::from(message.to_string())).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&bytes)
        );
        serde_json::from_slice(&bytes).unwrap()
    }

    /// The `result` of a `tools/call`.
    async fn call(&self, tool: &str, arguments: Value) -> Value {
        let response = self
            .rpc("tools/call", json!({"name": tool, "arguments": arguments}))
            .await;
        response
            .get("result")
            .cloned()
            .unwrap_or_else(|| panic!("no result: {response}"))
    }

    fn set_runtime(&self, state: RuntimeState) {
        *self.runtime.lock().unwrap() = state;
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn is_error(result: &Value) -> bool {
    result["isError"] == json!(true)
}

fn text(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap()
}

fn text_json(result: &Value) -> Value {
    serde_json::from_str(text(result)).unwrap()
}

#[tokio::test]
async fn initialize_and_tools_list_expose_the_twelve_tools() {
    let harness = Harness::start().await;
    let initialized = harness
        .rpc(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "test", "version": "0"},
            }),
        )
        .await;
    assert_eq!(initialized["result"]["serverInfo"]["name"], "vjump-manager");
    assert!(
        initialized["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("API format")
    );

    let listed = harness.rpc("tools/list", json!({})).await;
    let tools = listed["result"]["tools"].as_array().unwrap();
    let mut names: Vec<_> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "download_model",
            "free_memory",
            "get_job",
            "get_node_info",
            "get_output",
            "get_status",
            "interrupt",
            "list_downloads",
            "list_models",
            "list_node_types",
            "queue_prompt",
            "upload_image",
        ]
    );
    for tool in tools {
        assert!(!tool["description"].as_str().unwrap().is_empty());
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
    }
    let queue_prompt = tools
        .iter()
        .find(|tool| tool["name"] == "queue_prompt")
        .unwrap();
    assert!(
        queue_prompt["description"]
            .as_str()
            .unwrap()
            .contains("API format")
    );
    assert_eq!(
        queue_prompt["inputSchema"]["properties"]["workflow"]["type"],
        "object"
    );
}

#[tokio::test]
async fn mcp_needs_the_bearer_token_and_only_accepts_post() {
    let harness = Harness::start().await;
    for (method, authorization) in [
        ("POST", None),
        ("POST", Some("Bearer wrong-token")),
        ("GET", None),
    ] {
        let mut request = Request::builder()
            .method(method)
            .uri("/mcp")
            .header(header::HOST, "manager.test:8000")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream");
        if let Some(authorization) = authorization {
            request = request.header(header::AUTHORIZATION, authorization);
        }
        let response = harness
            .router
            .clone()
            .oneshot(request.body(Body::from("{}")).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{method}");
    }
    let response = harness
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/mcp")
                .header(header::HOST, "manager.test:8000")
                .header(header::AUTHORIZATION, format!("Bearer {CANARY}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn request_bodies_up_to_16_mib_are_accepted_and_larger_ones_get_413() {
    let harness = Harness::start().await;
    // Well past the 1 MiB limit of the API routes.
    let large = harness
        .call(
            "list_node_types",
            json!({"query": "x".repeat(3 * 1024 * 1024)}),
        )
        .await;
    assert!(!is_error(&large), "{large}");
    assert_eq!(text_json(&large)["total_matches"], 0);

    let message = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "list_node_types", "arguments": {"query": "x".repeat(17 * 1024 * 1024)}},
    });
    let (status, _) = harness.post(Body::from(message.to_string())).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn queue_prompt_returns_the_prompt_id() {
    let harness = Harness::start().await;
    let workflow = json!({"3": {"class_type": "KSampler", "inputs": {"seed": 1}}});
    let result = harness
        .call("queue_prompt", json!({"workflow": workflow}))
        .await;
    assert!(!is_error(&result), "{result}");
    assert_eq!(text_json(&result), json!({"prompt_id": "p1"}));
    let prompts = harness.fake.lock().unwrap().prompts.clone();
    assert_eq!(prompts[0]["prompt"], workflow);
    assert!(prompts[0]["client_id"].is_string());
}

#[tokio::test]
async fn queue_prompt_rejection_is_a_tool_error_carrying_the_node_errors() {
    let harness = Harness::start().await;
    harness.fake.lock().unwrap().prompt = (
        StatusCode::BAD_REQUEST,
        json!({
            "error": {"type": "prompt_outputs_failed_validation"},
            "node_errors": {"3": {"errors": [{"type": "value_not_in_list"}]}},
        }),
    );
    let result = harness
        .call("queue_prompt", json!({"workflow": {"3": {}}}))
        .await;
    assert!(is_error(&result), "{result}");
    let message = text(&result);
    assert!(message.contains("node_errors"), "{message}");
    assert!(message.contains("value_not_in_list"), "{message}");
    assert!(!message.contains(CANARY));

    // A UI-format array is not an object, so the arguments are refused as a tool error.
    let bad = harness.call("queue_prompt", json!({"workflow": [1]})).await;
    assert!(is_error(&bad), "{bad}");
    assert!(text(&bad).contains("deserialize"), "{}", text(&bad));
    assert_eq!(harness.fake.lock().unwrap().prompts.len(), 1);
}

#[tokio::test]
async fn get_job_reports_done_with_the_output_files() {
    let harness = Harness::start().await;
    harness.fake.lock().unwrap().history = json!({
        "p1": {
            "status": {"status_str": "success", "completed": true},
            "outputs": {
                "9": {"images": [{"filename": "a_00001_.png", "subfolder": "x", "type": "output"}]},
                "10": {"text": ["hello"]},
            },
        },
    });
    let result = harness.call("get_job", json!({"prompt_id": "p1"})).await;
    assert!(!is_error(&result), "{result}");
    assert_eq!(
        text_json(&result),
        json!({
            "prompt_id": "p1",
            "status": "done",
            "outputs": [
                {"node_id": "9", "filename": "a_00001_.png", "subfolder": "x", "type": "output"},
            ],
        })
    );

    harness.fake.lock().unwrap().history = json!({
        "p2": {"status": {"status_str": "error", "messages": [["execution_error", {"node_id": "3"}]]}, "outputs": {}},
    });
    let failed = text_json(&harness.call("get_job", json!({"prompt_id": "p2"})).await);
    assert_eq!(failed["status"], "error");
    assert_eq!(failed["messages"][0][0], "execution_error");
}

#[tokio::test]
async fn get_job_tells_queued_running_and_unknown_apart_and_times_out() {
    let harness = Harness::start().await;
    harness.fake.lock().unwrap().queue = json!({
        "queue_running": [[0, "run", {}, {}, ["9"]]],
        "queue_pending": [[1, "wait", {}, {}, ["9"]]],
    });
    for (id, status) in [
        ("run", "running"),
        ("wait", "queued"),
        ("nope", "not_found"),
    ] {
        let result = harness.call("get_job", json!({"prompt_id": id})).await;
        assert_eq!(text_json(&result)["status"], status, "{id}");
    }

    let started = Instant::now();
    let result = harness
        .call("get_job", json!({"prompt_id": "run", "wait_seconds": 1}))
        .await;
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!(text_json(&result)["status"], "running");
}

#[tokio::test]
async fn get_job_wait_ends_when_the_job_finishes_and_when_the_server_stops() {
    let harness = Harness::start().await;
    let fake = Arc::clone(&harness.fake);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        fake.lock().unwrap().history =
            json!({"p1": {"status": {"status_str": "success"}, "outputs": {}}});
    });
    let started = Instant::now();
    let result = harness
        .call("get_job", json!({"prompt_id": "p1", "wait_seconds": 50}))
        .await;
    assert_eq!(text_json(&result)["status"], "done");
    assert!(started.elapsed() < Duration::from_secs(10));

    harness.stop.send(true).unwrap();
    let started = Instant::now();
    let result = harness
        .call("get_job", json!({"prompt_id": "never", "wait_seconds": 50}))
        .await;
    assert_eq!(text_json(&result)["status"], "not_found");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn get_output_returns_a_small_image_inline() {
    let harness = Harness::start().await;
    let image = vec![7u8; 1024];
    harness.fake.lock().unwrap().view = image.clone();
    let result = harness
        .call(
            "get_output",
            json!({"filename": "a b.PNG", "subfolder": "x"}),
        )
        .await;
    assert!(!is_error(&result), "{result}");
    let content = result["content"].as_array().unwrap();
    assert_eq!(content.len(), 2);
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["mimeType"], "image/webp");
    assert_eq!(
        STANDARD
            .decode(content[1]["data"].as_str().unwrap())
            .unwrap(),
        image
    );
    let described = text_json(&result);
    assert_eq!(described["filename"], "a b.PNG");
    assert_eq!(described["size_bytes"], 1024);
    let query = harness.fake.lock().unwrap().view_queries[0].clone();
    assert!(query.contains("preview=webp%3B90"), "{query}");
    assert!(query.contains("type=output"), "{query}");
}

#[tokio::test]
async fn get_output_over_4_mib_or_not_an_image_returns_metadata_and_a_url() {
    let harness = Harness::start().await;
    harness.fake.lock().unwrap().view = vec![7u8; 4 * 1024 * 1024 + 1];
    let large = harness
        .call(
            "get_output",
            json!({"filename": "big.png", "subfolder": "x y"}),
        )
        .await;
    assert!(!is_error(&large), "{large}");
    assert_eq!(large["content"].as_array().unwrap().len(), 1);
    let described = text_json(&large);
    assert_eq!(
        described["url"],
        "https://pod-8188.proxy.runpod.net/view?filename=big.png&subfolder=x+y&type=output"
    );
    assert!(described["note"].as_str().unwrap().contains("4 MiB"));

    let before = harness.fake.lock().unwrap().view_queries.len();
    let video = harness
        .call(
            "get_output",
            json!({"filename": "clip.mp4", "type": "temp"}),
        )
        .await;
    let described = text_json(&video);
    assert_eq!(video["content"].as_array().unwrap().len(), 1);
    assert!(described["url"].as_str().unwrap().ends_with("type=temp"));
    assert_eq!(harness.fake.lock().unwrap().view_queries.len(), before);

    let bad = harness
        .call("get_output", json!({"filename": "a.png", "type": "other"}))
        .await;
    assert!(is_error(&bad));
}

#[tokio::test]
async fn a_comfyui_that_is_not_running_is_a_tool_error_but_status_still_answers() {
    let harness = Harness::start().await;
    harness.set_runtime(RuntimeState::Stopped);
    for (tool, arguments) in [
        ("list_models", json!({})),
        ("queue_prompt", json!({"workflow": {}})),
        ("get_job", json!({"prompt_id": "p"})),
        ("interrupt", json!({})),
    ] {
        let result = harness.call(tool, arguments).await;
        assert!(is_error(&result), "{tool}: {result}");
        assert_eq!(text(&result), "ComfyUI is stopped.", "{tool}");
    }
    assert!(harness.fake.lock().unwrap().prompts.is_empty());
    let status = harness.call("get_status", json!({})).await;
    assert!(!is_error(&status));
    assert_eq!(text_json(&status), json!({"state": "stopped"}));

    harness.set_runtime(RuntimeState::Crashed);
    let result = harness.call("list_models", json!({})).await;
    assert_eq!(text(&result), "ComfyUI is crashed.");
}

#[tokio::test]
async fn an_unreachable_comfyui_is_a_tool_error_not_a_protocol_error() {
    let mut harness = Harness::start().await;
    harness.server.abort();
    let _ = (&mut harness.server).await;
    let result = harness.call("get_status", json!({})).await;
    assert!(is_error(&result), "{result}");
    assert_eq!(text(&result), "cannot reach ComfyUI");
}

#[tokio::test]
async fn status_reports_the_state_stats_and_queue_counts() {
    let harness = Harness::start().await;
    harness.fake.lock().unwrap().queue = json!({
        "queue_running": [[0, "a", {}, {}, []]],
        "queue_pending": [[1, "b", {}, {}, []], [2, "c", {}, {}, []]],
    });
    let status = text_json(&harness.call("get_status", json!({})).await);
    assert_eq!(status["state"], "running");
    assert_eq!(status["system_stats"]["system"]["os"], "posix");
    assert_eq!(status["queue"], json!({"running": 1, "pending": 2}));
}

#[tokio::test]
async fn node_and_model_listing_tools_filter_and_report_unknowns() {
    let harness = Harness::start().await;
    let nodes = text_json(
        &harness
            .call("list_node_types", json!({"query": "sAMP"}))
            .await,
    );
    assert_eq!(nodes["node_types"], json!(["KSampler"]));
    let limited = text_json(&harness.call("list_node_types", json!({"limit": 2})).await);
    assert_eq!(limited["total_matches"], 3);
    assert_eq!(limited["returned"], 2);

    let info = harness
        .call("get_node_info", json!({"class": "KSampler"}))
        .await;
    assert_eq!(
        text_json(&info)["input"]["required"]["seed"],
        json!(["INT"])
    );
    let unknown = harness
        .call("get_node_info", json!({"class": "Nope"}))
        .await;
    assert!(is_error(&unknown));

    let folders = harness.call("list_models", json!({})).await;
    assert_eq!(text_json(&folders), json!(["checkpoints", "loras"]));
    let files = harness
        .call("list_models", json!({"folder": "checkpoints"}))
        .await;
    assert_eq!(text_json(&files), json!(["a.safetensors"]));
    let missing = harness.call("list_models", json!({"folder": "nope"})).await;
    assert!(is_error(&missing));
}

#[tokio::test]
async fn upload_interrupt_and_free_reach_comfyui() {
    let harness = Harness::start().await;
    let stored = harness
        .call(
            "upload_image",
            json!({"filename": "photo.png", "data_base64": STANDARD.encode(b"\x89PNG")}),
        )
        .await;
    assert!(!is_error(&stored), "{stored}");
    assert_eq!(text_json(&stored)["name"], "photo.png");
    assert_eq!(harness.fake.lock().unwrap().uploads.len(), 1);

    for (arguments, reason) in [
        (
            json!({"filename": "../x.png", "data_base64": "AAAA"}),
            "file name",
        ),
        (
            json!({"filename": "x.png", "data_base64": "not base64!"}),
            "base64",
        ),
        (
            json!({"filename": "x.png", "data_base64": STANDARD.encode(vec![0u8; TEN_MIB + 1])}),
            "10 MiB",
        ),
    ] {
        let result = harness.call("upload_image", arguments).await;
        assert!(is_error(&result), "{result}");
        assert!(text(&result).contains(reason), "{}", text(&result));
    }
    assert_eq!(harness.fake.lock().unwrap().uploads.len(), 1);
    // Exactly 10 MiB decoded (about 13.3 MiB of base64) fits the request body limit.
    let largest = harness
        .call(
            "upload_image",
            json!({"filename": "big.png", "data_base64": STANDARD.encode(vec![0u8; TEN_MIB])}),
        )
        .await;
    assert!(!is_error(&largest), "{largest}");
    assert!(harness.fake.lock().unwrap().uploads[1] > TEN_MIB);

    assert!(!is_error(&harness.call("interrupt", json!({})).await));
    assert_eq!(harness.fake.lock().unwrap().interrupts, 1);
    harness.call("free_memory", json!({})).await;
    harness
        .call("free_memory", json!({"unload_models": false}))
        .await;
    assert_eq!(
        harness.fake.lock().unwrap().frees,
        [
            json!({"unload_models": true, "free_memory": true}),
            json!({"unload_models": false, "free_memory": true}),
        ]
    );
}

#[tokio::test]
async fn download_tools_validate_report_provider_errors_and_list_the_queue() {
    let harness = Harness::start().await;
    // Downloads do not need ComfyUI to be running.
    harness.set_runtime(RuntimeState::Stopped);
    let invalid = harness
        .call(
            "download_model",
            json!({"url": "https://civitai.com/api/download/models/42", "category": "../x"}),
        )
        .await;
    assert!(is_error(&invalid));
    assert!(text(&invalid).contains("category"));

    let token = harness
        .call(
            "download_model",
            json!({"url": "https://civitai.com/api/download/models/42", "category": "loras"}),
        )
        .await;
    assert!(is_error(&token), "{token}");
    assert!(text(&token).contains("token"), "{}", text(&token));

    let listed = text_json(&harness.call("list_downloads", json!({})).await);
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["category"], "loras");
}
