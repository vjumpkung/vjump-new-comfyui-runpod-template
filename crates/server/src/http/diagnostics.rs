//! The downloadable, redacted manager snapshot (NFR-OBS-3).

use std::{path::PathBuf, sync::Arc};

use axum::{
    Router,
    extract::State,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use infrastructure::{
    comfy_runtime::ComfyRuntime, custom_nodes::NodeJobs, download_queue::DownloadQueue,
    files::zip_bytes, program_log::ProgramLog, shared::redact::Redactor, system::System,
};
use serde_json::{Value, json};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt, SeekFrom},
};

use super::{downloads, error, error_response, nodes, runtime, system};

const MAX_MANAGER_LOG_BYTES: u64 = 10 * 1024 * 1024;

pub(crate) struct Diagnostics {
    pub log_path: PathBuf,
    pub log: Arc<ProgramLog>,
    pub system: System,
    pub runtime: ComfyRuntime,
    pub downloads: DownloadQueue,
    pub nodes: NodeJobs,
    pub redactor: Arc<Redactor>,
}

pub(crate) fn routes(state: Diagnostics) -> Router {
    Router::new()
        .route(
            "/api/v1/diagnostics",
            get(bundle).fallback(error::method_not_allowed),
        )
        .with_state(Arc::new(state))
}

async fn bundle(State(state): State<Arc<Diagnostics>>) -> Response {
    let manager_log = match manager_log(&state.log_path).await {
        Ok(log) => log,
        Err(_) => return unavailable(),
    };
    let comfy_log = state
        .log
        .snapshot(None, Some(2_000))
        .lines
        .into_iter()
        .map(|line| line.text)
        .collect::<Vec<_>>()
        .join("\n");
    let mut env_names: Vec<_> = std::env::vars_os()
        .filter_map(|(key, _)| key.into_string().ok())
        .collect();
    env_names.sort();
    let downloads = state.downloads.list().into_iter().map(downloads::present::job)
        .map(|job| json!({"id": job.id, "name": job.name, "category": job.category, "state": job.state}))
        .collect::<Vec<_>>();
    let nodes = state
        .nodes
        .list()
        .iter()
        .map(nodes::summary)
        .collect::<Vec<_>>();
    let mut snapshot = json!({
        "system": system::present(state.system.snapshot()),
        "runtime": runtime::present(state.runtime.snapshot()),
        "downloads": downloads,
        "nodes": nodes,
        "env_names": env_names
    });
    redact_json(&mut snapshot, &state.redactor);
    let result = tokio::task::spawn_blocking(move || {
        let manager = state.redactor.redact(&manager_log);
        let comfy = state.redactor.redact(&comfy_log);
        let snapshot = serde_json::to_vec_pretty(&snapshot).map_err(std::io::Error::other)?;
        zip_bytes(&[
            ("manager.log", manager.as_bytes()),
            ("comfy.log", comfy.as_bytes()),
            ("snapshot.json", &snapshot),
        ])
    })
    .await;
    match result {
        Ok(Ok(zip)) => (
            [
                (header::CONTENT_TYPE, "application/zip"),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=\"diagnostics.zip\"",
                ),
                (header::CACHE_CONTROL, "no-store"),
            ],
            zip,
        )
            .into_response(),
        _ => unavailable(),
    }
}

async fn manager_log(path: &std::path::Path) -> std::io::Result<String> {
    let mut file = match File::open(path).await {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(error) => return Err(error),
    };
    let start = file
        .metadata()
        .await?
        .len()
        .saturating_sub(MAX_MANAGER_LOG_BYTES);
    file.seek(SeekFrom::Start(start)).await?;
    let mut bytes = Vec::new();
    file.take(MAX_MANAGER_LOG_BYTES)
        .read_to_end(&mut bytes)
        .await?;
    if start > 0 {
        // A partial first line could start in the middle of a credential.
        let complete = bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |end| end + 1);
        return Ok(String::from_utf8_lossy(&bytes[complete..]).into_owned());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn redact_json(value: &mut Value, redactor: &Redactor) {
    match value {
        Value::String(text) => {
            if let std::borrow::Cow::Owned(clean) = redactor.redact(text) {
                *text = clean;
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| redact_json(item, redactor)),
        Value::Object(map) => map
            .values_mut()
            .for_each(|item| redact_json(item, redactor)),
        _ => {}
    }
}

fn unavailable() -> Response {
    error_response(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "Could not prepare the diagnostics bundle.",
    )
}
