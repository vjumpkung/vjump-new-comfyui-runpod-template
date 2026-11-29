use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use application::{
    acquisition::PortFuture,
    custom_nodes::{
        InstallLine, LogSink, MaintenanceGate, MaintenanceSession, NodeWorkspace, Prepared,
        ResolvedRequirements, StepError, StepOk,
    },
    health::{BuildInfo, GetHealth},
};
use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use contracts::legacy::CheckCudaResponse;
use http_body_util::BodyExt;
use infrastructure::{
    custom_nodes::{NodeJobs, NodesConfig},
    shared::redact::Redactor,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::Semaphore;
use tower::ServiceExt;

use super::{LEG_NODE_PATH, routes};
use crate::http::{AppState, loopback_with_routes, public_with_routes};

/// `DEFAULT_COMFYUI_CUSTOM_NODES_LIST` of `custom_script.sh` (main @ 9c319f79, lines 7-35), the
/// body that script posts when `COMFYUI_CUSTOM_NODES_LIST` is not set.
const SCRIPT_BODY: &str = r#"{
  "urls": [
    "https://github.com/pollockjj/ComfyUI-MultiGPU.git",
    "https://github.com/molbal/ComfyUI-GGUF.git",
    "https://github.com/kijai/ComfyUI-KJNodes.git",
    "https://github.com/Fannovel16/comfyui_controlnet_aux.git",
    "https://github.com/Kosinkadink/ComfyUI-VideoHelperSuite.git",
    "https://github.com/rgthree/rgthree-comfy.git",
    "https://github.com/crystian/ComfyUI-Crystools.git",
    "https://github.com/kijai/ComfyUI-WanVideoWrapper.git",
    "https://github.com/pythongosssss/ComfyUI-Custom-Scripts.git",
    "https://github.com/WASasquatch/was-node-suite-comfyui.git",
    "https://github.com/1038lab/ComfyUI-QwenVL.git",
    "https://github.com/kijai/ComfyUI-MelBandRoFormer.git",
    "https://github.com/ClownsharkBatwing/RES4LYF.git",
    "https://github.com/kijai/ComfyUI-SolAttn_triton.git",
    "https://github.com/vjumpkung/comfyui-infinitetalk-native-sampler.git",
    "https://github.com/vjumpkung/comfyui-vjumpkung-runpod-template-resource-manager.git",
    "https://github.com/kijai/ComfyUI-WanAnimatePreprocess.git",
    "https://github.com/vjumpkung/comfyui-wan-animate-2-loop-sampler.git",
    "https://github.com/vjumpkung/comfyui-scail-2-loop-sampler.git",
    "https://github.com/kijai/ComfyUI-MemoryVisualization.git",
    "https://github.com/PlagueKind/ComfyUI-PlagueKind-Nodes.git",
    "https://github.com/matlowai/ComfyUI-MAINodes.git",
    "https://github.com/ethanfel/ComfyUI-MiniMaxH3-Context-Loop.git",
    "https://github.com/Smirnov75/ComfyUI-mxToolkit.git",
    "https://github.com/LBH-123-AI/Comfyui_Minimax_h3_latent_Upscaler.git"
  ]
}"#;

struct FakeWorkspace;

impl NodeWorkspace for FakeWorkspace {
    fn prepare<'a>(&'a self, _repo: &'a str) -> PortFuture<'a, Result<Prepared, StepError>> {
        Box::pin(async { Ok(Prepared::Created) })
    }

    fn clone_repo<'a>(
        &'a self,
        url: &'a str,
        _repo: &'a str,
        log: LogSink<'a>,
    ) -> PortFuture<'a, Result<StepOk, StepError>> {
        Box::pin(async move {
            log(format!("fake clone of {url}"));
            Ok(StepOk { elapsed_ms: 1 })
        })
    }

    fn has_root_file<'a>(&'a self, _repo: &'a str, _name: &'a str) -> PortFuture<'a, bool> {
        Box::pin(async { false })
    }

    fn run_install_py<'a>(
        &'a self,
        _repo: &'a str,
        _log: LogSink<'a>,
    ) -> PortFuture<'a, Result<StepOk, StepError>> {
        Box::pin(async { Ok(StepOk { elapsed_ms: 0 }) })
    }

    fn read_requirements<'a>(
        &'a self,
        _repo: &'a str,
    ) -> PortFuture<'a, Result<ResolvedRequirements, StepError>> {
        Box::pin(async { Ok(ResolvedRequirements::default()) })
    }

    fn installed_versions<'a>(
        &'a self,
        _repo: &'a str,
        _names: &'a [&'a str],
    ) -> PortFuture<'a, Result<Vec<(String, String)>, StepError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn install_line<'a>(
        &'a self,
        _repo: &'a str,
        _line: InstallLine,
        _log: LogSink<'a>,
    ) -> PortFuture<'a, Result<StepOk, StepError>> {
        Box::pin(async { Ok(StepOk { elapsed_ms: 0 }) })
    }

    fn remove<'a>(&'a self, _repo: &'a str) -> PortFuture<'a, Result<(), StepError>> {
        Box::pin(async { Ok(()) })
    }
}

/// A gate that admits as many jobs as it has permits; ComfyUI is never running.
struct FakeGate(Semaphore);

struct FakeSession;

impl MaintenanceGate for FakeGate {
    fn acquire(&self) -> PortFuture<'_, Box<dyn MaintenanceSession>> {
        Box::pin(async move {
            self.0.acquire().await.unwrap().forget();
            Box::new(FakeSession) as Box<dyn MaintenanceSession>
        })
    }
}

impl MaintenanceSession for FakeSession {
    fn is_running(&self) -> bool {
        false
    }

    fn restart(self: Box<Self>) -> PortFuture<'static, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
}

struct Fixture {
    _temp: TempDir,
    public: Router,
    loopback: Router,
}

async fn fixture(permits: usize) -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let config = NodesConfig {
        custom_nodes_dir: temp.path().join("comfy").join("custom_nodes"),
        state_dir: temp.path().join("state"),
        git: "git".into(),
        python: "python3".into(),
        uv: "uv".into(),
    };
    let jobs = NodeJobs::open(
        config,
        Arc::new(FakeWorkspace),
        Arc::new(FakeGate(Semaphore::new(permits))),
        Arc::new(Redactor::default()),
    )
    .await
    .unwrap();
    let (public_nodes, loopback_nodes) = routes(jobs);
    let state = Arc::new(AppState::new(
        GetHealth::new(BuildInfo {
            version: "9.9.9".to_owned(),
            commit: "abc1234".to_owned(),
        }),
        || CheckCudaResponse {
            cuda: false,
            gpu_name: String::new(),
            pytorch_version: String::new(),
            runpod_id: "pod".to_owned(),
            status: "NOT_RUNNING".to_owned(),
            ui: "COMFY".to_owned(),
        },
    ));
    let public = public_with_routes(Arc::clone(&state), temp.path().join("web"), public_nodes);
    let loopback = loopback_with_routes(state, loopback_nodes);
    Fixture {
        _temp: temp,
        public,
        loopback,
    }
}

async fn send(
    router: &Router,
    method: Method,
    uri: &str,
    body: Option<(&str, String)>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(uri);
    let body = match body {
        Some((content_type, text)) => {
            request = request.header(header::CONTENT_TYPE, content_type);
            Body::from(text)
        }
        None => Body::empty(),
    };
    let response = router
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn post_json(router: &Router, uri: &str, body: Value) -> (StatusCode, Value) {
    send(
        router,
        Method::POST,
        uri,
        Some(("application/json", body.to_string())),
    )
    .await
}

async fn get(router: &Router, uri: &str) -> (StatusCode, Value) {
    send(router, Method::GET, uri, None).await
}

fn keys(value: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = value
        .as_object()
        .unwrap_or_else(|| panic!("not an object: {value}"))
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

const ITEM_KEYS: [&str; 7] = [
    "dependency_method",
    "index",
    "logs",
    "message",
    "repository",
    "status",
    "url",
];
const SUMMARY_ITEM_KEYS: [&str; 6] = [
    "dependency_method",
    "index",
    "message",
    "repository",
    "status",
    "url",
];
const JOB_KEYS: [&str; 6] = [
    "created_at",
    "job_id",
    "message",
    "restarted",
    "results",
    "status",
];

async fn finished(router: &Router, id: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let (status, job) = get(router, &format!("{LEG_NODE_PATH}/{id}")).await;
        assert_eq!(status, StatusCode::OK);
        if ["completed", "partial", "failed"].contains(&job["status"].as_str().unwrap()) {
            return job;
        }
        assert!(Instant::now() < deadline, "the job did not finish: {job}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// An interpreter that has `rich`, which the boot script's report needs. Without one the
/// validator step is skipped locally and is an error in CI.
fn validator_python() -> Option<&'static str> {
    let found = ["python3", "python"].into_iter().find(|name| {
        Command::new(name)
            .args(["-c", "import rich"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    });
    if found.is_none() {
        assert!(
            std::env::var_os("CI").is_none(),
            "python3 with the rich package is required in CI (apt-get install python3-rich)"
        );
        eprintln!(
            "legacy_replay: SKIPPING the report validator, python3 with rich is not installed"
        );
    }
    found
}

/// Runs the report code of `custom_script.sh` on `input` and returns what it printed.
fn run_validator(python: &str, input: &Value) -> String {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("docker")
        .join("test")
        .join("custom_script_validator.py");
    let mut child = Command::new(python)
        .arg(script)
        .env("PYTHONIOENCODING", "utf-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "the script's report rejected the response: {}\n{input}",
        String::from_utf8_lossy(&output.stderr),
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn is_lower_hex_32(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// FR-CI-5 (E1): what `custom_script.sh` does, request for request, against both listeners.
#[tokio::test]
async fn legacy_replay_of_custom_script_sh() {
    let python = validator_python();
    let script: Value = serde_json::from_str(SCRIPT_BODY).unwrap();
    let urls: Vec<&str> = script["urls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|url| url.as_str().unwrap())
        .collect();
    assert_eq!(urls.len(), 25);

    for (listener, loopback) in [("loopback", true), ("public", false)] {
        let fixture = fixture(1000).await;
        let router = if loopback {
            &fixture.loopback
        } else {
            &fixture.public
        };

        // The script waits for /api/checkcuda first.
        let started = Instant::now();
        let (status, cuda) = get(router, "/api/checkcuda").await;
        assert_eq!(status, StatusCode::OK, "{listener}");
        assert!(started.elapsed() < Duration::from_secs(1), "{listener}");
        assert_eq!(keys(&cuda).len(), 6);

        // POST the script's own payload, the way curl does.
        let (status, queued) = send(
            router,
            Method::POST,
            LEG_NODE_PATH,
            Some(("application/json", SCRIPT_BODY.to_owned())),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{listener}");
        assert_eq!(keys(&queued), JOB_KEYS, "{listener}");
        let id = queued["job_id"].as_str().unwrap().to_owned();
        assert!(is_lower_hex_32(&id), "{id}");
        assert_eq!(queued["status"], "queued");
        assert_eq!(
            queued["message"],
            "Queued 25 custom node(s) for installation."
        );
        assert_eq!(queued["restarted"], false);
        assert!(queued["created_at"].is_u64());
        let results = queued["results"].as_array().unwrap();
        assert_eq!(results.len(), 25);
        for (index, item) in results.iter().enumerate() {
            assert_eq!(keys(item), ITEM_KEYS);
            assert_eq!(item["index"], index);
            assert_eq!(item["url"], urls[index]);
            assert!(item["repository"].is_string());
            assert_eq!(item["status"], "queued");
            assert!(item["dependency_method"].is_null());
            assert_eq!(item["message"], "Waiting to install.");
            assert_eq!(item["logs"], json!([]));
        }
        if let Some(python) = python {
            assert!(run_validator(python, &queued).contains("QUEUED:"));
        }

        // Poll the way the script does, until a final status.
        let done = finished(router, &id).await;
        assert_eq!(keys(&done), JOB_KEYS);
        assert_eq!(done["status"], "completed");
        assert_eq!(done["restarted"], false);
        assert_eq!(
            done["message"],
            "Processed 25 custom node(s): 25 installed, 0 already installed, 0 failed."
        );
        for item in done["results"].as_array().unwrap() {
            assert_eq!(keys(item), ITEM_KEYS);
            assert_eq!(item["status"], "installed");
            assert_eq!(item["dependency_method"], "none");
            let repository = item["repository"].as_str().unwrap();
            assert_eq!(item["message"], format!("Installed {repository}."));
            assert!(item["logs"].as_array().unwrap().iter().any(|line| {
                line.as_str()
                    .is_some_and(|line| line.starts_with("Cloning "))
            }));
        }
        if let Some(python) = python {
            assert!(run_validator(python, &done).contains("COMPLETED:"));
        }

        // LEG-3: the list has the same items without their logs.
        let (status, list) = get(router, LEG_NODE_PATH).await;
        assert_eq!(status, StatusCode::OK);
        let list = list.as_array().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["job_id"], id);
        for item in list[0]["results"].as_array().unwrap() {
            assert_eq!(keys(item), SUMMARY_ITEM_KEYS);
        }
    }
}

#[tokio::test]
async fn legacy_post_rejects_structural_errors_with_the_detail_shape_and_always_queues() {
    let fixture = fixture(1000).await;
    let many: Vec<String> = (0..101)
        .map(|n| format!("https://github.com/octo/repo{n}"))
        .collect();
    for router in [&fixture.public, &fixture.loopback] {
        for (body, detail) in [
            (
                json!({"urls": ["https://github.com/o/r"], "url": "https://github.com/o/r"}),
                "Provide either 'urls' or 'url', not both.",
            ),
            (json!({}), "Provide at least one custom node URL."),
            (
                json!({"urls": null}),
                "Provide at least one custom node URL.",
            ),
            (json!({"urls": []}), "Provide at least one custom node URL."),
            (
                json!({"urls": many}),
                "Provide at most 100 custom node URLs.",
            ),
            (
                json!({"urls": "https://github.com/o/r"}),
                "'urls' must be a list of strings and 'url' must be a string.",
            ),
            (
                json!({"url": 5}),
                "'urls' must be a list of strings and 'url' must be a string.",
            ),
            (
                json!(["https://github.com/o/r"]),
                "Supply a JSON object with 'urls' or 'url'.",
            ),
        ] {
            let (status, reply) = post_json(router, LEG_NODE_PATH, body.clone()).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
            assert_eq!(reply, json!({ "detail": detail }), "{body}");
        }
        for (content_type, text) in [
            ("application/json", "{ not json"),
            ("text/plain", r#"{"url":"https://github.com/o/r"}"#),
        ] {
            let (status, reply) = send(
                router,
                Method::POST,
                LEG_NODE_PATH,
                Some((content_type, text.to_owned())),
            )
            .await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
            assert_eq!(
                reply,
                json!({ "detail": "Supply a JSON object with 'urls' or 'url'." })
            );
        }
        let (status, _) = send(router, Method::POST, LEG_NODE_PATH, None).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

        // One `url`, and a bad URL, are both accepted: the item fails during the run.
        let (status, single) = post_json(
            router,
            LEG_NODE_PATH,
            json!({"url": "https://github.com/o/single"}),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(single["results"].as_array().unwrap().len(), 1);
        let (status, bad) = post_json(
            router,
            LEG_NODE_PATH,
            json!({"urls": ["ftp://example.invalid/o/r"]}),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        let done = finished(router, bad["job_id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "failed");
        assert_eq!(done["results"][0]["status"], "failed");
        assert_eq!(done["results"][0]["repository"], Value::Null);
        assert_eq!(
            done["results"][0]["message"],
            "Repository URL must use HTTPS."
        );
    }
}

#[tokio::test]
async fn legacy_get_unknown_job_and_wrong_methods_use_the_detail_shape() {
    let fixture = fixture(1000).await;
    for router in [&fixture.public, &fixture.loopback] {
        let (status, reply) = get(router, &format!("{LEG_NODE_PATH}/{}", "0".repeat(32))).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(
            reply,
            json!({ "detail": "Custom node installation job not found." })
        );
        let (status, reply) = send(router, Method::DELETE, LEG_NODE_PATH, None).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(reply, json!({ "detail": "Method Not Allowed" }));
        let (status, list) = get(router, LEG_NODE_PATH).await;
        assert_eq!(status, StatusCode::OK);
        assert!(list.as_array().unwrap().is_empty());
    }
}

#[tokio::test]
async fn legacy_list_is_newest_first() {
    let fixture = fixture(1000).await;
    let mut ids = Vec::new();
    for repo in ["first", "second", "third"] {
        let (_, job) = post_json(
            &fixture.public,
            LEG_NODE_PATH,
            json!({"url": format!("https://github.com/o/{repo}")}),
        )
        .await;
        let id = job["job_id"].as_str().unwrap().to_owned();
        finished(&fixture.public, &id).await;
        ids.push(id);
    }
    let (_, list) = get(&fixture.loopback, LEG_NODE_PATH).await;
    let listed: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|job| job["job_id"].as_str().unwrap())
        .collect();
    ids.reverse();
    assert_eq!(listed, ids);
}

#[tokio::test]
async fn v1_routes_are_public_only_and_use_the_error_envelope() {
    const BASE: &str = "/api/v1/nodes/jobs";
    let fixture = fixture(0).await;
    let router = &fixture.public;

    let (status, list) = get(router, BASE).await;
    assert_eq!((status, list), (StatusCode::OK, json!([])));
    let (status, reply) = get(router, &format!("{BASE}/{}", "0".repeat(32))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(reply["error"]["code"], "not_found");

    // Field-level 422 for every rule that fails.
    let (status, reply) = post_json(
        router,
        BASE,
        json!({"urls": [
            "https://github.com/o/ok",
            "ftp://example.invalid/o/r",
            "https://github.com/o/ok",
        ]}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(reply["error"]["code"], "invalid");
    assert_eq!(
        reply["error"]["details"]["fields"],
        json!([
            {"field": "urls[1]", "message": "Repository URL must use HTTPS."},
            {"field": "urls[2]", "message": "Duplicate of urls[0]."},
        ])
    );
    let (status, reply) = post_json(router, BASE, json!({"urls": []})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(reply["error"]["details"]["fields"][0]["field"], "urls");
    let (status, reply) = post_json(router, BASE, json!({"url": "https://github.com/o/r"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(reply["error"]["code"], "invalid");
    assert!(reply["error"].get("details").is_none_or(Value::is_null));

    // The gate is closed, so the first job stays queued and blocks a second v1 job.
    let (status, created) =
        post_json(router, BASE, json!({"urls": ["https://github.com/o/one"]})).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(keys(&created), JOB_KEYS);
    assert_eq!(created["status"], "queued");
    assert_eq!(keys(&created["results"][0]), ITEM_KEYS);
    let (status, reply) =
        post_json(router, BASE, json!({"urls": ["https://github.com/o/two"]})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(reply["error"]["code"], "busy");
    // LEG-2 queues behind it all the same.
    let (status, _) = post_json(
        router,
        LEG_NODE_PATH,
        json!({"url": "https://github.com/o/three"}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);

    let id = created["job_id"].as_str().unwrap();
    let (status, found) = get(router, &format!("{BASE}/{id}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(found, created);
    let (_, list) = get(router, BASE).await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    for item in list[1]["results"].as_array().unwrap() {
        assert_eq!(keys(item), SUMMARY_ITEM_KEYS);
    }
    let (status, reply) = send(router, Method::DELETE, BASE, None).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(reply["error"]["code"], "method_not_allowed");

    // The loopback listener serves only the legacy routes.
    let (status, reply) = get(&fixture.loopback, BASE).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(reply["error"]["code"], "not_found");
}
